//! One record per message from the press until it is proved what became of it (I-41, T15).
//!
//! An [`OutgoingRecord`] says of a message what was fixed at the press: its [`MessageId`], its text and what was chosen for
//! it, whose it is and in which chat, and since then on which engine it is or was. What is found out later (the model that
//! was taken because the user chose none) is no choice of the user and makes no other message of it. What a command makes
//! has a name of the engine's own, which is on the disk before anything of that name is taken out of a queue.
//!
//! It ends with one of these proofs and with nothing else:
//! 1. The message is in its chat.
//! 2. An engine answered that it lets go of it, and has nothing of it then.
//! 3. The user took it back and no engine ever had it.
//! 4. The user sent it again as it is, so that this is the same message, or said that it is over.
//!
//! No proof is that it was not found, that nobody answered, that a file cannot be read or that nobody knows yet who is
//! signed in. What the user took back while an engine may have it that does not run is [left](crate::left_by_another) in
//! its chat: nothing goes there before the next engine let go of it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId, WindowId,
};
use codepuppy_contracts::models::{EngineModelRef, PreflightBlockReason, ReasoningVariantId, SendBlockReason};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, MonotonicInstant};
use codepuppy_contracts::session::{
    CommentedLine, DefiniteSendError, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot,
};
use serde::{Deserialize, Serialize};

use crate::comments::Claim;
use crate::composer::{ENGINE_AGENT, Mentioned, SentCommand, mentioned_in};
use crate::dock::InboxEvent;
use crate::left_by_another::{Left, TakenOut, Whose, lets_go};
use crate::on_its_way::{Repeated, Unclear, there_in, without};
use crate::prompt::{FileVersion, PromptOrigin, agent_of_tier, same_revision};
use crate::service::{HeldBack, PreparedPrompt, PromptReceipt, RefusedFile, SessionService, SubmitOutcome};
use crate::unsent::PersistedOutgoing;
use crate::{
    Command, CommandSent, ControlFailure, DomainError, Draft, DraftKey, EngineControl, LastPress, ModelChoice, Press,
    SessionEffect, Snapshot, StartedChat, SubmissionRecord, SubmissionState,
};

/// Maximum backoff between retries of a failed step (30 seconds).
pub const MAX_BACKOFF_MS: u64 = 30_000;

/// Whether starting an engine now could resolve `reason`.
pub const fn an_engine_may_help(reason: SendBlockReason) -> bool {
    matches!(
        reason,
        SendBlockReason::Preflight(PreflightBlockReason::NotReady | PreflightBlockReason::ByokNotRegistered)
            | SendBlockReason::NoModel
    )
}

/// Whether `submission` may invoke a slash command.
pub fn may_call(submission: &PromptSubmissionSnapshot) -> bool {
    crate::slash_call(&submission.text).is_some()
}

/// Exponential backoff in milliseconds for `failures` consecutive step failures, capped at 30 s.
pub const fn backoff_ms(failures: u32) -> u64 {
    match failures {
        0 => 0,
        1 => 500,
        2 => 1_000,
        3 => 2_000,
        4 => 4_000,
        5 => 8_000,
        6 => 16_000,
        _ => MAX_BACKOFF_MS,
    }
}

/// Read-only probe outcome for a message on an engine, distinguishing an item still lying in the
/// inbox from one already delivered into the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuedProbe {
    /// Neither in the inbox nor in the session's messages.
    Absent,
    /// Nor is there the chat it was sent to.
    NoChat,
    /// Still lying in the engine's inbox.
    StillQueued,
    /// Already delivered as a user message of the session.
    Delivered,
    /// Engine could not answer: transient failure, retry after backoff or reconnect.
    StillUnknown,
}

/// Sub-step while a message is leaving an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeavingStep {
    Withdraw,
    Ask,
}

/// Fence-clearing state of an [`OutgoingPlace::Unknown`] record whose words sit in the draft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnknownFence {
    #[default]
    Untouched,
    /// `Withdraw` completed on `engine`; next step probes read-only (`Ask`) to confirm it left the inbox.
    AskingAfterWithdraw,
    /// Confirmed absent from a revoked `engine`'s inbox while keeping its words in the draft.
    Cleared,
}

/// Where an outgoing message stands from press until it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum OutgoingPlace {
    /// Waits here (for an engine, its model, a command before it, or disk commit before leaving).
    /// `prior_engine` names an older engine from an unconfirmed attempt that may still hold it.
    Here {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prior_engine: Option<EngineGeneration>,
    },
    /// Handed over to `engine`, no answer yet.
    Going { engine: EngineGeneration },
    /// Admitted into `engine`'s inbox.
    There { engine: EngineGeneration },
    /// Leaving `engine`: withdrawing from its inbox or asking read-only by id.
    Leaving { engine: EngineGeneration, step: LeavingStep },
    /// Its words are in a draft again; nobody knows whether it arrived on `engine`.
    Unknown {
        engine: EngineGeneration,
        #[serde(default)]
        fence: UnknownFence,
    },
}

impl OutgoingPlace {
    pub const fn is_here(&self) -> bool {
        matches!(self, Self::Here { .. })
    }

    pub const fn engine(&self) -> Option<EngineGeneration> {
        match *self {
            Self::Here { prior_engine } => prior_engine,
            Self::Going { engine }
            | Self::There { engine }
            | Self::Leaving { engine, .. }
            | Self::Unknown { engine, .. } => Some(engine),
        }
    }
}

/// What the user asked to happen to an outgoing message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutgoingWish {
    #[default]
    None,
    /// Delete the queued message: withdraw if any engine holds it, never hand over again.
    Drop,
    /// Stop the waiting message: withdraw if needed and put back in its draft, never hand over again.
    BackToDraft,
    /// Send now: end what an outdated engine does and send first (steering) on the valid engine.
    Now,
}

/// The single step currently at work on an [`OutgoingRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActiveStep {
    Save { for_engine: Option<EngineGeneration> },
    Send { engine: EngineGeneration },
    Withdraw { engine: EngineGeneration },
    Ask { engine: EngineGeneration },
}

/// Status of the active interactive engine generation known to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveEngine {
    pub generation: EngineGeneration,
    pub fence_taken_back: bool,
}

/// What this run knows of the engines. It alone says of one that it is gone, replaced or lost, and what it can have
/// still. One runs at a time, and each has a higher generation than the one before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Engines {
    /// The last one there was. It took the place of every one before it, with what those had in their queues.
    newest: Option<EngineGeneration>,
    /// That one ended by itself.
    ended_by_itself: bool,
    /// The ones a folder was taken back from: whatever such a one has is to leave it.
    revoked: BTreeSet<EngineGeneration>,
    /// What they may have that is not to be carried out, by its chat.
    pub(crate) left: BTreeMap<SessionId, Left>,
    /// The chats whose queue was looked through in this run, while a file of an earlier one cannot be read. `None` when
    /// each was.
    pub(crate) unread: Option<BTreeSet<SessionId>>,
}

impl Engines {
    /// The engine of `generation` is or was there.
    fn there_is(&mut self, generation: EngineGeneration) {
        if self.newest < Some(generation) {
            (self.newest, self.ended_by_itself) = (Some(generation), false);
        }
    }

    /// The last one there was.
    pub(crate) const fn last(&self) -> Option<EngineGeneration> {
        self.newest
    }

    /// The engine of `generation` ended by itself.
    fn lose(&mut self, generation: EngineGeneration) {
        self.there_is(generation);
        self.ended_by_itself |= self.newest == Some(generation);
    }

    fn is_replaced(&self, generation: EngineGeneration) -> bool {
        self.newest > Some(generation)
    }

    /// Whether the engine of `generation` is no more, replaced or lost: nobody knows whether what it had is there still.
    pub(crate) fn is_gone(&self, generation: EngineGeneration) -> bool {
        self.is_replaced(generation) || (self.ended_by_itself && self.newest == Some(generation))
    }

    /// Whether what the engine of `generation` had in its queue waits for the next one that starts. The one that took its
    /// place has that by now, and one a folder was taken back from had to let go of it.
    fn leaves_its_queue(&self, generation: EngineGeneration) -> bool {
        !self.is_replaced(generation) && !self.is_revoked(generation)
    }

    /// Whether a folder was taken back from the engine of `generation`.
    pub fn is_revoked(&self, generation: EngineGeneration) -> bool {
        self.revoked.contains(&generation)
    }

    /// The engine of `generation` answers: what was in the queue of one before it is asked for there.
    pub(crate) fn answers(&mut self, generation: EngineGeneration) {
        self.there_is(generation);
        self.revoked.retain(|had| *had >= generation);
    }

    /// Another account is there, whose folders are others.
    pub(crate) fn folders_are_others(&mut self) {
        self.revoked.clear();
    }

    /// Whether the message `id` is still to be taken out of the queue of its chat.
    pub(crate) fn is_left(&self, id: &MessageId) -> bool {
        self.left.values().any(|left| left.has(id))
    }

    /// Something is to go to `chat`: first its queue is looked through once, if nobody can say whose what waits there is.
    pub(crate) fn is_asked_whose(&mut self, chat: &SessionId) {
        if self.unread.as_ref().is_some_and(|looked| !looked.contains(chat)) {
            self.left.entry(chat.clone()).or_default().is_asked_whose();
        }
    }

    /// Whether nothing may go to the chat of `rec` yet, for that has something that is not to be carried out.
    fn holds(&self, rec: &OutgoingRecord) -> bool {
        rec.submission.session_id.as_ref().is_some_and(|chat| self.left.contains_key(chat))
    }

    /// Goes on with what `since` knows.
    pub(crate) fn go_on_after(&mut self, since: Self) {
        since.newest.into_iter().for_each(|generation| self.there_is(generation));
        self.ended_by_itself |= since.ended_by_itself && self.newest == since.newest;
        self.revoked.extend(since.revoked);
        self.unread = since.unread;
        for (chat, left) in since.left {
            self.left.entry(chat).or_default().goes_on_with(left);
        }
    }
}

/// Presence of a specific engine generation referenced by an [`OutgoingRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnginePresence {
    /// Currently running, with whether a folder was taken back from its fence.
    Running { fence_taken_back: bool },
    /// None runs in its place: what it had in its queue waits there for the next one that starts. It stopped for want of
    /// use, or was lost.
    Dormant,
    /// Another one took its place, what it had was to leave it, or none is to start.
    Gone,
}

impl EnginePresence {
    /// What the engine of `generation` is while `running` runs, in a host that starts them as `may_start` says
    /// ([`OutgoingWorld::may_start`]).
    pub fn classify(
        engines: &Engines,
        running: Option<LiveEngine>,
        may_start: Option<bool>,
        generation: EngineGeneration,
    ) -> Self {
        match running {
            Some(live) if live.generation == generation || may_start.is_none() => {
                Self::Running { fence_taken_back: live.fence_taken_back }
            }
            _ if may_start == Some(true) && engines.leaves_its_queue(generation) => Self::Dormant,
            _ => Self::Gone,
        }
    }
}

/// Preflight decision for an outgoing message preparing its model and engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareDecision {
    DecideModel(Option<EngineModelRef>, Option<ReasoningVariantId>),
    Proceed,
    Wait,
    Refuse(SendBlockReason),
}

/// Completed background step result for `Withdraw` or `Ask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Withdrawn { id: MessageId, engine: EngineGeneration, result: Result<(), ControlFailure> },
    Asked { id: MessageId, engine: EngineGeneration, probe: QueuedProbe, fence_revoked: bool },
    TakenOut { chat: SessionId, engine: EngineGeneration, taken: TakenOut },
}

impl StepOutcome {
    pub const fn lost_withdraw(id: MessageId, engine: EngineGeneration) -> Self {
        Self::Withdrawn { id, engine, result: Err(ControlFailure::Unconfirmed) }
    }

    pub const fn lost_ask(id: MessageId, engine: EngineGeneration) -> Self {
        Self::Asked { id, engine, probe: QueuedProbe::StillUnknown, fence_revoked: false }
    }
}

