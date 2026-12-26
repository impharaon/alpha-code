//! What left the composer and is not the engine's yet.
//!
//! From the press on a message is fixed and no part of the draft any more: what is typed then is the next one. It
//! waits until it is handed to the engine, is on its way, and belongs to the chat once the engine has it. One that
//! does not arrive, as far as anybody knows, is in the draft it came from again, before what was written there
//! since. Until it is handed over it is kept on the disk like what was typed.
//!
//! Which words of a draft came back is known for as long as nobody changed them. The same words typed again are not
//! those: no late answer takes them away. A draft that goes out with words of a message nobody knows the outcome of
//! is a new one, so the engine is asked for that message first and gets only what it does not have.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId, MessageId, SessionId, WindowId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};

use crate::comments::{Claim, ReviewComment, is_comments};
use crate::composer::{SentCommand, mention_parts};
use crate::service::{PreparedPrompt, PromptReceipt, SessionService, probe_submission};
use crate::{
    Draft, DraftKey, PromptReconcilePort, QueuedMovePhase, ReconcileOutcome, SessionTimeline, Snapshot,
    SubmissionRecord, SubmissionState, slash_call,
};

/// What stands between a text that comes back and what was written since.
const BETWEEN: &str = "\n\n";

/// A message that was sent and is not handed to the engine yet, as it was then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitingMessage {
    pub(crate) key: DraftKey,
    pub(crate) session: Option<SessionId>,
    pub(crate) directory: CanonicalDirectory,
    pub(crate) draft: Draft,
    pub(crate) delivery: PromptDelivery,
    pub(crate) tier: Option<PermissionTier>,
    pub(crate) comments: usize,
}

impl WaitingMessage {
    pub(crate) fn of(PreparedPrompt { key, submission, confirmed, comments, .. }: &PreparedPrompt) -> Self {
        let (session, directory) = (submission.session_id.clone(), submission.directory.clone());
        Self {
            key: key.clone(),
            session,
            directory,
            draft: confirmed.clone(),
            delivery: submission.delivery,
            tier: submission.tier,
            comments: comments.len(),
        }
    }
}

/// A returned draft parked for a chat that had no open window when its send did not go out; restored
/// with everything it was sent with when any window opens that chat again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClosedChatDraft {
    pub(crate) draft: Draft,
    pub(crate) comments: Vec<ReviewComment>,
    pub(crate) back: Vec<Repeated>,
    pub(crate) tier: Option<PermissionTier>,
}

/// A message that came back, with its words as they are at the beginning of a text, behind those of the one before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repeated {
    message: MessageId,
    text: String,
}

/// A message whose words another one repeats and of which nobody knows whether it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unclear {
    submission: PromptSubmissionSnapshot,
    command: Option<SentCommand>,
    draft: Draft,
    comments: Claim,
    /// The messages it repeats itself.
    repeats: Vec<MessageId>,
}

impl Unclear {
    /// Once it arrived so did what `message` says.
    fn says(&self, message: &MessageId) -> bool {
        &self.submission.message_id == message || self.repeats.contains(message)
    }
}

/// `before` with what was written `since` behind it.
pub(crate) fn joined(before: &str, since: &str) -> String {
    match (before.trim().is_empty(), since.trim().is_empty()) {
        (_, true) => before.to_owned(),
        (true, false) => since.to_owned(),
        (false, false) => format!("{before}{BETWEEN}{since}"),
    }
}

/// What was written in `text` since `before`; `None` when that is not what it begins with.
pub(crate) fn since<'a>(text: &'a str, before: &str) -> Option<&'a str> {
    match text.strip_prefix(before) {
        Some("") => Some(""),
        _ if before.trim().is_empty() => Some(text),
        rest => rest?.strip_prefix(BETWEEN),
    }
}

/// `text`, which begins with what `repeats` says, without the words of the messages `gone` names.
fn without(text: &str, repeats: &[Repeated], gone: impl Fn(&MessageId) -> bool) -> String {
    let (mut rest, mut left) = (text, String::new());
    for repeated in repeats {
        let Some(behind) = since(rest, &repeated.text) else { break };
        rest = behind;
        if !gone(&repeated.message) {
            left = joined(&left, &repeated.text);
        }
    }
    joined(&left, rest)
}