/// Domain effects produced when settling a wire send attempt (`end_outgoing_send`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndedOutgoingSend {
    pub call_stopped: Option<SessionId>,
    pub read_again: Option<SessionId>,
    pub admitted: bool,
    pub command_unread: Option<DraftKey>,
    pub refused_file: Option<(DraftKey, RefusedFile)>,
    pub refused_prompt: Option<(DraftKey, DefiniteSendError)>,
    pub unconfirmed: bool,
    pub pump: bool,
}

/// One step emitted by the pure driver [`plan_outgoing_steps`] for the host to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutgoingStep {
    /// Finish a `Drop` wish locally: no engine that runs has the message. What a later one may have is left in its chat.
    DropLocal { id: MessageId },
    /// The same for a `BackToDraft` wish, or for what an earlier run did not send: the message is a draft again.
    ReturnToDraft { id: MessageId },
    /// Reset a record whose target engine vanished or lost its fence before wire send back to `Here`.
    ResetToHere { id: MessageId },
    /// Resolve model / start or retire an engine for a message waiting here or needing a read-only probe.
    PrepareEngine { id: MessageId },
    /// Commit `UnsentTexts` to disk (`for_engine = Some(gen)` before leaving for `gen`).
    Save { id: MessageId, for_engine: Option<EngineGeneration> },
    /// Hand the message over to `engine`.
    Send { id: MessageId, engine: EngineGeneration },
    /// Withdraw `item` from `session` on `engine` (`CancelQueued`).
    Withdraw { id: MessageId, engine: EngineGeneration, session: SessionId, item: InboxItemId },
    /// Probe `id` in `session` read-only on `engine` (`probe_queued`).
    Ask { id: MessageId, engine: EngineGeneration, session: SessionId },
    /// Take what is not to be carried out [in `chat`](Snapshot::left_in) out of the queue of `engine` ([`crate::take_out`]).
    TakeOut { chat: SessionId, engine: EngineGeneration },
}

/// World facts observed by [`plan_outgoing_steps`] on one pump.
pub struct OutgoingWorld<'a> {
    pub now_ms: u64,
    pub current_engine: Option<LiveEngine>,
    pub engines: &'a Engines,
    /// Whether an engine starts when one is needed. `None` in a host that starts none: the connection it was given
    /// answers for every engine there was.
    pub may_start: Option<bool>,
    pub blocked_by_call: &'a dyn Fn(&MessageId, &OutgoingRecord) -> bool,
}

impl OutgoingWorld<'_> {
    fn presence(&self, g: EngineGeneration) -> EnginePresence {
        EnginePresence::classify(self.engines, self.current_engine, self.may_start, g)
    }

    fn is_running(&self, g: EngineGeneration) -> bool {
        matches!(self.presence(g), EnginePresence::Running { .. })
    }

    fn is_revoked(&self, g: EngineGeneration) -> bool {
        self.engines.is_revoked(g) || matches!(self.presence(g), EnginePresence::Running { fence_taken_back: true })
    }

    fn next_valid_engine(&self, old: EngineGeneration) -> Option<EngineGeneration> {
        self.current_engine.filter(|c| c.generation != old && !c.fence_taken_back).map(|c| c.generation)
    }
}

/// What the next step of an [`OutgoingRecord`] waits for: queue-full refusal (woken as soon as any background lane
/// drains), transport/disk/probe backoff (woken on reconnect, disk recovery, or timer), or the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RetryWait {
    At(u64),
    UntilQueue(u64),
    /// An engine was lost that was [at something](ChatWas::AtWork) before it: it rests until the next message or press of
    /// the user, and goes out with that.
    UntilUser,
}

impl RetryWait {
    pub const fn due_ms(self) -> u64 {
        match self {
            Self::At(ms) | Self::UntilQueue(ms) => ms,
            Self::UntilUser => u64::MAX,
        }
    }
}

/// How the chat of a message was as the user sent it, which says what a loss of the engine makes of the message. None goes
/// to another engine by itself but one that was sent for that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ChatWas {
    /// This engine did not speak any more, and the page said so: what is sent then is for the one that comes next.
    CutOff(EngineGeneration),
    /// Nothing was at work there. The message comes back to the user.
    AtRest,
    /// The engine was at something there, of which nobody knows then how far it came. The message rests.
    AtWork,
}

/// One record per outgoing message, keyed by [`MessageId`] in [`crate::Snapshot::outgoing`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingRecord {
    pub key: DraftKey,
    /// The press it is of ([`PreparedPrompt`]).
    pub(crate) pressed: Press,
    pub(crate) whose: Whose,
    pub submission: PromptSubmissionSnapshot,
    pub confirmed: Draft,
    pub(crate) comments: Claim,
    pub place: OutgoingPlace,
    pub wish: OutgoingWish,
    pub(crate) starts_chat: bool,
    pub(crate) ends_edit: bool,
    pub(crate) repeats: Vec<Repeated>,
    pub(crate) unclear: Vec<Unclear>,
    pub(crate) is_unclear: bool,
    pub(crate) model_decided: bool,
    pub(crate) from_restart: bool,
    /// An earlier run sent it, and who is signed in is there and could not be read: whose it is shows once that is.
    pub(crate) is_of_unread: bool,
    /// From when on it waits for what holds the engine ([`SessionService::engine_is_held`]).
    pub(crate) held_since: Option<MonotonicInstant>,
    pub(crate) saved_for: Option<EngineGeneration>,
    pub(crate) disk_dirty: bool,
    /// The disk did not take it as that was last to have it, and nothing was written since.
    pub(crate) is_unwritten: bool,
    pub(crate) active_step: Option<ActiveStep>,
    pub(crate) failures: u32,
    pub(crate) retry_at_ms: Option<RetryWait>,
    pub(crate) chat_was: ChatWas,
    /// An engine has another message that says the same: out of its own engine it comes back into no draft.
    pub(crate) is_replaced: bool,
    /// The user took it back to go on writing it: it goes on in the composer of `key`, whatever is written there.
    pub(crate) is_to_edit: bool,
    /// The engine began what it calls ([`SessionService::call_begins`]).
    pub(crate) has_begun: bool,
    /// The commands an engine may have been at since this send began: what comes into the chat from then on can be
    /// theirs.
    pub(crate) beside: BTreeSet<MessageId>,
}

impl OutgoingRecord {
    pub(crate) fn from_prepared(prepared: &PreparedPrompt) -> Self {
        let model_decided = prepared.submission.model.is_some();
        Self {
            key: prepared.key.clone(),
            pressed: prepared.pressed,
            whose: prepared.whose.clone(),
            submission: prepared.submission.clone(),
            confirmed: prepared.confirmed.clone(),
            comments: prepared.comments.clone(),
            place: OutgoingPlace::Here { prior_engine: None },
            wish: OutgoingWish::None,
            starts_chat: prepared.starts_chat,
            ends_edit: prepared.ends_edit,
            repeats: prepared.repeats.clone(),
            unclear: prepared.unclear.clone(),
            is_unclear: prepared.is_unclear,
            model_decided,
            from_restart: false,
            is_of_unread: false,
            held_since: None,
            saved_for: None,
            disk_dirty: true,
            is_unwritten: false,
            active_step: None,
            failures: 0,
            retry_at_ms: None,
            chat_was: ChatWas::AtRest,
            is_replaced: false,
            is_to_edit: false,
            has_begun: false,
            beside: BTreeSet::new(),
        }
    }

    pub(crate) fn to_prepared(&self) -> PreparedPrompt {
        let mut submission = self.submission.clone();
        if self.wish == OutgoingWish::Now {
            submission.delivery = PromptDelivery::Steer;
        }
        PreparedPrompt {
            key: self.key.clone(),
            pressed: self.pressed,
            whose: self.whose.clone(),
            submission,
            confirmed: self.confirmed.clone(),
            starts_chat: self.starts_chat,
            commands: BTreeMap::new(),
            ends_edit: self.ends_edit,
            comments: self.comments.clone(),
            repeats: self.repeats.clone(),
            unclear: self.unclear.clone(),
            there: BTreeSet::new(),
            is_unclear: self.is_unclear,
        }
    }

    pub fn decide_model(&mut self, model: Option<EngineModelRef>, variant: Option<ReasoningVariantId>) {
        (self.confirmed.model, self.confirmed.variant) = (model.clone(), variant.clone());
        (self.submission.model, self.submission.variant) = (model, variant);
        self.model_decided = true;
        self.disk_dirty = true;
        self.saved_for = None;
    }

    pub fn follow(&mut self, started: &StartedChat) {
        if self.key == started.slot && self.submission.session_id.as_ref() == Some(&started.session) {
            self.key.session = Some(started.session.clone());
            self.disk_dirty = true;
        }
    }

    /// Whether this message's words currently sit in the composer / parked draft (`Unknown`).
    pub const fn is_in_draft(&self) -> bool {
        matches!(self.place, OutgoingPlace::Unknown { .. })
    }

    /// Whether it is in the draft and no engine is asked for it any more: only a step that was under way is waited for.
    const fn is_only_a_draft(&self) -> bool {
        matches!(self.place, OutgoingPlace::Unknown { fence: UnknownFence::Cleared, .. })
    }

    /// Place encoded to disk: when a pre-send `Save { for_engine: Some(engine) }` commits (or an older
    /// engine from a previous attempt may still hold it), the disk records `Going { engine }` so a crash
    /// probes `engine` read-only first (Rule 1 & 2).
    pub(crate) fn persisted_place(&self) -> OutgoingPlace {
        match (self.place, self.active_step, self.saved_for) {
            (OutgoingPlace::Here { .. }, Some(ActiveStep::Save { for_engine: Some(engine) }), _) => {
                OutgoingPlace::Going { engine }
            }
            (OutgoingPlace::Here { prior_engine }, _, saved) => match saved.or(prior_engine) {
                Some(engine) => OutgoingPlace::Going { engine },
                None => OutgoingPlace::Here { prior_engine: None },
            },
            (place, _, _) => place,
        }
    }

    /// The disk does not have this record as it is, so it leaves for no engine.
    const fn is_not_saved(&mut self) {
        self.saved_for = None;
        self.disk_dirty = true;
    }

    /// Whether an engine answered that it lets go of it. Nobody has it that is not found after that, and before it that says
    /// nothing.
    const fn was_let_go(&self) -> bool {
        matches!(
            self.place,
            OutgoingPlace::Leaving { step: LeavingStep::Ask, .. }
                | OutgoingPlace::Unknown { fence: UnknownFence::AskingAfterWithdraw, .. }
        )
    }

    /// Whether it is of an earlier run and was asked for often enough, if it is a command: an engine that could not be
    /// read just now was read by then.
    const fn was_asked_for(&self) -> bool {
        self.from_restart && self.failures >= 2
    }

    pub(crate) fn note_failure(&mut self, now_ms: u64) {
        self.active_step = None;
        self.failures = self.failures.saturating_add(1);
        self.waits(Some(RetryWait::At(now_ms.saturating_add(backoff_ms(self.failures)))));
    }

    pub(crate) fn note_queue_refused(&mut self, now_ms: u64) {
        self.active_step = None;
        self.failures = self.failures.saturating_add(1);
        self.waits(Some(RetryWait::UntilQueue(now_ms.saturating_add(backoff_ms(self.failures)))));
    }

    pub(crate) fn clear_backoff(&mut self) {
        self.failures = 0;
        self.waits(None);
    }

    /// What its next step waits for. Only the user ends the wait for the user.
    fn waits(&mut self, until: Option<RetryWait>) {
        if !self.waits_for_user() {
            self.retry_at_ms = until;
        }
    }

    /// It does not go out by itself. One that goes nowhere anyway does not wait for that.
    fn rests(&mut self) {
        if self.place.is_here() && self.goes_out() {
            self.retry_at_ms = Some(RetryWait::UntilUser);
        }
    }

    /// The user goes on with it, so what it rested for counts no more.
    pub(crate) fn goes_on(&mut self) {
        if self.waits_for_user() {
            (self.retry_at_ms, self.chat_was) = (None, ChatWas::AtRest);
        }
    }

    /// Whether it is still to be handed over: it is not taken back, not in the draft, and none an earlier run left,
    /// which is only asked for. What is behind one that is being handed over goes after it by itself, for that is done
    /// one after the other.
    pub(crate) fn goes_out(&self) -> bool {
        !matches!(self.place, OutgoingPlace::There { .. } | OutgoingPlace::Unknown { .. })
            && !matches!(self.active_step, Some(ActiveStep::Send { .. }))
            && matches!(self.wish, OutgoingWish::None | OutgoingWish::Now)
            && !self.from_restart
    }

    pub(crate) const fn is_being_sent(&self) -> bool {
        matches!(self.active_step, Some(ActiveStep::Send { .. }))
    }

    /// Whether it is none of the user's messages any more: they deleted it, or a later one says what it did. An engine
    /// that has it still is only told to let go of it, and nothing that is pressed on it changes that.
    pub(crate) fn is_given_up(&self) -> bool {
        self.wish == OutgoingWish::Drop || self.is_replaced
    }

    fn is_of_the_chat_of(&self, other: &Self) -> bool {
        match (&self.submission.session_id, &other.submission.session_id) {
            (Some(chat), Some(other)) => chat == other,
            _ => self.key == other.key,
        }
    }

    /// How its chat was as it was sent, and as whatever of `records` goes out there before it was: it does not overtake
    /// that. What an engine may have there is work of its own.
    fn chat_was(&self, records: &BTreeMap<MessageId, Self>) -> ChatWas {
        let up_to = records
            .values()
            .filter(|other| other.pressed <= self.pressed && !other.from_restart && other.is_of_the_chat_of(self));
        let was = up_to.map(|other| match other.place {
            OutgoingPlace::Here { .. } => other.chat_was,
            // Nobody knows yet whether it was handed over. If it was not, it is here again.
            OutgoingPlace::Going { .. } if other.pressed == self.pressed => other.chat_was,
            _ => ChatWas::AtWork,
        });
        was.max().filter(|_| !self.from_restart).unwrap_or(ChatWas::AtWork)
    }

    pub(crate) fn waits_for_user(&self) -> bool {
        self.retry_at_ms == Some(RetryWait::UntilUser)
    }

    pub const fn is_backing_off(&self) -> bool {
        self.retry_at_ms.is_some()
    }

    /// Whether it is a message, by what was in its draft at the press ([`Draft::says_something`]) and the comments that went
    /// along with it.
    pub fn says_something(&self) -> bool {
        self.confirmed.says_something() || !self.comments.is_empty()
    }

    pub const fn is_model_decided(&self) -> bool {
        self.model_decided
    }

    /// The model it goes out with, once that is decided.
    pub fn decided_model(&self) -> Option<(&EngineModelRef, Option<&ReasoningVariantId>)> {
        let model = self.submission.model.as_ref().filter(|_| self.model_decided)?;
        Some((model, self.submission.variant.as_ref()))
    }

    /// Whether nothing goes to its chat before it, for an engine may have it in its queue and nobody knows yet whose it is:
    /// whatever goes there has that engine go on with it.
    pub(crate) fn keeps_its_chat(&self) -> bool {
        self.is_of_unread && self.place.engine().is_some() && !self.is_in_draft()
    }

    /// Whether it waits until it is known who is signed in. One that is taken back is taken back before.
    pub(crate) fn waits_for_account(&self) -> bool {
        self.keeps_its_chat() && matches!(self.wish, OutgoingWish::None | OutgoingWish::Now)
    }

    pub const fn is_from_restart(&self) -> bool {
        self.from_restart
    }

    /// Whether it is on its way out of the engine that has it, which may not have heard of that yet: one the user removed
    /// is, whatever that engine says of it before it is at it.
    pub(crate) fn is_taken_out(&self) -> bool {
        self.wish == OutgoingWish::Drop
            || matches!(self.place, OutgoingPlace::Leaving { .. })
            || matches!(self.active_step, Some(ActiveStep::Withdraw { .. }))
    }

    /// Whether no engine was given it, nor is being given it now.
    pub(crate) fn is_with_none(&self) -> bool {
        matches!(self.place, OutgoingPlace::Here { .. } | OutgoingPlace::Going { .. })
            && !matches!(self.active_step, Some(ActiveStep::Send { .. }))
    }

    /// Whether it waits here, or is asked for or taken back before anything goes out: what the page shows as waiting,
    /// and what a stop takes back.
    pub(crate) fn waits_to_go_out(&self) -> bool {
        self.from_restart
            || self.waits_for_account()
            || matches!(self.place, OutgoingPlace::Here { .. } | OutgoingPlace::Leaving { .. })
    }

    /// Whether something of its chat has its turn before `self`, which is `id`: one that was sent before it, or one the
    /// user took back. Whatever goes to a chat has an engine go on with what waits there, also with that.
    fn is_behind_another(&self, id: &MessageId, records: &BTreeMap<MessageId, Self>) -> bool {
        let is_sent_before = |of: &Self| {
            self.wish != OutgoingWish::Now && of.pressed < self.pressed && (of.goes_out() || of.keeps_its_chat())
        };
        records.iter().any(|(other, of)| {
            other != id && (of.is_being_taken_back() || is_sent_before(of)) && of.is_of_the_chat_of(self)
        })
    }

    /// From when on it waits for what holds the engine. It asks for one more than once, and waits for that once.
    pub const fn held_since(&self) -> Option<MonotonicInstant> {
        self.held_since
    }

    /// Whether this record belongs to the chat of `key`: by session when bound, else by exact window draft key.
    pub fn belongs_to_chat(&self, key: &DraftKey) -> bool {
        match (&key.session, &self.submission.session_id, &self.key.session) {
            (Some(target), Some(sub_ses), _) if target == sub_ses => true,
            (Some(target), _, Some(key_ses)) if target == key_ses => true,
            _ => &self.key == key,
        }
    }

    pub fn evaluate_send_check(
        &self,
        ready: Option<(Option<EngineModelRef>, Option<ReasoningVariantId>)>,
        blocked: Option<SendBlockReason>,
        nothing: bool,
        is_answered: bool,
        has_lazy: bool,
    ) -> PrepareDecision {
        if matches!(self.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft) {
            // An engine only lets go of it: it runs on nothing, and nobody pays for that.
            return PrepareDecision::Proceed;
        }
        if let Some((model, variant)) = ready {
            return if self.model_decided && self.submission.model == model && self.submission.variant == variant {
                PrepareDecision::Proceed
            } else {
                PrepareDecision::DecideModel(model, variant)
            };
        }
        let silent =
            nothing || blocked.is_none() || blocked == Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
        if self.model_decided && silent {
            return PrepareDecision::Proceed;
        }
        let Some(reason) = blocked.filter(|_| !nothing) else {
            return PrepareDecision::Wait;
        };
        if self.model_decided || is_answered || !has_lazy || !an_engine_may_help(reason) {
            PrepareDecision::Refuse(reason)
        } else {
            PrepareDecision::Proceed
        }
    }

    fn session_and_item(&self, id: &MessageId) -> Option<(SessionId, InboxItemId)> {
        Some((self.submission.session_id.clone()?, InboxItemId::new(id.as_str()).ok()?))
    }
}

/// What the user wants of a message that none of the engines that run is asked for. The next one that runs lets go of it
/// before anything goes to its chat ([`Snapshot::is_left_in_the_queue`]).
fn finish_here(id: &MessageId, wish: OutgoingWish) -> OutgoingStep {
    match wish {
        OutgoingWish::Drop => OutgoingStep::DropLocal { id: id.clone() },
        OutgoingWish::None | OutgoingWish::BackToDraft | OutgoingWish::Now => {
            OutgoingStep::ReturnToDraft { id: id.clone() }
        }
    }
}

/// Pure driver: computes at most one next step per record from [`OutgoingWorld`].
pub fn plan_outgoing_steps(
    records: &BTreeMap<MessageId, OutgoingRecord>,
    world: &OutgoingWorld<'_>,
) -> Vec<OutgoingStep> {
    let mut ordered: Vec<(&MessageId, &OutgoingRecord)> = records.iter().collect();
    // In the order they were sent in: one that is sent once more is behind those sent since.
    ordered.sort_by_key(|(_, rec)| (rec.wish != OutgoingWish::Now, rec.pressed));
    // Whether an engine lets go of one the user removed is known first: what says it goes out whole then, or without it.
    let is_removed =
        |repeated: &Repeated| records.get(&repeated.message).is_some_and(|rec| rec.wish == OutgoingWish::Drop);
    let world = OutgoingWorld {
        blocked_by_call: &|id, rec| {
            rec.repeats.iter().any(is_removed) || rec.is_behind_another(id, records) || (world.blocked_by_call)(id, rec)
        },
        ..*world
    };
    // What is left there is no engine's to go on with.
    let is_free = |(id, rec): &(&MessageId, &OutgoingRecord)| rec.place.is_here() || !world.engines.is_left(id);
    let left = world.engines.left.iter().filter_map(|(chat, left)| left.step(chat, records, &world));
    let steps = ordered.into_iter().filter(is_free).filter_map(|(id, rec)| plan_one_record(id, rec, &world));
    left.chain(steps).collect()
}

fn plan_one_record(id: &MessageId, rec: &OutgoingRecord, world: &OutgoingWorld<'_>) -> Option<OutgoingStep> {
    let is_due = rec.retry_at_ms.is_none_or(|wait| world.now_ms >= wait.due_ms());
    if rec.active_step.is_some() || !is_due || rec.waits_for_account() {
        return None;
    }
    if rec.from_restart {
        let Some(engine) = rec.place.engine() else {
            return Some(finish_here(id, rec.wish));
        };
        if rec.is_being_taken_back() {
            return Some(finish_here(id, rec.wish));
        }
        let target = world.is_running(engine).then_some(engine).or_else(|| world.current_engine.map(|e| e.generation));
        return Some(match (target, rec.submission.session_id.clone()) {
            (Some(ask_gen), Some(session)) => OutgoingStep::Ask { id: id.clone(), engine: ask_gen, session },
            (Some(_), None) => finish_here(id, rec.wish),
            (None, _) => OutgoingStep::PrepareEngine { id: id.clone() },
        });
    }
    match rec.place {
        OutgoingPlace::Here { prior_engine } => plan_here(id, rec, prior_engine, world),
        OutgoingPlace::Going { engine } => plan_going(id, rec, engine, world),
        OutgoingPlace::There { engine } => plan_there(id, rec, engine, world),
        OutgoingPlace::Leaving { engine, step } => plan_leaving(id, rec, engine, step, world),
        OutgoingPlace::Unknown { engine, fence } => plan_unknown(id, rec, engine, fence, world),
    }
}

fn plan_here(
    id: &MessageId,
    rec: &OutgoingRecord,
    prior_engine: Option<EngineGeneration>,
    world: &OutgoingWorld<'_>,
) -> Option<OutgoingStep> {
    // What is left there is taken out for itself.
    if let Some(old) = prior_engine.filter(|_| !world.engines.is_left(id)) {
        let leaves_old = matches!(rec.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft)
            || world.current_engine.is_none_or(|cur| cur.generation != old);
        if world.is_running(old)
            && leaves_old
            && let Some((session, item)) = rec.session_and_item(id)
        {
            return Some(OutgoingStep::Withdraw { id: id.clone(), engine: old, session, item });
        }
    }
    match rec.wish {
        OutgoingWish::Drop => Some(OutgoingStep::DropLocal { id: id.clone() }),
        OutgoingWish::BackToDraft => Some(OutgoingStep::ReturnToDraft { id: id.clone() }),
        OutgoingWish::None | OutgoingWish::Now => {
            if (world.blocked_by_call)(id, rec) {
                return None;
            }
            if !rec.model_decided {
                return Some(OutgoingStep::PrepareEngine { id: id.clone() });
            }
            match world.current_engine {
                Some(eng) if !eng.fence_taken_back => {
                    if world.engines.holds(rec) {
                        None
                    } else if rec.saved_for != Some(eng.generation) {
                        Some(OutgoingStep::Save { id: id.clone(), for_engine: Some(eng.generation) })
                    } else {
                        Some(OutgoingStep::Send { id: id.clone(), engine: eng.generation })
                    }
                }
                _ => Some(OutgoingStep::PrepareEngine { id: id.clone() }),
            }
        }
    }
}