impl PreparedPrompt {
    /// The message without what `arrived` before it. `None` when nothing is left of it.
    fn without(&self, arrived: &[&Unclear]) -> Option<Self> {
        let is_gone = |id: &MessageId| arrived.iter().any(|earlier| earlier.says(id));
        let mut left = self.clone();
        left.confirmed.text = without(&self.confirmed.text, &self.repeats, is_gone);
        left.repeats.retain(|repeated| !is_gone(&repeated.message));
        left.unclear.retain(|earlier| !is_gone(&earlier.submission.message_id));
        let went = |url: &str| {
            arrived.iter().any(|earlier| {
                earlier.draft.attachments.iter().any(|file| file.url == url)
                    && crate::prompt::same_revision(earlier.draft.revisions.get(url), self.confirmed.revisions.get(url))
            })
        };
        left.confirmed.attachments.retain(|file| !went(&file.url));
        left.confirmed.prune_revisions();
        for earlier in arrived {
            left.comments = left.comments.without(&earlier.comments);
        }
        // Each file is followed by its transcript. The text mentions where it says so by now.
        let files = &self.confirmed.attachments;
        let of_files = self.submission.parts.iter().take_while(|part| match part {
            PromptPartSnapshotV1::File { url, .. } => files.iter().any(|file| file.url == *url),
            part => matches!(part, PromptPartSnapshotV1::Text { .. }) && !is_comments(part),
        });
        let mut is_left = false;
        let mut parts: Vec<_> = of_files
            .filter(|part| {
                if let PromptPartSnapshotV1::File { url, .. } = part {
                    is_left = !went(url);
                }
                is_left
            })
            .cloned()
            .collect();
        parts.extend(mention_parts(&left.confirmed.text, &left.confirmed.mentions));
        parts.extend(left.comments.part());
        (left.submission.text, left.submission.parts) = (left.confirmed.text.clone(), parts);
        let is_empty = left.confirmed.text.trim().is_empty() && left.confirmed.attachments.is_empty();
        (!is_empty || !left.comments.is_empty()).then_some(left)
    }

    fn arrived(&self, messages: &[MessageId]) -> Vec<&Unclear> {
        self.unclear.iter().filter(|earlier| messages.contains(&earlier.submission.message_id)).collect()
    }
}

/// Has `send` send `prepared` once, and says what came back. `ports` are asked first for what nobody knows the outcome
/// of, that is itself when it was sent before and the messages it repeats: what arrived is not sent again.
pub fn send_what_did_not_arrive(
    ports: &dyn PromptReconcilePort,
    prepared: &PreparedPrompt,
    send: impl FnOnce(&PromptSubmissionSnapshot, Option<&SentCommand>) -> PromptReceipt,
) -> PromptReceipt {
    // A command is looked for as it goes out again ([`crate::service::send_prepared`]).
    if prepared.is_unclear
        && prepared.command().is_none()
        && probe_submission(ports, prepared.submission(), None) == ReconcileOutcome::Accepted
    {
        return PromptReceipt {
            probed: Some(ReconcileOutcome::Accepted),
            found_before_send: true,
            ..PromptReceipt::unanswered()
        };
    }
    let has_arrived = |earlier: &&Unclear| {
        probe_submission(ports, &earlier.submission, earlier.command.as_ref()) == ReconcileOutcome::Accepted
    };
    let found: Vec<&Unclear> = prepared.unclear.iter().filter(has_arrived).collect();
    let arrived: Vec<MessageId> = found.iter().map(|earlier| earlier.submission.message_id.clone()).collect();
    if found.is_empty() {
        return send(prepared.submission(), prepared.command());
    }
    match prepared.without(&found) {
        Some(left) => PromptReceipt { arrived, ..send(left.submission(), left.command()) },
        None => PromptReceipt { arrived, ..PromptReceipt::unanswered() },
    }
}

impl SubmissionRecord {
    /// Whether nobody knows anything of it yet. After that it arrived or is in its draft again.
    pub(crate) fn is_on_its_way(&self) -> bool {
        self.state == SubmissionState::Sending
    }
}

/// Where a message that left the composer stands before the engine reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnItsWayPlace {
    /// As a user message at the end of the chat.
    InChat,
    /// As a row of the queue while a turn or command runs.
    InQueue,
}

/// A message that left the composer and is not the engine's yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnItsWay<'a> {
    pub message: &'a MessageId,
    /// The draft as it was sent.
    pub said: &'a Draft,
    /// How it joins the queue when one waits.
    pub delivery: PromptDelivery,
    /// The tier it runs in once the engine has it, if known ([`SubmissionRecord::went_out_in`]).
    pub tier: Option<PermissionTier>,
    /// How many review comments went along with it.
    pub comments: usize,
    /// Where it stands now: in the chat, or in the queue while a turn or command runs.
    pub place: OnItsWayPlace,
    /// Something comes before it: an engine that starts, the turn that runs or a message sent before.
    pub waits: bool,
}

impl Snapshot {
    /// The messages that left the composer in the chat of `key`, in whatever window, and that the engine did not
    /// report yet, in the order they were sent. Each carries where it stands ([`OnItsWayPlace`]): in the queue while
    /// a turn or command runs in the chat, else in the chat.
    pub fn on_its_way(&self, key: &DraftKey) -> Vec<OnItsWay<'_>> {
        let is_here = |of: &DraftKey, session: Option<&SessionId>| {
            of == key || key.session.as_ref().is_some_and(|chat| session == Some(chat))
        };
        let session = self.session_of(key);
        let chat = session.as_ref().and_then(|session| self.timeline(session));
        let runs = chat.is_some_and(SessionTimeline::is_running);
        let at_work = chat.is_some_and(SessionTimeline::is_at_work);
        let active_call = session.as_ref().and_then(|id| self.call_in(id)).map(|call| &call.submission.message_id);
        // The engine answers a command when that is done, and gives its message another id.
        let is_the_turn = |sent: &SubmissionRecord| runs && slash_call(&sent.submission.text).is_some();
        let is_unknown = |sent: &&SubmissionRecord| matches!(sent.state, SubmissionState::Unconfirmed { .. });
        let before = |message| self.submissions.get(message).filter(is_unknown).and_then(SubmissionRecord::went_out_in);
        let is_relocating_out = |id: &MessageId| {
            InboxItemId::new(id.as_str()).ok().is_some_and(|item| {
                self.queued_moves
                    .iter()
                    .any(|((_, queued), moving)| queued == &item && moving.phase != QueuedMovePhase::Settled)
            })
        };
        let waiting = self
            .waiting
            .iter()
            .filter(|(id, sent)| {
                is_here(&sent.key, sent.session.as_ref()) && (!self.is_admitted(id) || is_relocating_out(id))
            })
            .map(|(message, sent)| OnItsWay {
                message,
                said: &sent.draft,
                delivery: sent.delivery,
                tier: before(message).or(sent.tier),
                comments: sent.comments,
                place: OnItsWayPlace::InChat,
                waits: true,
            });
        let going = self
            .submissions
            .iter()
            .filter(|(_, sent)| sent.is_on_its_way() && is_here(&sent.key, sent.submission.session_id.as_ref()))
            .filter(|(_, sent)| !is_the_turn(sent))
            .map(|(message, sent)| OnItsWay {
                message,
                said: &sent.confirmed,
                delivery: sent.submission.delivery,
                tier: sent.went_out_in(),
                comments: sent.comments.len(),
                place: OnItsWayPlace::InChat,
                waits: false,
            });
        let is_reported = |message: &MessageId| {
            let queue = chat.map(|chat| chat.dock().queue()).unwrap_or_default();
            chat.is_some_and(|chat| chat.message(message).is_some())
                || queue.iter().any(|queued| queued.id.as_str() == message.as_str())
        };
        let mut messages: Vec<_> = waiting.chain(going).filter(|sent| !is_reported(sent.message)).collect();
        // An id says when it was made.
        messages.sort_by_key(|sent| sent.message);
        for (index, sent) in messages.iter_mut().enumerate() {
            let in_queue = at_work || active_call.is_some_and(|call| call != sent.message);
            sent.place = if in_queue { OnItsWayPlace::InQueue } else { OnItsWayPlace::InChat };
            sent.waits |= in_queue || index > 0;
        }
        messages
    }

    /// The last submission of `key` for as long as it is what the composer is about. What is written while one is on
    /// its way is the next message, which can be sent as well.
    pub fn composed_submission(&self, key: &DraftKey) -> Option<&SubmissionRecord> {
        let is_next = |draft: &Draft| !draft.text.trim().is_empty() || !draft.attachments.is_empty();
        let is_begun = self.drafts.get(key).is_some_and(is_next);
        self.latest_submission(key).filter(|sent| !(sent.is_on_its_way() && is_begun))
    }

    /// The drafts sent from that of `key` that did not arrive yet.
    pub(crate) fn sent_from<'a>(&'a self, key: &'a DraftKey) -> impl Iterator<Item = &'a Draft> {
        let waiting = self.waiting.values().filter(move |sent| &sent.key == key).map(|sent| &sent.draft);
        let going = self.submissions.values().filter(move |sent| sent.is_on_its_way() && &sent.key == key);
        waiting.chain(going.map(|sent| &sent.confirmed))
    }

    /// Whether what `sent` said is in its draft again, and was not sent once more since.
    pub(crate) fn came_back(&self, sent: &SubmissionRecord) -> bool {
        !sent.is_on_its_way() && !self.waiting.contains_key(&sent.submission.message_id)
    }

    /// The session the new chat `key` in `directory` becomes with what was sent from it and did not arrive yet.
    pub(crate) fn begins(&self, key: &DraftKey, directory: &CanonicalDirectory) -> Option<SessionId> {
        let (session, of) = match self.waiting.values().rev().find(|sent| &sent.key == key) {
            Some(sent) => (&sent.session, &sent.directory),
            None => {
                let going = self.latest_submission(key).filter(|sent| sent.is_on_its_way())?;
                (&going.submission.session_id, &going.submission.directory)
            }
        };
        session.clone().filter(|_| of == directory)
    }
}