fn plan_going(
    id: &MessageId,
    rec: &OutgoingRecord,
    engine: EngineGeneration,
    world: &OutgoingWorld<'_>,
) -> Option<OutgoingStep> {
    match rec.wish {
        OutgoingWish::Drop => Some(OutgoingStep::DropLocal { id: id.clone() }),
        OutgoingWish::BackToDraft => Some(OutgoingStep::ReturnToDraft { id: id.clone() }),
        OutgoingWish::None | OutgoingWish::Now => {
            if !world.is_running(engine) || world.is_revoked(engine) {
                Some(OutgoingStep::ResetToHere { id: id.clone() })
            } else if rec.saved_for != Some(engine) {
                Some(OutgoingStep::Save { id: id.clone(), for_engine: Some(engine) })
            } else {
                Some(OutgoingStep::Send { id: id.clone(), engine })
            }
        }
    }
}

fn plan_there(
    id: &MessageId,
    rec: &OutgoingRecord,
    engine: EngineGeneration,
    world: &OutgoingWorld<'_>,
) -> Option<OutgoingStep> {
    let revoked = world.is_revoked(engine);
    let must_leave = matches!(rec.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft) || revoked;
    match world.presence(engine) {
        EnginePresence::Running { .. } => {
            if must_leave {
                rec.session_and_item(id).map(|(session, item)| OutgoingStep::Withdraw {
                    id: id.clone(),
                    engine,
                    session,
                    item,
                })
            } else {
                rec.disk_dirty.then(|| OutgoingStep::Save { id: id.clone(), for_engine: Some(engine) })
            }
        }
        EnginePresence::Dormant => {
            if must_leave {
                Some(OutgoingStep::PrepareEngine { id: id.clone() })
            } else {
                rec.disk_dirty.then(|| OutgoingStep::Save { id: id.clone(), for_engine: Some(engine) })
            }
        }
        EnginePresence::Gone => {
            let (OutgoingWish::None | OutgoingWish::Now) = rec.wish else { return Some(finish_here(id, rec.wish)) };
            let Some(session) = rec.submission.session_id.clone().filter(|_| !revoked) else {
                return Some(OutgoingStep::ResetToHere { id: id.clone() });
            };
            // No engine is started to ask for it: the next one that runs says it.
            let next = world.next_valid_engine(engine);
            next.map(|engine| OutgoingStep::Ask { id: id.clone(), engine, session })
        }
    }
}

fn plan_leaving(
    id: &MessageId,
    rec: &OutgoingRecord,
    engine: EngineGeneration,
    step: LeavingStep,
    world: &OutgoingWorld<'_>,
) -> Option<OutgoingStep> {
    if world.is_running(engine) {
        return match step {
            LeavingStep::Withdraw => rec.session_and_item(id).map(|(session, item)| OutgoingStep::Withdraw {
                id: id.clone(),
                engine,
                session,
                item,
            }),
            LeavingStep::Ask => {
                rec.submission.session_id.clone().map(|session| OutgoingStep::Ask { id: id.clone(), engine, session })
            }
        };
    }
    Some(match rec.wish {
        OutgoingWish::Drop | OutgoingWish::BackToDraft => finish_here(id, rec.wish),
        OutgoingWish::None | OutgoingWish::Now => OutgoingStep::ResetToHere { id: id.clone() },
    })
}

fn plan_unknown(
    id: &MessageId,
    rec: &OutgoingRecord,
    engine: EngineGeneration,
    fence: UnknownFence,
    world: &OutgoingWorld<'_>,
) -> Option<OutgoingStep> {
    let ask_or_withdraw = || match fence {
        UnknownFence::AskingAfterWithdraw => {
            rec.submission.session_id.clone().map(|session| OutgoingStep::Ask { id: id.clone(), engine, session })
        }
        UnknownFence::Untouched => rec.session_and_item(id).map(|(session, item)| OutgoingStep::Withdraw {
            id: id.clone(),
            engine,
            session,
            item,
        }),
        UnknownFence::Cleared => None,
    };
    match rec.wish {
        OutgoingWish::Drop => {
            if world.is_running(engine) && fence != UnknownFence::Cleared {
                ask_or_withdraw()
            } else {
                Some(OutgoingStep::DropLocal { id: id.clone() })
            }
        }
        OutgoingWish::BackToDraft => {
            if world.is_running(engine) && fence != UnknownFence::Cleared {
                ask_or_withdraw()
            } else {
                Some(OutgoingStep::ReturnToDraft { id: id.clone() })
            }
        }
        OutgoingWish::None | OutgoingWish::Now => {
            if world.is_running(engine) && world.is_revoked(engine) && fence != UnknownFence::Cleared {
                ask_or_withdraw()
            } else {
                rec.disk_dirty.then(|| OutgoingStep::Save { id: id.clone(), for_engine: Some(engine) })
            }
        }
    }
}

impl Snapshot {
    /// The message `id` on its way as it goes out, with all that is known of the commands it takes to look for.
    pub fn prepared(&self, id: &MessageId) -> Option<PreparedPrompt> {
        let rec = self.outgoing.get(id)?;
        let earlier = || rec.unclear.iter().map(|sent| &sent.submission.message_id);
        let there = earlier().filter(|earlier| self.stays_there(earlier)).cloned().collect();
        Some(PreparedPrompt { commands: self.commands_of(earlier().chain([id])), there, ..rec.to_prepared() })
    }

    /// An engine has the message `id`, and if that is a command nothing there says so by its name. What the user took back
    /// of it meanwhile is not carried out if it waits there. Returns the chat of the command.
    fn has_run(&mut self, id: &MessageId, rec: &OutgoingRecord) -> Option<SessionId> {
        let command = self.commands.get_mut(id)?;
        command.is_not_found = false;
        command.said = (rec.wish != OutgoingWish::Drop).then(|| Box::new(PersistedOutgoing::from_record(rec)));
        let chat = command.chat.clone();
        if matches!(rec.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft) {
            self.is_left_in_the_queue(&OutgoingRecord { is_unclear: true, ..rec.clone() });
        }
        Some(chat)
    }

    /// The commands an engine may be at in the chat of the message `id`: of whichever run, unless it never went out or
    /// what became of it is known.
    fn commands_at_work_beside(&self, id: &MessageId) -> BTreeSet<MessageId> {
        let chat = self.outgoing.get(id).and_then(|rec| rec.submission.session_id.as_ref());
        let of_chat = self.commands.iter().filter(|(_, of)| of.may_be_at_work() && Some(&of.chat) == chat);
        of_chat.map(|(other, _)| other).filter(|other| *other != id && !self.is_admitted(other)).cloned().collect()
    }
}

impl SessionService {
    /// Updates `OutgoingRecord`s when a new chat slot becomes a session.
    pub fn follow_started_outgoing(&mut self, started: &StartedChat) {
        let mut changed = false;
        for rec in self.snapshot.outgoing.values_mut() {
            let before = rec.key.clone();
            rec.follow(started);
            changed |= rec.key != before;
        }
        if changed {
            self.snapshot.sync_outgoing_to_unsent();
        }
    }

    /// The files of the draft of `key` are what `now` says of each, given what was known of it: that is how they go out.
    /// One that is not known to be the same makes the draft another message than the one that came back into it.
    pub fn look_at_files(&mut self, key: &DraftKey, now: &dyn Fn(&str, Option<FileVersion>) -> Option<FileVersion>) {
        let back = self.back_in(key);
        let Some(draft) = self.snapshot.drafts.get_mut(key) else { return };
        let known = std::mem::take(&mut draft.revisions);
        for url in draft.attachments.iter().map(|file| &file.url) {
            let version = now(url, known.get(url).copied());
            if !same_revision(known.get(url), version.as_ref()) {
                draft.made_of = None;
            }
            version.map(|version| draft.revisions.insert(url.clone(), version));
        }
        let named =
            mentioned_in(&draft.text, &draft.mentions).into_iter().filter_map(|(_, mention)| match &mention.of {
                Mentioned::File { url, .. } => Some((url.clone(), now(url, None)?)),
                _ => None,
            });
        draft.named = named.collect();
        self.snapshot.keep_unsent_with_back(key, &back, &mut self.typed);
    }

    /// What was in the files of `id` as it was sent, where that was read since. What is known of a file as it was at another
    /// press says nothing of this one.
    pub fn note_files_read(&mut self, id: &MessageId, files: &BTreeMap<String, FileVersion>) {
        if files.is_empty() {
            return;
        }
        let Snapshot { outgoing, submissions, sent_files, .. } = &mut self.snapshot;
        for (url, known) in sent_files.get_mut(id).into_iter().flatten() {
            files.get(url).filter(|read| read.told == known.told).into_iter().for_each(|read| *known = *read);
        }
        let of_record = outgoing.get_mut(id).map(|rec| {
            rec.disk_dirty = true;
            (&mut rec.confirmed, &mut rec.submission.parts)
        });
        let sent = submissions.get_mut(id).map(|sent| (&mut sent.confirmed, &mut sent.submission.parts));
        for (draft, parts) in of_record.into_iter().chain(sent) {
            draft.files_read(parts, files);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// Records whether the model of `id` was already resolved at press time.
    pub fn set_outgoing_model_decided(&mut self, id: &MessageId, decided: bool) {
        if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
            rec.model_decided = decided;
            rec.disk_dirty = true;
            self.snapshot.sync_outgoing_to_unsent();
        }
    }

    /// Assigns the resolved `(model, variant)` to `id` in `Snapshot::outgoing`.
    pub fn decide_outgoing_model(
        &mut self,
        id: &MessageId,
        model: Option<EngineModelRef>,
        variant: Option<ReasoningVariantId>,
    ) {
        if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
            rec.decide_model(model, variant);
            self.snapshot.sync_outgoing_to_unsent();
        }
    }

    /// Wakes every outgoing record waiting on retry backoff (called when connection or disk is back).
    pub fn wake_outgoing_backoff(&mut self) {
        self.wake_outgoing_backoff_if(false);
    }

    /// Wakes outgoing retry backoff; when `queue_only` is true, wakes only records held back by a full queue.
    pub fn wake_outgoing_backoff_if(&mut self, queue_only: bool) {
        for record in self.snapshot.outgoing.values_mut() {
            if !queue_only || matches!(record.retry_at_ms, Some(RetryWait::UntilQueue(_))) {
                record.waits(None);
            }
        }
        if !queue_only {
            self.snapshot.engines.left.values_mut().for_each(Left::retries);
        }
    }

    /// The engine of `generation` ended by itself. Nobody knows what it was at, so nothing goes out by itself any more: of
    /// what waits here, or would wait here again because of it, [the chat](ChatWas) says what becomes. An engine the host
    /// replaced is no loss.
    pub fn engine_lost(&mut self, generation: EngineGeneration) {
        self.snapshot.engines.lose(generation);
        self.nothing_goes_on_without_its_engine(Some(generation));
    }

    /// The engine there was is over with what it was at: `lost` by itself, or with the sign-in it was started for.
    pub(crate) fn nothing_goes_on_without_its_engine(&mut self, lost: Option<EngineGeneration>) {
        let records = &self.snapshot.outgoing;
        let had: Vec<_> = records.iter().map(|(id, rec)| (id.clone(), rec.chat_was(records))).collect();
        for (id, chat_was) in had {
            let Some(rec) = self.snapshot.outgoing.get_mut(&id) else { continue };
            rec.chat_was = chat_was;
            // It is for the next one. One that was started for it is lost like any other.
            if lost.is_some_and(|generation| chat_was == ChatWas::CutOff(generation)) {
                continue;
            }
            let is_here = rec.place.is_here();
            self.outlived.insert(id.clone());
            if is_here {
                self.is_here_again(&id);
            }
        }
    }