impl SessionService {
    /// The messages that came back into the draft of `key` which `submission`, made of it, repeats, and those of
    /// them nobody knows the outcome of.
    pub(crate) fn repeats(
        &self,
        key: &DraftKey,
        submission: &PromptSubmissionSnapshot,
    ) -> (Vec<Repeated>, Vec<Unclear>) {
        let mut repeats = self.back.get(key).cloned().unwrap_or_default();
        // Sent again as it is a message goes by its own id.
        repeats.retain(|repeated| repeated.message != submission.message_id);
        let unclear = |repeated: &Repeated| {
            let sent = self.snapshot.submissions.get(&repeated.message)?;
            matches!(sent.state, SubmissionState::Unconfirmed { .. }).then(|| Unclear {
                submission: sent.submission.clone(),
                command: sent.command.clone(),
                draft: sent.confirmed.clone(),
                comments: sent.comments.clone(),
                repeats: sent.repeats.iter().map(|repeated| repeated.message.clone()).collect(),
            })
        };
        let unclear = repeats.iter().filter_map(unclear).collect();
        (repeats, unclear)
    }

    /// `prepared` was sent: its draft is that of the next message. The agent chosen for it is chosen for the chat
    /// until the engine has it with the message.
    pub(crate) fn leaves(&mut self, prepared: &PreparedPrompt) {
        let PreparedPrompt { key, submission, confirmed, comments, .. } = prepared;
        self.snapshot.waiting.insert(submission.message_id.clone(), WaitingMessage::of(prepared));
        self.snapshot.drafts.remove(key);
        self.back.remove(key);
        if confirmed.agent.is_some() {
            let next = Draft { agent: confirmed.agent.clone(), ..Draft::default() };
            self.snapshot.drafts.insert(key.clone(), next);
        }
        if comments.is_sure {
            self.snapshot.without_comments_of(key, comments);
        }
        self.snapshot.keep_unsent(key, &mut self.typed);
    }

    /// `prepared` waits here from now on, and not any more in `before`, which was put aside.
    pub fn waits_here(&mut self, prepared: &PreparedPrompt, before: &mut SessionService) {
        let message = &prepared.submission.message_id;
        before.snapshot.waiting.remove(message);
        self.goes_on_waiting(message.clone(), WaitingMessage::of(prepared));
    }

    pub(crate) fn goes_on_waiting(&mut self, message: MessageId, sent: WaitingMessage) {
        let key = sent.key.clone();
        self.snapshot.waiting.insert(message, sent);
        self.typed.typed(&key);
        self.snapshot.keep_unsent(&key, &mut self.typed);
    }

    /// Keeps a message added to `self.snapshot.waiting` (e.g. a queued message leaving a retiring fence)
    /// inside `self.snapshot.unsent`, whether an open window has typed in that chat or no window shows it.
    pub(crate) fn keep_waiting_in_unsent(&mut self, key: &DraftKey, draft: &Draft) {
        if let Some(owner) = self.typed.last_typed(|k| k.session == key.session).cloned() {
            self.snapshot.keep_unsent(&owner, &mut self.typed);
        } else if !draft.text.is_empty() && !key.session.as_ref().is_some_and(|session| self.snapshot.is_gone(session))
        {
            self.snapshot.unsent.prepend(key.session.clone(), draft);
        }
    }

    /// Updates `self.snapshot.unsent` after `removed` left `self.snapshot.waiting`.
    pub(crate) fn drop_waiting_from_unsent(&mut self, removed: &WaitingMessage) {
        let key = &removed.key;
        if self.typed.of(key).is_some() {
            if self.typed.is_current(key) {
                self.snapshot.keep_unsent(key, &mut self.typed);
            } else if let Some(owner) = self.typed.last_typed(|k| k.session == key.session).cloned() {
                self.snapshot.keep_unsent(&owner, &mut self.typed);
            }
        } else if let Some(owner) = self.typed.last_typed(|k| k.session == key.session).cloned() {
            self.snapshot.keep_unsent(&owner, &mut self.typed);
        } else {
            self.snapshot.unsent.strip_front(key.session.as_ref(), &removed.draft.text);
        }
    }

    /// `prepared` is not sent.
    pub fn give_back(&mut self, prepared: PreparedPrompt) {
        if let Some(removed) = self.snapshot.waiting.remove(&prepared.submission.message_id) {
            self.drop_waiting_from_unsent(&removed);
        }
        self.put_back(prepared);
    }

    /// The submission `message` did not arrive, as far as anybody knows.
    pub(crate) fn comes_back(&mut self, message: &MessageId) {
        let Some(sent) = self.snapshot.submissions.get(message) else { return };
        let key = self.put_back(PreparedPrompt::again(sent));
        if let Some(sent) = self.snapshot.submissions.get_mut(message) {
            sent.key = key;
        }
    }

    /// Restores a parked draft of a chat that had no open window when its message returned into `key`.
    pub(crate) fn restore_closed_chat_draft(&mut self, key: &DraftKey) {
        let Some(session) = &key.session else { return };
        let Some(parked) = self.snapshot.closed_chat_drafts.remove(session) else { return };
        let ClosedChatDraft { draft: parked_draft, comments, back: parked_back, tier } = parked;
        let Draft { text, attachments, agent, model, variant, mentions, revisions } = parked_draft;
        let mut draft = self.snapshot.drafts.remove(key).unwrap_or_default();
        draft.put_before(&text, attachments, mentions, revisions);
        draft.agent = draft.agent.or(agent);
        if draft.model.is_none() {
            (draft.model, draft.variant) = (model, variant);
        }
        if draft != Draft::default() {
            self.snapshot.drafts.insert(key.clone(), draft);
        }
        if !parked_back.is_empty() {
            let mut back = parked_back;
            if let Some(existing) = self.back.remove(key) {
                back.extend(existing);
            }
            self.back.insert(key.clone(), back);
        }
        if !comments.is_empty() {
            self.snapshot.change_comments(key, |now| {
                let is_there = |old: &&ReviewComment| now.iter().any(|comment| comment.id == old.id);
                let back: Vec<_> = comments.iter().filter(|old| !is_there(old)).cloned().collect();
                now.splice(..0, back);
            });
        }
        if let Some(tier) = tier
            && !self.snapshot.chosen_tiers.contains_key(key)
            && self.snapshot.tier(key) != Some(tier)
        {
            self.snapshot.chosen_tiers.insert(key.clone(), tier);
        }
        if self.typed.of(key).is_none() {
            self.typed.given(key.clone());
        }
        self.snapshot.keep_unsent(key, &mut self.typed);
    }