    /// Another account is there, or an earlier run left them: what comes back here of the messages `goes_on` does not say
    /// waits until the user goes on in its chat, as [after a loss](Self::engine_lost).
    pub(crate) fn nothing_goes_on_by_itself(&mut self, goes_on: &BTreeSet<MessageId>) {
        self.outlived.extend(self.snapshot.outgoing.keys().filter(|id| !goes_on.contains(*id)).cloned());
    }

    /// `id` is here again. Whether it goes on by itself is up to [that](Self::nothing_goes_on_by_itself). What the user
    /// sent once more meanwhile, or has in a draft, goes out as that and not as this one: whether it is still to go.
    fn is_here_again(&mut self, id: &MessageId) -> bool {
        if self.snapshot.outgoing.get(id).is_some_and(|rec| rec.is_with_none() && self.is_said_again(rec)) {
            self.finish_outgoing_return_to_draft(id);
            return false;
        }
        if self.outlived.contains(id)
            && let Some(record) = self.snapshot.outgoing.get_mut(id)
        {
            if record.chat_was != ChatWas::AtWork && record.goes_out() {
                self.returned_queued.push(record.key.clone());
                self.finish_outgoing_return_to_draft(id);
                return false;
            }
            record.rests();
        }
        true
    }

    /// Records the user's wish (`Drop`, `BackToDraft`, `Now`) on `id`, with which they go on. Returns `true` if `id` is
    /// tracked.
    pub fn set_outgoing_wish(&mut self, id: &MessageId, wish: OutgoingWish) -> bool {
        self.outlived.remove(id);
        self.snapshot.outgoing.get_mut(id).into_iter().for_each(OutgoingRecord::goes_on);
        self.has_wish(id, wish)
    }

    /// [`Self::set_outgoing_wish`] by what became of another message: that is no press, so what rests goes on resting.
    pub(crate) fn has_wish(&mut self, id: &MessageId, wish: OutgoingWish) -> bool {
        let mut purge_copy = None;
        let mut made_of = Vec::new();
        {
            let Some(record) = self.snapshot.outgoing.get_mut(id) else { return false };
            if record.is_given_up() {
                return true;
            }
            record.wish = wish;
            record.is_to_edit &= wish == OutgoingWish::BackToDraft;
            record.retry_at_ms = None;
            record.disk_dirty = true;
            made_of.extend(record.repeats.iter().map(|repeated| repeated.message.clone()));
            if wish == OutgoingWish::Drop {
                let was_in_draft = record.is_in_draft();
                let copy = record.clone();
                if let OutgoingPlace::Unknown { engine, fence } = record.place {
                    let step = match fence {
                        UnknownFence::AskingAfterWithdraw => LeavingStep::Ask,
                        UnknownFence::Untouched | UnknownFence::Cleared => LeavingStep::Withdraw,
                    };
                    record.place = OutgoingPlace::Leaving { engine, step };
                }
                purge_copy = was_in_draft.then_some(copy);
            }
        }
        if let Some(rec_copy) = purge_copy {
            self.removes_draft_of(id, &rec_copy);
        }
        // An engine may have it as the message it was before the user sent it again: that is taken back with it, and no more
        // once it is to go out after all.
        let is_taken_back = |wish| matches!(wish, OutgoingWish::Drop | OutgoingWish::BackToDraft);
        let is_meant = |rec: &OutgoingRecord| rec.wish != wish && (is_taken_back(wish) || is_taken_back(rec.wish));
        made_of.retain(|earlier| self.snapshot.outgoing.get(earlier).is_some_and(is_meant));
        for earlier in made_of {
            self.has_wish(&earlier, wish);
        }
        self.snapshot.sync_outgoing_to_unsent();
        true
    }

    /// The user stops what goes on in the chat of `key`. Every message that is shown there as waiting is taken back, also
    /// one another window sent; one no engine has is in its draft at once. Returns them with the windows they are of.
    pub fn stop_waiting_in(&mut self, key: &DraftKey) -> Vec<(MessageId, WindowId)> {
        let is_meant =
            |rec: &OutgoingRecord| rec.waits_to_go_out() && rec.wish != OutgoingWish::Drop && rec.belongs_to_chat(key);
        let meant = self.snapshot.outgoing.iter().filter(|(_, rec)| is_meant(rec));
        let meant: Vec<_> = meant.map(|(id, rec)| (id.clone(), rec.key.window, rec.place)).collect();
        for (id, _, place) in &meant {
            self.set_outgoing_wish(id, OutgoingWish::BackToDraft);
            if *place == (OutgoingPlace::Here { prior_engine: None }) {
                self.finish_outgoing_return_to_draft(id);
            }
        }
        meant.into_iter().map(|(id, window, _)| (id, window)).collect()
    }

    /// The user does not want the message `item` any more that waits in the chat of `key`. Returns what the engine is to
    /// be asked for when only that knows of it.
    pub fn delete_waiting(&mut self, key: &DraftKey, item: &InboxItemId) -> Result<Option<EngineControl>, DomainError> {
        let is_set_aside = self.withdraw_aside(key, item);
        let is_kept = |id: MessageId| self.is_unwanted(&id);
        if is_set_aside || MessageId::new(item.as_str()).is_ok_and(is_kept) {
            return Ok(None);
        }
        let session = key.session.clone().ok_or(DomainError::UnknownSession)?;
        Ok(Some(EngineControl::CancelQueued { session, item: item.clone() }))
    }