    /// What `prepared` said is in its draft again, before what was written since and behind what came back of messages
    /// before it, but for what the engine said meanwhile that it has. That stays as new as it was: what another window
    /// typed later still counts. Of a closed window it is where its chat still is open, or parked for when the chat
    /// is opened again. Returns where it is now.
    fn put_back(&mut self, prepared: PreparedPrompt) -> DraftKey {
        let is_admitted = |earlier: &&Unclear| self.snapshot.is_admitted(&earlier.submission.message_id);
        let admitted: Vec<_> = prepared.unclear.iter().filter(is_admitted).collect();
        let left = if admitted.is_empty() { Some(prepared.clone()) } else { prepared.without(&admitted) };
        let (key, message) = (&prepared.key, &prepared.submission.message_id);
        let (sent, comments, repeats) =
            left.map(|left| (left.confirmed, left.comments, left.repeats)).unwrap_or_default();
        let to = self.open_draft(key).unwrap_or_else(|| key.clone());
        if &to == key
            && self.closed.contains(&to.window)
            && let Some(session) = to.session.clone()
        {
            let Draft { text, attachments, agent, model, variant, mentions, revisions } = sent.clone();
            let parked = self.snapshot.closed_chat_drafts.entry(session.clone()).or_default();
            let later = parked.back.split_off(parked.back.partition_point(|repeated| repeated.message < *message));
            let behind = parked.back.iter().try_fold(parked.draft.text.as_str(), |rest, rep| since(rest, &rep.text));
            let behind = behind.unwrap_or(&parked.draft.text).to_owned();
            let before = parked.back.iter().fold(String::new(), |acc, rep| joined(&acc, &rep.text));
            let own = repeats.iter().try_fold(text.as_str(), |rest, rep| since(rest, &rep.text));
            let own = Repeated { message: message.clone(), text: own.unwrap_or(&text).to_owned() };
            parked.draft.text = joined(&before, &joined(&text, &behind));
            parked.draft.put_before("", attachments, mentions, revisions);
            parked.draft.agent = parked.draft.agent.take().or(agent);
            if parked.draft.model.is_none() {
                (parked.draft.model, parked.draft.variant) = (model, variant);
            }
            parked.back.extend(repeats.into_iter().chain([own]));
            parked.back.extend(later);
            if comments.is_sure {
                let back: Vec<_> = comments
                    .taken()
                    .iter()
                    .filter(|taken| !parked.comments.iter().any(|c| c.id == taken.id))
                    .cloned()
                    .collect();
                parked.comments.splice(..0, back);
            }
            parked.tier = parked.tier.or(prepared.submission.tier);
            if !sent.text.is_empty() && !self.snapshot.is_gone(&session) {
                self.snapshot.unsent.prepend(Some(session), &sent);
            }
            self.let_go(key);
            return to;
        }
        if &to != key {
            self.snapshot.media.rebind(key, &to);
            if self.typed.of(&to).is_none() {
                self.typed.given(to.clone());
            }
        }
        let Draft { text, attachments, agent, model, variant, mentions, revisions } = sent;
        let mut draft = self.snapshot.drafts.remove(&to).unwrap_or_default();
        let mut back = self.back.remove(&to).unwrap_or_default();
        let later = back.split_off(back.partition_point(|repeated| repeated.message < *message));
        let behind = back.iter().try_fold(draft.text.as_str(), |rest, repeated| since(rest, &repeated.text));
        let behind = behind.unwrap_or(&draft.text).to_owned();
        let before = back.iter().fold(String::new(), |before, repeated| joined(&before, &repeated.text));
        let own = repeats.iter().try_fold(text.as_str(), |rest, repeated| since(rest, &repeated.text));
        let own = Repeated { message: message.clone(), text: own.unwrap_or(&text).to_owned() };
        draft.text = joined(&before, &joined(&text, &behind));
        draft.put_before("", attachments, mentions, revisions);
        draft.agent = draft.agent.or(agent);
        if draft.model.is_none() {
            (draft.model, draft.variant) = (model, variant);
        }
        if draft != Draft::default() {
            self.snapshot.drafts.insert(to.clone(), draft);
        }
        back.extend(repeats.into_iter().chain([own]));
        back.extend(later);
        self.back.insert(to.clone(), back);
        if comments.is_sure {
            self.snapshot.comments_back(&to, &comments);
        }
        if let Some(tier) = prepared.submission.tier
            && !self.snapshot.chosen_tiers.contains_key(&to)
            && self.snapshot.tier(&to) != Some(tier)
        {
            self.snapshot.chosen_tiers.insert(to.clone(), tier);
        }
        self.snapshot.keep_unsent(&to, &mut self.typed);
        self.let_go(key);
        to
    }