    /// The user does not want the message `id` any more. One that is a draft again while an engine may have it goes there as
    /// well as here. Whether that is for this host to see to.
    pub(crate) fn is_unwanted(&mut self, id: &MessageId) -> bool {
        let engine = self.snapshot.engines.last().unwrap_or_else(|| EngineGeneration::new(1));
        let Snapshot { outgoing, submissions, .. } = &mut self.snapshot;
        if let Some(sent) = submissions.get(id).filter(|sent| sent.is_unknown() && !outgoing.contains_key(id)) {
            let place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Untouched };
            let back = OutgoingRecord::from_prepared(&PreparedPrompt::again(sent));
            outgoing.insert(id.clone(), OutgoingRecord { place, is_unclear: true, ..back });
        }
        self.set_outgoing_wish(id, OutgoingWish::Drop)
    }

    /// The user wants the message `item` sent now, in `tier`: whichever engine it goes to has it in that.
    pub(crate) fn wants_now(&mut self, item: &InboxItemId, tier: Option<PermissionTier>) {
        let Ok(id) = MessageId::new(item.as_str()) else { return };
        if !self.set_outgoing_wish(&id, OutgoingWish::Now) {
            return;
        }
        let is_another = |rec: &&mut OutgoingRecord| rec.submission.tier != tier;
        if let Some((rec, tier)) = self.snapshot.outgoing.get_mut(&id).filter(is_another).zip(tier) {
            let agent = agent_of_tier(tier, Some(ENGINE_AGENT)).map(ToOwned::to_owned);
            (rec.submission.tier, rec.submission.agent) = (Some(tier), agent);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The host asks everything under the engine of `generation` now, and `running` is the one that runs.
    pub fn note_engines(&mut self, generation: EngineGeneration, running: Option<LiveEngine>) {
        let engines = &mut self.snapshot.engines;
        engines.there_is(generation);
        if let Some(LiveEngine { generation, fence_taken_back }) = running {
            engines.there_is(generation);
            if fence_taken_back {
                engines.revoked.insert(generation);
            } else {
                engines.revoked.remove(&generation);
            }
        }
    }

    /// Marks `step` as started on its record (if any), updating `place` where beginning the step moves it.
    pub fn begin_outgoing_step(&mut self, step: &OutgoingStep) {
        match step {
            OutgoingStep::Save { id, for_engine } => {
                if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    rec.active_step = Some(ActiveStep::Save { for_engine: *for_engine });
                    // Written is the record as it is now. What changes from here on is not.
                    rec.disk_dirty = false;
                }
                self.another_command_goes(id);
                self.snapshot.sync_outgoing_to_unsent();
            }
            OutgoingStep::Send { id, engine } => {
                let prepared = self.snapshot.outgoing.get(id).map(OutgoingRecord::to_prepared);
                let beside = self.snapshot.commands_at_work_beside(id);
                if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    rec.beside = beside;
                    rec.place = OutgoingPlace::Going { engine: *engine };
                    (rec.active_step, rec.has_begun) = (Some(ActiveStep::Send { engine: *engine }), false);
                }
                if let Some(prepared) = prepared {
                    self.begin_prompt_submission(prepared);
                }
                self.snapshot.sync_outgoing_to_unsent();
            }
            OutgoingStep::Withdraw { id, engine, .. } => {
                if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    if !rec.is_in_draft() || rec.wish == OutgoingWish::Drop {
                        rec.place = OutgoingPlace::Leaving { engine: *engine, step: LeavingStep::Withdraw };
                    }
                    rec.active_step = Some(ActiveStep::Withdraw { engine: *engine });
                    rec.disk_dirty = true;
                }
                self.snapshot.sync_outgoing_to_unsent();
            }
            OutgoingStep::Ask { id, engine, .. } => {
                // Where it is only its answer says.
                let asked = self.snapshot.outgoing.get_mut(id);
                asked.into_iter().for_each(|rec| rec.active_step = Some(ActiveStep::Ask { engine: *engine }));
                self.snapshot.sync_outgoing_to_unsent();
            }
            OutgoingStep::DropLocal { id } => {
                self.finish_outgoing_drop(id);
            }
            OutgoingStep::ReturnToDraft { id } => {
                self.finish_outgoing_return_to_draft(id);
            }
            OutgoingStep::ResetToHere { id } => {
                if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    if matches!(rec.place, OutgoingPlace::There { .. } | OutgoingPlace::Leaving { .. }) {
                        rec.is_unclear = true;
                    }
                    rec.place = OutgoingPlace::Here { prior_engine: None };
                    rec.active_step = None;
                    rec.saved_for = None;
                    rec.clear_backoff();
                    rec.disk_dirty = true;
                }
                if let Some(session) = self.snapshot.outgoing.get(id).and_then(|rec| rec.submission.session_id.clone())
                {
                    self.snapshot.forget_admitted(&session, id);
                }
                if self.is_here_again(id) {
                    self.snapshot.submissions.remove(id);
                }
                self.snapshot.sync_outgoing_to_unsent();
            }
            OutgoingStep::TakeOut { chat, engine } => {
                self.snapshot.engines.left.get_mut(chat).into_iter().for_each(|left| left.begins(*engine));
            }
            OutgoingStep::PrepareEngine { .. } => {}
        }
    }

    /// A turn began in `chat`, which is that of the message `of`, if the engine says so. A command that is with the
    /// engine has begun with it, unless it is the turn of a message of its own or of one that was there before. What may
    /// be a command is not known to be one before it was looked at, and that hands it to no engine.
    pub(crate) fn call_begins(&mut self, chat: &SessionId, of: Option<&str>) {
        if of.is_some_and(|of| self.snapshot.is_from_here(of)) {
            return;
        }
        let Snapshot { outgoing, commands, .. } = &mut self.snapshot;
        let may_begin = |command: &CommandSent| &command.chat == chat && of.is_none_or(|of| !command.sent.had(of));
        let here = outgoing.iter_mut().filter(|(id, _)| commands.get(*id).is_some_and(may_begin));
        let with_the_engine = here.filter(|(_, rec)| matches!(rec.active_step, Some(ActiveStep::Send { .. })));
        with_the_engine.for_each(|(_, rec)| rec.has_begun = true);
    }

    /// The message `id` is written down to go out. If it is a command, whatever comes after what its chat had says
    /// nothing any more of those that may have gone there before, nor of one that is looking at the chat, and nothing of
    /// this one while an engine may still be at one of those it was looked at beside.
    fn another_command_goes(&mut self, id: &MessageId) {
        let Snapshot { commands, admitted, outgoing, .. } = &mut self.snapshot;
        let Some(mut goes) = commands.remove(id) else { return };
        (goes.may_run, goes.is_not_found) = (true, false);
        let is_known = |id: &MessageId| admitted.values().any(|messages| messages.contains(id));
        for (_, of) in commands.iter_mut().filter(|(before, of)| of.chat == goes.chat && !is_known(before)) {
            of.sent.is_followed_by(id, &goes.sent);
        }
        let looks = |rec: &&mut OutgoingRecord| {
            rec.submission.session_id.as_ref() == Some(&goes.chat)
                && matches!(rec.active_step, Some(ActiveStep::Send { .. }))
        };
        for rec in outgoing.values_mut().filter(looks) {
            rec.beside.insert(id.clone());
        }
        commands.insert(id.clone(), goes);
        self.snapshot.finds_those_alike(id);
    }

    /// A queued background job (`Save`, `Send`, `Withdraw`, `Ask`) was refused by a full lane or cancelled
    /// before running: ends ONLY that step and schedules backoff retry (woken immediately when lane drains).
    pub fn outgoing_step_not_begun(&mut self, id: &MessageId, now_ms: u64) {
        self.send_did_not_begin(id);
        if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
            if matches!(rec.active_step, Some(ActiveStep::Save { .. })) {
                rec.is_not_saved();
            }
            rec.note_queue_refused(now_ms);
        }
        self.is_here_again(id);
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// If `id` was being sent, nothing of that reached the engine: it is here as it was before.
    fn send_did_not_begin(&mut self, id: &MessageId) {
        let Snapshot { outgoing, submissions, .. } = &mut self.snapshot;
        let Some(rec) = outgoing.get_mut(id) else { return };
        let Some(ActiveStep::Send { engine }) = rec.active_step else { return };
        rec.active_step = None;
        if !matches!(rec.place, OutgoingPlace::There { .. }) {
            rec.place = OutgoingPlace::Here { prior_engine: rec.is_unclear.then_some(engine) };
        }
        if let Some(sent) = submissions.get_mut(id) {
            if let Some(cause) = sent.unconfirmed {
                sent.forget_last_attempt();
                sent.state = SubmissionState::Unconfirmed { cause };
            } else {
                submissions.remove(id);
            }
        }
    }

    /// The write a `Save` step for `for_engine` waited for ended: `saved` is what the disk said. Only that lets the
    /// message leave for that engine, and only as it was written: one that changed since is written once more.
    pub fn settle_outgoing_save(
        &mut self,
        id: &MessageId,
        for_engine: Option<EngineGeneration>,
        saved: bool,
        now_ms: u64,
    ) {
        let Some(rec) = self.snapshot.outgoing.get_mut(id) else { return };
        let Some(ActiveStep::Save { for_engine: asked }) = rec.active_step else { return };
        if asked.is_some() && asked != for_engine {
            // An earlier write, with that of the message as it goes out now still under way behind it.
            return;
        }
        (rec.active_step, rec.is_unwritten) = (None, !saved);
        if asked != for_engine {
            // A write from before the message was sent once more.
            rec.is_not_saved();
        } else if saved {
            rec.saved_for = for_engine.filter(|_| !rec.disk_dirty);
            rec.clear_backoff();
        } else {
            rec.is_not_saved();
            rec.note_failure(now_ms);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The engine of `engine` was told to let go of `id`, and `result` is what it answered. Once it answered, what it has of
    /// it says where that is; else it is told once more.
    pub fn settle_outgoing_withdraw(
        &mut self,
        id: &MessageId,
        engine: EngineGeneration,
        result: Result<(), ControlFailure>,
        now_ms: u64,
    ) {
        let Some(rec) = self.snapshot.outgoing.get_mut(id) else { return };
        if rec.active_step != Some(ActiveStep::Withdraw { engine }) {
            return;
        }
        rec.active_step = None;
        if rec.is_only_a_draft() {
            return self.finish_outgoing_return_to_draft(id);
        }
        if !lets_go(result) {
            if !rec.is_in_draft() && rec.place.engine() == Some(engine) {
                // Also when the engine said meanwhile that it has it.
                rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw };
            }
            rec.note_failure(now_ms);
        } else if matches!(rec.place, OutgoingPlace::Unknown { engine: e, .. } if e == engine)
            && rec.wish != OutgoingWish::Drop
        {
            rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::AskingAfterWithdraw };
        } else if rec.place.engine() == Some(engine) {
            rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Ask };
        }
        rec.disk_dirty = true;
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// Settles a read-only `Ask` (`probe_queued`) step on `engine`.
    pub fn settle_outgoing_ask(
        &mut self,
        id: &MessageId,
        engine: EngineGeneration,
        outcome: QueuedProbe,
        engine_fence_taken_back: bool,
        now_ms: u64,
    ) {
        let is_left = self.snapshot.engines.is_left(id);
        let Some(rec) = self.snapshot.outgoing.get_mut(id) else { return };
        if rec.active_step != Some(ActiveStep::Ask { engine }) {
            return;
        }
        rec.active_step = None;
        let chat = rec.submission.session_id.clone().filter(|_| outcome == QueuedProbe::NoChat);
        if chat.is_some_and(|chat| self.chat_never_began(&chat)) {
            // It is in its draft with everything else of that chat.
            return;
        }
        let Some(rec) = self.snapshot.outgoing.get_mut(id) else { return };
        let is_never_known = rec.was_asked_for() && self.snapshot.commands.contains_key(id);
        if rec.is_only_a_draft() {
            return self.finish_outgoing_return_to_draft(id);
        }
        if is_left && outcome != QueuedProbe::Delivered {
            // The user took it back since it was asked for: only what lets go of it says where it is.
            return;
        }
        match outcome {
            // It took no id along, so nobody may ever know. The user says what becomes of it then.
            QueuedProbe::StillUnknown if is_never_known => match rec.wish {
                OutgoingWish::Drop => self.finish_outgoing_drop(id),
                _ => self.finish_outgoing_return_to_draft(id),
            },
            QueuedProbe::StillUnknown => {
                rec.note_failure(now_ms);
                self.snapshot.sync_outgoing_to_unsent();
            }
            QueuedProbe::Delivered => {
                rec.clear_backoff();
                let rec = rec.clone();
                let ran = self.snapshot.has_run(id, &rec);
                self.settle_outgoing_delivered(id);
                if let Some(chat) = ran {
                    self.snapshot.finds_what_was_called(&chat);
                    self.snapshot.forgets_what_was_carried_out(&chat);
                    self.snapshot.sync_outgoing_to_unsent();
                }
            }
            QueuedProbe::StillQueued => {
                let is_to_stay = rec.from_restart || !rec.is_in_draft();
                rec.from_restart = false;
                if is_to_stay && !engine_fence_taken_back && matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now)
                {
                    rec.clear_backoff();
                    let mut rec_copy = rec.clone();
                    rec_copy.place = OutgoingPlace::There { engine };
                    rec_copy.disk_dirty = true;
                    let sub_rec = self.make_admitted_submission_record(&rec_copy);
                    self.record_admitted(&sub_rec);
                    self.purge_draft_copies_of(id, &rec_copy);
                    self.snapshot.outgoing.insert(id.clone(), rec_copy);
                    self.snapshot.submissions.remove(id);
                } else {
                    if rec.is_in_draft() && rec.wish != OutgoingWish::Drop {
                        rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Untouched };
                    } else {
                        rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw };
                    }
                    rec.note_failure(now_ms);
                    rec.disk_dirty = true;
                }
                self.snapshot.sync_outgoing_to_unsent();
            }
            QueuedProbe::Absent | QueuedProbe::NoChat => {
                rec.clear_backoff();
                if let Some(command) = self.snapshot.commands.get_mut(id) {
                    command.is_not_found = true;
                }
                let was_there_on_gone =
                    !rec.from_restart && matches!(rec.place, OutgoingPlace::There { engine: old } if old != engine);
                let (wish, from_restart, already_in_draft) = (rec.wish, rec.from_restart, rec.is_in_draft());
                if let Some(session) = rec.submission.session_id.clone() {
                    self.snapshot.forget_admitted(&session, id);
                    if let Ok(item) = InboxItemId::new(id.as_str())
                        && let Some(timeline) = self.snapshot.timelines.get_mut(&session)
                    {
                        timeline.dock_mut().apply(InboxEvent::Cancelled { id: item });
                    }
                }
                let is_removed = wish == OutgoingWish::Drop;
                match wish {
                    OutgoingWish::Drop | OutgoingWish::BackToDraft => {
                        let rec = self.snapshot.outgoing.get_mut(id).filter(|rec| rec.was_let_go());
                        if let Some(rec) = rec.filter(|_| is_removed || !already_in_draft) {
                            // Nobody has it: sent once more it is another message.
                            rec.place = OutgoingPlace::Here { prior_engine: None };
                            rec.is_unclear = false;
                        }
                        if is_removed {
                            self.finish_outgoing_drop(id);
                        } else {
                            self.finish_outgoing_return_to_draft(id);
                        }
                    }
                    OutgoingWish::None | OutgoingWish::Now => {
                        if from_restart || was_there_on_gone {
                            self.finish_outgoing_return_to_draft(id);
                        } else if already_in_draft {
                            if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                                rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Cleared };
                                rec.disk_dirty = true;
                            }
                            self.snapshot.sync_outgoing_to_unsent();
                        } else {
                            if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                                rec.place = OutgoingPlace::Here { prior_engine: None };
                                rec.saved_for = None;
                                rec.disk_dirty = true;
                            }
                            if self.is_here_again(id) {
                                self.snapshot.submissions.remove(id);
                            }
                            self.snapshot.sync_outgoing_to_unsent();
                            if wish == OutgoingWish::Now {
                                self.makes_room_for(id);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The message `id` is to go out now and no engine has it: what its chat does ends, or it waited for that. Asked only
    /// now, that cannot end the turn the message itself began.
    fn makes_room_for(&mut self, id: &MessageId) {
        let session = self.snapshot.outgoing.get(id).and_then(|rec| rec.submission.session_id.clone());
        if let Some(Ok(asked)) = session.map(|session| self.snapshot.request_stop(&session)) {
            self.effects.extend(asked.map(SessionEffect::Dock));
        }
    }

    /// The message `id` does not go out. A command whose chat was looked at and that did not go there since is with no
    /// engine, whichever it was on its way to, and what comes in its chat is of the others there.
    fn stops_before_it_goes(&mut self, id: &MessageId) {
        let Snapshot { outgoing, commands, .. } = &mut self.snapshot;
        let Some(rec) = outgoing.get_mut(id).filter(|_| commands.contains_key(id)) else { return };
        let is_with_none =
            !rec.is_unclear && !rec.from_restart && !matches!(rec.active_step, Some(ActiveStep::Send { .. }));
        if is_with_none && matches!(rec.place, OutgoingPlace::Going { .. }) {
            rec.place = OutgoingPlace::Here { prior_engine: None };
            commands.values_mut().for_each(|of| drop(of.sent.others.remove(id)));
            outgoing.values_mut().for_each(|rec| rec.beside.retain(|other| other != id));
        }
    }

    /// Completes a `Drop` wish once no engine holds `id`: removes from `outgoing`, `submissions`, and its draft. Where a
    /// later message or draft says it and an engine may have it after all, it is asked for before that one goes out.
    pub(crate) fn finish_outgoing_drop(&mut self, id: &MessageId) {
        self.stops_before_it_goes(id);
        if let Some(rec) = self.snapshot.outgoing.get(id).cloned() {
            self.snapshot.is_left_in_the_queue(&rec);
        }
        let mut unknown = None;
        if let Some(rec) = self.snapshot.outgoing.remove(id) {
            self.removes_draft_of(id, &rec);
            if let Some(session) = &rec.submission.session_id {
                self.snapshot.forget_admitted(session, id);
            }
            if rec.key.session.is_none()
                && let Some(session) = &rec.submission.session_id
                && !self.snapshot.is_admitted(id)
            {
                self.snapshot.chat_not_begun(session);
            }
            if (rec.place.engine().is_some() || rec.is_unclear) && self.is_said_again(&rec) {
                let cause = codepuppy_contracts::session::AmbiguousSendCause::DurabilityUnconfirmed;
                let (state, unconfirmed) = (SubmissionState::Unconfirmed { cause }, Some(cause));
                unknown = Some(SubmissionRecord { state, unconfirmed, ..self.make_admitted_submission_record(&rec) });
            }
        }
        self.snapshot.submissions.remove(id);
        self.release_unused_latest(id);
        self.snapshot.submissions.extend(unknown.map(|sent| (id.clone(), sent)));
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// Completes returning `id` to its draft (in the composer, or beside it while something newer is written)
    /// and removes `id` from `outgoing`. If `id` had already been sent toward an engine (e.g. restored after
    /// restart when `Ask` answered `Absent`), keeps an unconfirmed `SubmissionRecord`: resending reuses `id`, and it is
    /// asked for before its words go out again.
    pub fn finish_outgoing_return_to_draft(&mut self, id: &MessageId) {
        self.stops_before_it_goes(id);
        let Some(mut rec) = self.snapshot.outgoing.remove(id) else {
            self.snapshot.submissions.remove(id);
            self.release_unused_latest(id);
            return self.snapshot.sync_outgoing_to_unsent();
        };
        if let Some(session) = &rec.submission.session_id {
            self.snapshot.forget_admitted(session, id);
        }
        let is_said_again = rec.is_replaced || self.is_said_again(&rec);
        let goes_on_in = std::mem::take(&mut rec.is_to_edit).then(|| rec.key.clone());
        if let Some(session) = rec.submission.session_id.as_ref().filter(|_| is_said_again) {
            // Another one has its words. The tier the user chose with it is the chat's until they choose again.
            let tier = self.snapshot.tier_after(&rec.submission);
            let press = LastPress { is_unheard: true, ..LastPress::new(id.clone(), rec.pressed, tier) };
            self.is_pressed_last(session, press);
        }
        if rec.place.engine().is_some() || rec.is_unclear {
            // An engine may have it, so the draft goes by its id: said before the draft is written, which keeps that for
            // the next run too.
            let mut sent = self.make_admitted_submission_record(&rec);
            let cause = codepuppy_contracts::session::AmbiguousSendCause::DurabilityUnconfirmed;
            (sent.state, sent.unconfirmed) = (SubmissionState::Unconfirmed { cause }, Some(cause));
            self.snapshot.submissions.insert(id.clone(), sent);
            if goes_on_in.is_some() || rec.wish == OutgoingWish::BackToDraft {
                // The user took it back: the next engine that has it does not carry it out.
                self.snapshot.is_left_in_the_queue(&rec);
            }
            if !rec.is_in_draft() && !is_said_again {
                rec.key = self.put_back(rec.to_prepared());
            }
            if !is_said_again {
                self.snapshot.latest.insert(rec.key.clone(), id.clone());
            }
            if let Some(ActiveStep::Withdraw { engine } | ActiveStep::Ask { engine }) = rec.active_step {
                // It ends before the message goes out again: else it takes that one from the queue.
                rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Cleared };
                (rec.wish, rec.from_restart, rec.disk_dirty) = (OutgoingWish::None, false, true);
                self.snapshot.outgoing.insert(id.clone(), rec);
            }
        } else {
            if !is_said_again {
                self.put_back(rec.to_prepared());
            }
            if rec.key.session.is_none()
                && let Some(session) = &rec.submission.session_id
                && !self.snapshot.is_admitted(id)
            {
                self.snapshot.chat_not_begun(session);
            }
            self.snapshot.submissions.remove(id);
            self.release_unused_latest(id);
        }
        // A window that is closed has no composer to go on in.
        let goes_on_in = goes_on_in.filter(|key| !self.closed.contains(&key.window));
        if let Some((key, item)) = goes_on_in.zip(InboxItemId::new(id.as_str()).ok()) {
            self.goes_on_from_beside(&key, &item);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// `id` may be no submission any more. A composer that was about it is about the last message again that came back
    /// into it and that nobody knows the outcome of.
    pub(crate) fn release_unused_latest(&mut self, id: &MessageId) {
        let Snapshot { latest, submissions, .. } = &self.snapshot;
        if submissions.contains_key(id) {
            return;
        }
        let about = latest.iter().filter(|(_, latest)| *latest == id).map(|(key, _)| key.clone());
        for key in about.collect::<Vec<_>>() {
            let sent = |back: &Repeated| self.snapshot.submissions.get(&back.message);
            let before =
                self.back_in(&key).into_iter().rfind(|back| sent(back).is_some_and(SubmissionRecord::is_unknown));
            match before {
                Some(back) => _ = self.snapshot.latest.insert(key, back.message),
                None => _ = self.snapshot.latest.remove(&key),
            }
        }
    }

    fn make_admitted_submission_record(&self, rec: &OutgoingRecord) -> SubmissionRecord {
        SubmissionRecord {
            key: rec.key.clone(),
            pressed: rec.pressed,
            whose: rec.whose.clone(),
            submission: rec.submission.clone(),
            confirmed: rec.confirmed.clone(),
            state: SubmissionState::Sending,
            unconfirmed: None,
            seq: self.handed_over_at(&rec.submission.message_id, rec.pressed),
            sent_before: None,
            sent_before_seq: None,
            repeats: rec.repeats.clone(),
            unclear: rec.unclear.clone(),
            ends_edit: rec.ends_edit,
            is_stopped: false,
            comments: rec.comments.clone(),
        }
    }

    /// Settles `id` as delivered (seen as a user message of the chat): updates admission projection,
    /// purges the drafts by id, and ends `outgoing`.
    pub(crate) fn settle_outgoing_delivered(&mut self, id: &MessageId) {
        if let Some(mut sub) = self.snapshot.submissions.remove(id) {
            sub.forget_last_attempt();
            self.record_admitted(&sub);
        } else {
            self.has_arrived_by_its_record(id);
        }
        let removed = self.snapshot.outgoing.remove(id);
        if let Some(rec) = removed.as_ref().filter(|rec| rec.wish == OutgoingWish::Drop) {
            self.comments_sent(id, &rec.key, rec.comments.clone());
        }
        self.purge_draft_copies_by_id(id, removed.as_ref(), false);
        self.goes_on_without(id);
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// An engine has `id`, of which this run knows no attempt: what goes on without it does so as after any other.
    fn has_arrived_by_its_record(&mut self, id: &MessageId) {
        let known = self.snapshot.outgoing.get(id).filter(|_| !self.snapshot.is_admitted(id));
        if let Some(sent) = known.map(|rec| self.make_admitted_submission_record(rec)) {
            self.record_admitted(&sent);
        }
    }

    /// Takes an arrived message (and any earlier messages it repeated) by id out of every composer (`drafts`, `back`,
    /// `comments`). The drafts no composer has lose it in [`crate::Snapshot::sync_outgoing_to_unsent`].
    pub(crate) fn purge_draft_copies_of(&mut self, message: &MessageId, rec: &OutgoingRecord) {
        self.purge_draft_copies_by_id(message, Some(rec), false);
    }

    /// The user does not want the message `rec` any more: the draft it is goes. One that was made of it is another one.
    pub(crate) fn removes_draft_of(&mut self, message: &MessageId, rec: &OutgoingRecord) {
        self.purge_draft_copies_by_id(message, Some(rec), true);
    }

    pub(crate) fn purge_draft_copies_by_id(
        &mut self,
        message: &MessageId,
        rec: Option<&OutgoingRecord>,
        is_removed: bool,
    ) {
        let is_gone =
            |id: &MessageId| id == message || rec.is_some_and(|r| r.repeats.iter().any(|rep| &rep.message == id));

        let mut keys_to_clean: BTreeSet<DraftKey> = self
            .back
            .iter()
            .filter(|(_, back)| back.iter().any(|r| is_gone(&r.message)))
            .map(|(k, _)| k.clone())
            .collect();
        if let Some(rec) = rec {
            keys_to_clean.insert(rec.key.clone());
        }

        for key in keys_to_clean {
            let back = self.back_in(&key);
            if is_removed && back.last().is_none_or(|own| own.message != *message) {
                self.snapshot.drafts.entry(key).and_modify(|draft| draft.loses_agent_of(is_gone));
                continue;
            }
            let mut draft = self.snapshot.drafts.remove(&key).unwrap_or_default();
            let there = there_in(&draft.text, &back);
            let is_back = there.iter().any(is_gone);
            if is_back {
                draft.text = without(&draft.text, &back, is_gone);
                draft.awaits_files_of.retain(|id| !is_gone(id) || !there.contains(id));
                if let Some(rec) = rec {
                    draft.attachments.retain(|file| {
                        !rec.confirmed.attachments.contains(file)
                            || !crate::prompt::same_revision(
                                rec.confirmed.revisions.get(&file.url),
                                draft.revisions.get(&file.url),
                            )
                    });
                    draft.prune_revisions();
                    if (&draft.model, &draft.variant) == (&rec.confirmed.model, &rec.confirmed.variant) {
                        (draft.model, draft.variant) = (None, None);
                    }
                    if rec.comments.is_sure && !rec.comments.is_empty() {
                        self.snapshot.without_comments_of(&key, &rec.comments);
                    }
                } else if draft.text.is_empty() {
                    draft.attachments.clear();
                    draft.revisions.clear();
                    (draft.model, draft.variant) = (None, None);
                    self.snapshot.clear_comments(&key);
                }
            }
            draft.loses_agent_of(is_gone);
            if !draft.is_blank() {
                self.snapshot.drafts.insert(key.clone(), draft);
            }
            if let Some(back) = self.back.get_mut(&key) {
                back.retain(|repeated| !is_gone(&repeated.message));
            }
            if is_back {
                let remaining = self.back_in(&key);
                self.snapshot.keep_unsent_with_back(&key, &remaining, &mut self.typed);
            }
            self.release_attachments(&key);
        }
    }

    /// Engine SSE reported `InboxEvent::Enqueued` for `item` on `generation`. What still hands it over ends with its own
    /// answer: until then it can put it there once more.
    pub(crate) fn on_outgoing_inbox_enqueued(&mut self, generation: EngineGeneration, item: &InboxItemId) {
        let Ok(id) = MessageId::new(item.as_str()) else { return };
        let known = self.snapshot.outgoing.get(&id).filter(|_| !self.snapshot.engines.is_left(&id));
        let should_admit = known.is_some_and(|rec| {
            matches!(
                rec.place,
                OutgoingPlace::Going { engine } | OutgoingPlace::Unknown { engine, .. } if engine == generation
            ) || (rec.from_restart && !matches!(rec.place, OutgoingPlace::Here { .. } | OutgoingPlace::Leaving { .. }))
        });
        if should_admit {
            let under_way = self.snapshot.outgoing.get(&id).and_then(|rec| rec.active_step);
            if self.snapshot.submissions.contains_key(&id) {
                let _ = self.settle_prompt_submission(&id, PromptReceipt::from(PromptAdmission::Admitted));
            } else {
                self.has_arrived_by_its_record(&id);
            }
            let rec_for_purge = self.snapshot.outgoing.get(&id).filter(|r| r.is_in_draft()).cloned();
            if let Some(rec_copy) = rec_for_purge {
                self.purge_draft_copies_of(&id, &rec_copy);
            }
            if let Some(rec) = self.snapshot.outgoing.get_mut(&id) {
                (rec.place, rec.active_step) = (OutgoingPlace::There { engine: generation }, under_way);
                rec.from_restart = false;
                rec.disk_dirty = true;
                rec.clear_backoff();
            }
            self.snapshot.sync_outgoing_to_unsent();
        }
    }

    /// Whether `id` still awaits the outcome of a `Send` step targeting `engine` (false if `id` already ended).
    pub fn outgoing_awaits_send_from(&self, id: &MessageId, engine: Option<EngineGeneration>) -> bool {
        let Some(engine) = engine else { return true };
        match self.snapshot.outgoing.get(id) {
            Some(rec) => {
                rec.active_step == Some(ActiveStep::Send { engine }) || rec.place == OutgoingPlace::Going { engine }
            }
            None => false,
        }
    }

    /// Synchronizes `OutgoingRecord` when `settle_prompt_submission` finishes a `Send` attempt.
    pub(crate) fn sync_outgoing_after_send_settled(&mut self, id: &MessageId, outcome: &SubmitOutcome) {
        let engine = self
            .snapshot
            .outgoing
            .get(id)
            .and_then(|rec| rec.place.engine())
            .unwrap_or_else(|| EngineGeneration::new(1));

        match outcome {
            SubmitOutcome::Admitted { session_id, .. } => {
                let already_delivered = self.snapshot.commands.contains_key(id)
                    || session_id
                        .as_ref()
                        .and_then(|ses| self.snapshot.timeline(ses))
                        .is_some_and(|t| t.message(id).is_some());
                let mut release_key = None;
                if already_delivered {
                    let rec = self.snapshot.outgoing.remove(id);
                    rec.iter().for_each(|rec| _ = self.snapshot.has_run(id, rec));
                    release_key = rec.map(|rec| rec.key);
                } else if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    if matches!(rec.active_step, Some(ActiveStep::Send { .. })) {
                        rec.active_step = None;
                    }
                    if !matches!(rec.place, OutgoingPlace::Leaving { .. }) {
                        rec.place = OutgoingPlace::There { engine };
                    }
                    if let Some(ses) = session_id
                        && rec.key.session.is_none()
                    {
                        rec.key.session = Some(ses.clone());
                    }
                    rec.from_restart = false;
                    rec.clear_backoff();
                    rec.disk_dirty = true;
                    release_key = Some(rec.key.clone());
                }
                if let Some(key) = release_key {
                    self.release_attachments(&key);
                    self.let_go(&key);
                }
                if let Some(chat) = self.snapshot.commands.get(id).map(|command| command.chat.clone()) {
                    self.snapshot.finds_what_was_called(&chat);
                }
            }
            SubmitOutcome::Rejected { .. } => {
                if let Some(rec) = self.snapshot.outgoing.remove(id)
                    && rec.wish == OutgoingWish::Drop
                {
                    self.removes_draft_of(id, &rec);
                }
            }
            SubmitOutcome::Unconfirmed { .. } => {
                let mut drop_copy = None;
                if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                    if matches!(rec.active_step, Some(ActiveStep::Send { .. })) {
                        rec.active_step = None;
                    }
                    rec.is_unclear = true;
                    rec.clear_backoff();
                    rec.disk_dirty = true;
                    if rec.wish == OutgoingWish::Drop {
                        rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw };
                        drop_copy = Some(rec.clone());
                    } else {
                        rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Untouched };
                    }
                }
                if let Some(rec_copy) = drop_copy {
                    self.removes_draft_of(id, &rec_copy);
                }
            }
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// Leaves any unsent `Here` outgoing records or unanswered chat in `slot`, returning the session id if bound.
    pub fn leave_here_or_unanswered(&mut self, slot: &DraftKey) -> Option<SessionId> {
        let ids: Vec<_> = self
            .snapshot
            .outgoing
            .iter()
            .filter(|(_, r)| r.place.is_here() && &r.key == slot)
            .map(|(id, _)| id.clone())
            .collect();
        let unsent = ids.iter().filter_map(|id| self.leave_unsent_outgoing(id)).last();
        self.leave_unanswered_chat(slot).or(unsent)
    }

    /// Something holds the engine the messages here are to go to, and only the one that asked for it waits there. Every
    /// other one that would go out now waits for the same from `now` on, each chat for itself. `has_way` as in
    /// [`Snapshot::has_to_follow`](crate::Snapshot::has_to_follow).
    pub fn engine_is_held(&mut self, now: MonotonicInstant, has_way: bool) {
        let snapshot = &self.snapshot;
        let waits = |(id, rec): &(&MessageId, &OutgoingRecord)| {
            let is_next = rec.place.is_here() && rec.goes_out() && rec.held_since.is_none();
            is_next && !rec.is_behind_another(id, &snapshot.outgoing) && !snapshot.has_to_follow(rec, has_way)
        };
        let held: Vec<_> = snapshot.outgoing.iter().filter(waits).map(|(id, _)| id.clone()).collect();
        for id in held {
            self.snapshot.outgoing.entry(id).and_modify(|rec| rec.held_since = Some(now));
        }
    }

    /// Returns all `Here` outgoing records matching `of` back to their draft.
    pub fn take_back_here_matching(&mut self, of: impl Fn(&DraftKey) -> bool) -> Vec<(MessageId, WindowId)> {
        let ids: Vec<_> = self
            .snapshot
            .outgoing
            .iter()
            .filter(|(_, r)| r.place.is_here() && of(&r.key))
            .map(|(id, r)| (id.clone(), r.key.window))
            .collect();
        for (id, _) in &ids {
            self.finish_outgoing_return_to_draft(id);
        }
        ids
    }

    /// Prepares a new outgoing submission with resolved draft model, comments, and `model_decided`.
    pub fn prepare_outgoing_submission(
        &mut self,
        key: &DraftKey,
        choice: ModelChoice,
        directory: CanonicalDirectory,
        delivery: PromptDelivery,
        ids: &dyn IdMintPort,
        outdated: &[CommentedLine],
    ) -> Result<MessageId, DomainError> {
        let (model, variant, is_decided) = self.pressed_with(key).unwrap_or(choice);
        self.apply(Command::SetDraftModel { key: key.clone(), model, variant })?;
        let prepared = self.prepare_with_comments(
            key,
            directory,
            PromptOrigin::for_followup(delivery),
            ids,
            &|line: &CommentedLine| outdated.contains(line),
        )?;
        let id = prepared.submission().message_id.clone();
        self.set_outgoing_model_decided(&id, is_decided);
        self.is_made_of_question(key, &id);
        Ok(id)
    }

    /// Settles a completed `Withdraw` or `Ask` step outcome.
    pub fn settle_step_outcome(&mut self, outcome: StepOutcome, now_ms: u64) {
        match outcome {
            StepOutcome::Withdrawn { id, engine, result } => {
                self.settle_outgoing_withdraw(&id, engine, result, now_ms);
            }
            StepOutcome::Asked { id, engine, probe, fence_revoked } => {
                let revoked = fence_revoked || self.snapshot.engines.is_revoked(engine);
                self.settle_outgoing_ask(&id, engine, probe, revoked, now_ms);
            }
            StepOutcome::TakenOut { chat, engine, taken } => self.settle_taken_out(&chat, engine, taken, now_ms),
        }
    }

    /// Settles a completed wire send attempt and returns the domain effects for the host to raise.
    pub fn end_outgoing_send(
        &mut self,
        id: &MessageId,
        sent_engine: Option<EngineGeneration>,
        receipt: PromptReceipt,
        is_current: bool,
    ) -> EndedOutgoingSend {
        if !self.outgoing_awaits_send_from(id, sent_engine) {
            return EndedOutgoingSend::default();
        }
        self.note_files_read(id, &receipt.files);
        let is_there = |rec: &&mut OutgoingRecord| matches!(rec.place, OutgoingPlace::There { .. });
        if let Some(rec) = self.snapshot.outgoing.get_mut(id).filter(is_there) {
            // The engine said so before.
            rec.active_step = None;
            return EndedOutgoingSend { pump: true, ..EndedOutgoingSend::default() };
        }
        let sub_rec = self.snapshot.submissions.get(id);
        let sent_in = sub_rec.map(|r| r.key.clone());
        let called = sub_rec.filter(|r| may_call(&r.submission)).and_then(|r| r.submission.session_id.clone());
        if self.settle_stopped(id, &receipt) {
            return EndedOutgoingSend { call_stopped: called, ..EndedOutgoingSend::default() };
        }
        if is_current && receipt.held_back == Some(HeldBack::OldFence) {
            self.send_did_not_begin(id);
            self.is_here_again(id);
            self.snapshot.sync_outgoing_to_unsent();
            return EndedOutgoingSend { pump: true, ..EndedOutgoingSend::default() };
        }
        if is_current && let Some(HeldBack::Command(command)) = receipt.held_back {
            // It stays on its way to that engine: written down with what it calls it goes out.
            if let Some(rec) = self.snapshot.outgoing.get_mut(id) {
                (rec.active_step, rec.has_begun) = (None, false);
                rec.is_not_saved();
                let (beside, of) = (std::mem::take(&mut rec.beside), (rec.submission.session_id.clone(), rec.pressed));
                let others = self.snapshot.commands_of(&beside).into_iter();
                let others = others.map(|(id, other)| (id, other.as_named())).collect();
                if let (Some(chat), pressed) = of {
                    let sent = SentCommand { others, ..command };
                    let (made, alike) = (BTreeSet::new(), BTreeSet::new());
                    let (may_run, is_not_found, said) = (false, false, None);
                    let of = CommandSent { chat, pressed, sent, may_run, is_not_found, said, made, alike };
                    self.snapshot.commands.insert(id.clone(), of);
                }
            }
            self.snapshot.sync_outgoing_to_unsent();
            return EndedOutgoingSend { pump: true, ..EndedOutgoingSend::default() };
        }
        if let Some(why) = receipt.held_back {
            self.prompt_not_sent(id);
            let mut out = EndedOutgoingSend::default();
            if let Some(key) = sent_in {
                match why {
                    HeldBack::CommandUnread => out.command_unread = Some(key),
                    HeldBack::Command(_) | HeldBack::OldFence => {}
                    HeldBack::File(f) => out.refused_file = Some((key, f)),
                }
            }
            return out;
        }
        let receipt = if is_current || receipt.definitely_refused() {
            receipt
        } else {
            PromptReceipt { command: receipt.command, ..PromptReceipt::unanswered() }
        };
        let Ok(outcome) = self.settle_prompt_submission(id, receipt) else {
            return EndedOutgoingSend::default();
        };
        let mut out = EndedOutgoingSend { pump: true, ..EndedOutgoingSend::default() };
        if matches!(outcome, SubmitOutcome::Rejected { .. } | SubmitOutcome::Unconfirmed { .. }) {
            out.read_again = called;
        }
        match outcome {
            SubmitOutcome::Admitted { .. } => out.admitted = true,
            SubmitOutcome::Rejected { error, is_shown, .. } => {
                out.refused_prompt = sent_in.filter(|_| !is_shown).map(|key| (key, error));
            }
            SubmitOutcome::Unconfirmed { .. } => out.unconfirmed = true,
        }
        out
    }
}

impl crate::Snapshot {
    /// The engine that had `id` has it no more: what comes of it from here on is said by its next hand-over.
    fn forget_admitted(&mut self, session: &SessionId, id: &MessageId) {
        self.sent_files.remove(id);
        if let Some(ids) = self.admitted.get_mut(session) {
            ids.retain(|admitted| admitted != id);
        }
    }

    pub fn here_ids(&self) -> Vec<(MessageId, bool)> {
        self.outgoing.iter().filter(|(_, r)| r.place.is_here()).map(|(id, r)| (id.clone(), r.from_restart)).collect()
    }

    pub fn unconfirmed_in_window(&self, window: WindowId) -> impl Iterator<Item = &MessageId> {
        let of_window = move |sent: &&SubmissionRecord| {
            sent.key.window == window && matches!(sent.state, SubmissionState::Unconfirmed { .. })
        };
        self.submissions.values().filter(of_window).map(|sent| &sent.submission.message_id)
    }

    /// Whether the message `item` is on its way to the next engine, as the user wants it sent now: what the one it was at
    /// says of that is nothing to him.
    pub fn is_moving(&self, item: &InboxItemId) -> bool {
        let rec = MessageId::new(item.as_str()).ok().and_then(|id| self.outgoing.get(&id));
        rec.filter(|rec| rec.wish == OutgoingWish::Now).is_some_and(|rec| match rec.place {
            OutgoingPlace::There { engine } => self.engines.is_revoked(engine),
            place => !matches!(place, OutgoingPlace::Unknown { .. }),
        })
    }
}