    /// The draft of `key` says `text` now. What came back is still there as long as it was not changed.
    pub(crate) fn text_changed(&mut self, key: &DraftKey, text: &str) {
        let Some(back) = self.back.get_mut(key) else { return };
        let mut rest = text;
        back.retain(|repeated| match since(rest, &repeated.text) {
            Some(behind) => {
                rest = behind;
                true
            }
            None => false,
        });
    }

    /// The engine has `sent`: nothing of it is a draft any more, except what the user made another text of.
    pub(crate) fn has_arrived(&mut self, sent: &SubmissionRecord) {
        let (key, message) = (&sent.key, &sent.submission.message_id);
        let mut draft = self.snapshot.drafts.remove(key).unwrap_or_default();
        let back = self.back.get(key).map(Vec::as_slice).unwrap_or_default();
        let is_gone = |id: &MessageId| id == message || sent.repeats.iter().any(|repeated| &repeated.message == id);
        let is_back = back.iter().any(|repeated| &repeated.message == message);
        if is_back {
            draft.text = without(&draft.text, back, is_gone);
            draft.attachments.retain(|file| {
                !sent.confirmed.attachments.contains(file)
                    || !crate::prompt::same_revision(
                        sent.confirmed.revisions.get(&file.url),
                        draft.revisions.get(&file.url),
                    )
            });
            draft.prune_revisions();
            if (&draft.model, &draft.variant) == (&sent.confirmed.model, &sent.confirmed.variant) {
                (draft.model, draft.variant) = (None, None);
            }
        }
        // The chat goes on with it.
        draft.agent = draft.agent.filter(|agent| Some(agent) != sent.confirmed.agent.as_ref());
        if !draft.is_blank() {
            self.snapshot.drafts.insert(key.clone(), draft);
        }
        if let Some(back) = self.back.get_mut(key) {
            back.retain(|repeated| !is_back || !is_gone(&repeated.message));
        }
        self.release_attachments(key);
    }

    /// The messages `arrived` before `message`, which repeats them and went out without them. Whether anything of it
    /// was left to go out.
    pub(crate) fn earlier_arrived(&mut self, message: &MessageId, arrived: &[MessageId]) -> bool {
        let Some(sent) = self.snapshot.submissions.get(message) else { return true };
        let prepared = PreparedPrompt::again(sent);
        let left = prepared.without(&prepared.arrived(arrived));
        let is_left = left.is_some();
        match (left, self.snapshot.submissions.get_mut(message)) {
            (Some(left), Some(sent)) => {
                (sent.submission, sent.confirmed) = (left.submission, left.confirmed);
                (sent.comments, sent.repeats, sent.unclear) = (left.comments, left.repeats, left.unclear);
            }
            _ => drop(self.snapshot.submissions.remove(message)),
        }
        is_left
    }

    /// For a draft of a closed window: that of the same chat in one that is open, the one typed in last if there are
    /// more.
    fn open_draft(&self, key: &DraftKey) -> Option<DraftKey> {
        if key.session.is_none() || !self.closed.contains(&key.window) {
            return None;
        }
        let is_open = |of: &DraftKey| of.session == key.session && !self.closed.contains(&of.window);
        self.typed.last_typed(is_open).or_else(|| self.shown.find(is_open)).cloned()
    }

    /// `window` is closed. What was typed in it is still the unsent text of its chat.
    pub(crate) fn window_closed(&mut self, window: WindowId) {
        self.closed.insert(window);
        let Snapshot { drafts, comments, aside, .. } = &self.snapshot;
        let keys = drafts.keys().chain(comments.keys()).chain(aside.keys());
        let keys: BTreeSet<DraftKey> = keys.filter(|key| key.window == window).cloned().collect();
        keys.iter().for_each(|key| self.let_go(key));
    }

    /// The draft of a closed window goes, unless something that was sent from it did not arrive yet.
    pub(crate) fn let_go(&mut self, key: &DraftKey) {
        if !self.closed.contains(&key.window) || self.snapshot.sent_from(key).next().is_some() {
            return;
        }
        self.snapshot.drafts.remove(key);
        self.snapshot.comments.remove(key);
        self.typed.discarded(key);
        self.back.remove(key);
        self.snapshot.aside.remove(key);
        self.release_attachments(key);
    }
}
