//! What left the composer and is not the engine's yet.
//!
//! From the press on a message is fixed and no part of the draft any more: what is typed then is the next one. It
//! waits until it is handed to the engine, is on its way, and belongs to the chat once the engine has it. One that
//! does not arrive, as far as anybody knows, is a draft again ([`SessionService::put_back`]), beside what was written
//! since. Until it is handed over it is kept on the disk like what was typed.
//!
//! A draft that came back is the message it was for as long as the user changes nothing the engine is told with it. Sent
//! again it keeps its id, by which the engine takes it once, however often it is pressed and whatever arrives late; it
//! goes in the tier and the way of now. The engine takes no id for a command, so that is another one each time.
//!
//! Which words of a draft came back is known for as long as nobody changed them. The same words typed again are not
//! those: no late answer takes them away. A draft that goes out with words of a message nobody knows the outcome of
//! is a new one, so the engine is asked for that message first and gets only what it does not have.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId, WindowId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot, SentComment};

use crate::comments::{Claim, is_comments};
use crate::composer::{Looked, MadeKind, SentCommand, mention_parts};
use crate::left_by_another::Whose;
use crate::outgoing::{ActiveStep, OutgoingPlace, OutgoingRecord, OutgoingWish, may_call};
use crate::service::{PreparedPrompt, PromptReceipt, SessionService, probe_submission};

use crate::{
    Draft, DraftKey, Press, PromptReconcilePort, ReconcileOutcome, SessionTimeline, Snapshot, SubmissionRecord,
    SubmissionState, tier_of_submission,
};

/// What stands between a text that comes back and what was written since.
const BETWEEN: &str = "\n\n";

/// A message that came back, with its words as they are at the beginning of a text, behind those of the one before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repeated {
    pub(crate) message: MessageId,
    pub(crate) text: String,
    /// The user emptied the text it was in: the same words typed again are none of it.
    pub(crate) is_cleared: bool,
}

impl Repeated {
    pub(crate) const fn new(message: MessageId, text: String) -> Self {
        Self { message, text, is_cleared: false }
    }

    /// What was written behind its words in `text`, if that begins with them as they were.
    pub(crate) fn since<'a>(&self, text: &'a str) -> Option<&'a str> {
        if self.is_cleared { None } else { since(text, &self.text) }
    }
}

/// A message whose words another one repeats and of which nobody knows whether it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unclear {
    /// The press it went out with last.
    pub(crate) pressed: Press,
    pub(crate) whose: Whose,
    pub(crate) submission: PromptSubmissionSnapshot,
    pub(crate) draft: Draft,
    pub(crate) comments: Claim,
    /// The messages it repeats itself.
    pub(crate) repeats: Vec<MessageId>,
}

impl Unclear {
    /// The message `prepared`, of which nobody knows whether it arrived.
    pub(crate) fn of(prepared: PreparedPrompt) -> Self {
        let PreparedPrompt { pressed, whose, submission, confirmed: draft, comments, repeats, .. } = prepared;
        let repeats = repeats.into_iter().map(|repeated| repeated.message).collect();
        Self { pressed, whose, submission, draft, comments, repeats }
    }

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

/// Those of `repeats` whose words `text` begins with as they were. Any other was changed since.
pub(crate) fn there_in(mut text: &str, repeats: &[Repeated]) -> BTreeSet<MessageId> {
    let is_there = |repeated: &&Repeated| repeated.since(text).map(|behind| text = behind).is_some();
    repeats.iter().filter(is_there).map(|repeated| repeated.message.clone()).collect()
}

/// `text`, which begins with what `repeats` says, without the words of the messages `gone` names. What was changed of
/// them is none of those.
pub(crate) fn without(text: &str, repeats: &[Repeated], gone: impl Fn(&MessageId) -> bool) -> String {
    let (mut rest, mut left) = (text, String::new());
    for repeated in repeats {
        let Some(behind) = repeated.since(rest) else { continue };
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
        // One that was changed since is another message, and that goes out whole.
        let there = there_in(&self.confirmed.text, &self.repeats);
        let arrived = || arrived.iter().filter(|earlier| there.contains(&earlier.submission.message_id));
        let went = |url: &str| {
            arrived().any(|earlier| {
                earlier.draft.attachments.iter().any(|file| file.url == url)
                    && crate::prompt::same_revision(earlier.draft.revisions.get(url), self.confirmed.revisions.get(url))
            })
        };
        left.confirmed.attachments.retain(|file| !went(&file.url));
        left.confirmed.prune_revisions();
        for earlier in arrived() {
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
        (left.confirmed.says_something() || !left.comments.is_empty()).then_some(left)
    }

    fn arrived(&self, messages: &[MessageId]) -> Vec<&Unclear> {
        self.unclear.iter().filter(|earlier| messages.contains(&earlier.submission.message_id)).collect()
    }

    /// Whether one of its files may be what one of `arrived` took along, which only what is in it says.
    fn has_files_to_read(&self, arrived: &[&Unclear]) -> bool {
        self.confirmed.revisions.iter().filter(|(_, now)| now.read.is_none()).any(|(url, now)| {
            let was = arrived.iter().filter_map(|earlier| earlier.draft.revisions.get(url));
            was.into_iter().any(|was| was.read.is_some() && !was.is_still(*now))
        })
    }
}

/// Has `send` send `prepared` once, and says what came back. `ports` are asked first for what nobody knows the outcome
/// of, that is itself when it was sent before and the messages it repeats: what arrived is not sent again.
pub fn send_what_did_not_arrive(
    ports: &dyn PromptReconcilePort,
    prepared: &PreparedPrompt,
    send: impl FnOnce(&PromptSubmissionSnapshot, Option<Looked<'_>>) -> PromptReceipt,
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
        let id = &earlier.submission.message_id;
        prepared.there.contains(id)
            || probe_submission(ports, &earlier.submission, prepared.commands.get(id)) == ReconcileOutcome::Accepted
    };
    let found: Vec<&Unclear> = prepared.unclear.iter().filter(has_arrived).collect();
    let arrived: Vec<MessageId> = found.iter().map(|earlier| earlier.submission.message_id.clone()).collect();
    if found.is_empty() {
        return send(prepared.submission(), prepared.looked());
    }
    match prepared.without(&found) {
        Some(left) => PromptReceipt { arrived, ..send(left.submission(), left.looked()) },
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Those of them that are known to go with it, as the chat has them once it has the message.
    pub commented: Vec<SentComment>,
    /// Where it stands now: in the chat, or in the queue while a turn or command runs.
    pub place: OnItsWayPlace,
    /// Something comes before it: an engine that starts, the turn that runs or a message sent before.
    pub waits: bool,
}

impl Snapshot {
    /// The messages that left the composer in the chat of `key`, in whatever window, and that nothing the engine
    /// reported shows, in the order they were sent. Each carries where it stands ([`OnItsWayPlace`]): in the queue while
    /// a turn or command runs in the chat, else in the chat.
    pub fn on_its_way(&self, key: &DraftKey) -> Vec<OnItsWay<'_>> {
        let session = self.session_of(key);
        let chat = session.as_ref().and_then(|session| self.timeline(session));
        let at_work = chat.is_some_and(SessionTimeline::is_at_work);
        let active_call = session.as_ref().and_then(|id| self.call_in(id)).map(|call| &call.submission.message_id);
        let queue = chat.map(|chat| chat.dock().queue()).unwrap_or_default();
        let is_reported = |message: &MessageId| {
            chat.is_some_and(|chat| chat.message(message).is_some())
                || queue.iter().any(|queued| queued.id.as_str() == message.as_str())
        };
        // The engine gives what a command says an id of its own.
        let is_made =
            |command: &SentCommand, id: &str| !self.is_from_here(id) && !command.had(id) && command.has_made(id, false);
        let has_begun = |id: &MessageId, rec: &OutgoingRecord| {
            let is_sent = matches!(rec.active_step, Some(ActiveStep::Send { .. }));
            let command = self.command_of(id).filter(|_| is_sent);
            let users = |chat: &SessionTimeline, command: &SentCommand| {
                let came = command.came_since(MadeKind::Said, chat.said_from_the_last());
                came.ids.iter().any(|(id, is_its)| *is_its && !self.is_from_here(id))
            };
            matches!(rec.place, OutgoingPlace::Going { .. })
                && (rec.has_begun
                    || command.is_some_and(|command| {
                        chat.is_some_and(|chat| users(chat, command))
                            || queue.iter().any(|queued| is_made(command, queued.id.as_str()))
                    }))
        };
        let mut sent: Vec<_> = self
            .outgoing
            .iter()
            .filter(|(id, rec)| {
                let is_shown = !rec.is_in_draft() && !rec.is_replaced && rec.belongs_to_chat(key);
                is_shown && !is_reported(id) && !has_begun(id, rec)
            })
            .collect();
        sent.sort_by_key(|(_, rec)| rec.pressed);
        let mut messages: Vec<_> = sent
            .into_iter()
            .map(|(message, rec)| {
                let tier = self
                    .submissions
                    .get(message)
                    .and_then(SubmissionRecord::went_out_in)
                    .or_else(|| tier_of_submission(&rec.submission));
                // What an earlier run left is asked for first.
                OnItsWay {
                    message,
                    said: &rec.confirmed,
                    delivery: rec.submission.delivery,
                    tier,
                    comments: rec.comments.len(),
                    commented: rec.comments.as_sent(),
                    place: OnItsWayPlace::InChat,
                    waits: rec.waits_to_go_out(),
                }
            })
            .collect();
        for (index, sent) in messages.iter_mut().enumerate() {
            let in_queue = at_work || active_call.is_some_and(|call| call != sent.message);
            sent.place = if in_queue { OnItsWayPlace::InQueue } else { OnItsWayPlace::InChat };
            sent.waits |= in_queue || index > 0;
        }
        messages
    }

    /// Whether `id` is that of a message of this application.
    pub(crate) fn is_from_here(&self, id: &str) -> bool {
        let is_known = |id: MessageId| self.outgoing.contains_key(&id) || self.is_admitted(&id);
        TimestampedIdMint::is_formed_here(id) || MessageId::new(id).is_ok_and(is_known)
    }

    /// The last submission of `key` for as long as it is what the composer is about. What is written while one is on
    /// its way is the next message, which can be sent as well.
    pub fn composed_submission(&self, key: &DraftKey) -> Option<&SubmissionRecord> {
        let is_begun = self.drafts.get(key).is_some_and(Draft::says_something);
        let is_another =
            |sent: &SubmissionRecord| sent.is_on_its_way() && is_begun || self.is_aside(&sent.submission.message_id);
        self.latest_submission(key).filter(|sent| !is_another(sent))
    }

    /// The drafts sent from that of `key` that did not arrive yet and may be there again.
    pub(crate) fn sent_from<'a>(&'a self, key: &'a DraftKey) -> impl Iterator<Item = &'a Draft> {
        self.outgoing
            .values()
            .filter(move |rec| {
                let is_out = !rec.is_in_draft() && !matches!(rec.place, OutgoingPlace::There { .. });
                is_out && rec.wish != OutgoingWish::Drop && &rec.key == key
            })
            .map(|rec| &rec.confirmed)
    }

    /// Whether what `sent` said is in the composer again, and was not sent once more since. One that waits beside it is
    /// another message than the same words there.
    pub(crate) fn came_back(&self, sent: &SubmissionRecord) -> bool {
        let id = &sent.submission.message_id;
        !sent.is_on_its_way() && !self.is_aside(id) && self.outgoing.get(id).is_none_or(OutgoingRecord::is_in_draft)
    }

    /// The session the new chat `key` in `directory` becomes with what was sent from it and did not arrive yet.
    pub(crate) fn begins(&self, key: &DraftKey, directory: &CanonicalDirectory) -> Option<SessionId> {
        self.outgoing
            .values()
            .filter(|rec| !rec.is_in_draft() && &rec.key == key && &rec.submission.directory == directory)
            .max_by_key(|rec| rec.pressed)
            .and_then(|rec| rec.submission.session_id.clone())
    }
}

impl SessionService {
    /// The message the draft of `key` is, as it came back, when that goes to the chat and the folder it went to, with
    /// `comments` as they were. Only what is known to be no command is one: the engine takes no id for those.
    pub(crate) fn sent_before(
        &self,
        key: &DraftKey,
        directory: &CanonicalDirectory,
        comments: &Claim,
    ) -> Option<&SubmissionRecord> {
        let message = self.snapshot.drafts.get(key)?.made_of.as_ref()?;
        let sent = self.snapshot.submissions.get(message).filter(|sent| self.snapshot.came_back(sent))?;
        let is_there = key.session.is_none() || key.session == sent.submission.session_id;
        let runs_on = |of: &Draft| (of.model.clone(), of.variant.clone());
        // Where none was chosen, the one that is known by now is no choice either.
        let is_unchosen = sent.confirmed.model.is_none() && !self.snapshot.picked_models.contains_key(key);
        let is_it = is_there
            && sent.submission.directory == *directory
            && sent.comments.part() == comments.part()
            && (is_unchosen || runs_on(&sent.confirmed) == runs_on(&self.snapshot.drafts[key]));
        (is_it && sent.comments.is_sure).then_some(sent)
    }

    /// The messages that came back into the draft of `key` which `message`, made of it, repeats, and those of them
    /// nobody knows the outcome of.
    pub(crate) fn repeats(&self, key: &DraftKey, message: &MessageId) -> (Vec<Repeated>, Vec<Unclear>) {
        let mut repeats = self.back_in(key);
        // Sent again as it is a message goes by its own id.
        repeats.retain(|repeated| &repeated.message != message);
        let unclear = |repeated: &Repeated| {
            let sent = self.snapshot.submissions.get(&repeated.message).filter(|sent| sent.is_unknown());
            let sent = sent.map(PreparedPrompt::again);
            // An engine has it that lets go of it or was lost, unless it was at it already.
            let there = || self.snapshot.outgoing.get(&repeated.message).filter(|rec| self.snapshot.may_be_out(rec));
            sent.or_else(|| there().map(OutgoingRecord::to_prepared)).map(Unclear::of)
        };
        let unclear = repeats.iter().filter_map(unclear).collect();
        (repeats, unclear)
    }

    /// The user sent `prepared`: all of it is on its way now and nothing of it in the draft, which is that of the next
    /// message. The agent chosen for it is chosen for the chat until the engine has it with the message.
    pub(crate) fn take_for_sending(&mut self, prepared: &PreparedPrompt) {
        let PreparedPrompt { key, submission, confirmed, comments, .. } = prepared;
        // The attempt before of this very message.
        let previous = self.snapshot.outgoing.get(&submission.message_id);
        let prior_engine = previous.and_then(|previous| previous.place.engine());
        let mut record = OutgoingRecord::from_prepared(prepared);
        // What is under way for it ends first. A write does not have what goes out now.
        record.active_step = previous.and_then(|previous| previous.active_step).map(|step| match step {
            ActiveStep::Save { .. } => ActiveStep::Save { for_engine: None },
            step => step,
        });
        record.place = OutgoingPlace::Here { prior_engine };
        record.chat_was = self.snapshot.chat_is(&record);
        if let Some(chat) = &submission.session_id {
            self.snapshot.engines.is_asked_whose(chat);
        }
        self.snapshot.is_sent_instead_of(&prepared.unclear);
        self.snapshot.outgoing.insert(submission.message_id.clone(), record);
        self.goes_on(key);
        self.snapshot.drafts.remove(key);
        self.back.remove(key);
        if confirmed.agent.is_some() {
            let agent_of = Some(submission.message_id.clone());
            let next = Draft { agent: confirmed.agent.clone(), agent_of, ..Draft::default() };
            self.snapshot.drafts.insert(key.clone(), next);
        }
        if comments.is_sure {
            self.snapshot.without_comments_of(key, comments);
        }
        if self.typed.of(key).is_none() {
            self.typed.given(key.clone());
        }
        // Whatever other window had that draft has nothing of it either.
        for same in self.snapshot.keep_unsent(key, &mut self.typed) {
            self.back.remove(&same);
            // What was there before an edit is there again in the window that sent it.
            self.snapshot.aside.remove(&same);
            self.release_attachments(&same);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The user goes on in the chat of `key`, and so does what rested there since an engine was lost.
    pub(crate) fn goes_on(&mut self, key: &DraftKey) {
        for (id, record) in self.snapshot.outgoing.iter_mut().filter(|(_, record)| record.belongs_to_chat(key)) {
            self.outlived.remove(id);
            record.goes_on();
        }
    }

    /// The data root was emptied, and every chat that `before` has went with it. When that is not the first time, what
    /// was written for new chats is `written_since` then and of none of them: this one goes on with it as it is, on its
    /// way or not. Every other message that waits in `before` is a draft there again.
    pub fn goes_on_since_clear(&mut self, before: &mut SessionService, written_since: bool) {
        if written_since {
            self.takes_over_new_chats(before);
        }
        self.snapshot.changes = std::mem::take(&mut before.snapshot.changes);
        let is_kept = |rec: &OutgoingRecord| written_since && rec.key.session.is_none();
        let waits = before.snapshot.outgoing.iter().filter(|(_, rec)| rec.place.is_here());
        let waits: Vec<_> = waits.map(|(id, rec)| (id.clone(), is_kept(rec))).collect();
        for (id, is_kept) in waits {
            if !is_kept {
                before.finish_outgoing_return_to_draft(&id);
            } else if let Some(rec) = before.snapshot.outgoing.remove(&id) {
                self.goes_on_outgoing(id, rec);
            }
        }
        before.snapshot.sync_outgoing_to_unsent();
        self.snapshot.sync_outgoing_to_unsent();
    }

    pub(crate) fn goes_on_outgoing(&mut self, message: MessageId, rec: OutgoingRecord) {
        let key = rec.key.clone();
        self.snapshot.outgoing.insert(message, rec);
        self.typed.typed(&key);
        self.snapshot.keep_unsent(&key, &mut self.typed);
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// `prepared` is not sent.
    pub fn give_back(&mut self, prepared: PreparedPrompt) {
        let id = prepared.submission.message_id.clone();
        if self.snapshot.outgoing.contains_key(&id) {
            self.finish_outgoing_return_to_draft(&id);
        } else {
            self.put_back(prepared);
        }
    }

    /// The submission `message` did not arrive, as far as anybody knows.
    pub(crate) fn comes_back(&mut self, message: &MessageId) {
        let Some(sent) = self.snapshot.submissions.get(message) else { return };
        self.put_back(PreparedPrompt::again(sent));
    }

    /// `prepared` was not sent, as far as anybody knows: it is a draft again, whole, but for what the engine said
    /// meanwhile that it has. That is in the composer it came from when nothing is written there or, when that
    /// window is closed, in one where its chat is open. What was written since stays as it is; the message is
    /// [set aside](crate::unsent::beside) then. One the user does not want any more is nowhere, and neither is one nobody
    /// wrote: that a turn goes on is pressed again. Returns the composer it is in or beside.
    pub(crate) fn put_back(&mut self, prepared: PreparedPrompt) -> DraftKey {
        let is_admitted = |earlier: &&Unclear| self.snapshot.stays_there(&earlier.submission.message_id);
        let admitted: Vec<_> = prepared.unclear.iter().filter(is_admitted).collect();
        let left = if admitted.is_empty() { Some(prepared.clone()) } else { prepared.without(&admitted) };
        if left.is_none() {
            // All it says is there: should it have arrived as well, it is taken out.
            self.gives_way(&prepared.submission.message_id);
        }
        let is_wanted = |rec: &OutgoingRecord| rec.wish != OutgoingWish::Drop;
        let left = left.filter(|_| self.snapshot.outgoing.get(&prepared.submission.message_id).is_none_or(is_wanted));
        if left.is_some() {
            self.snapshot.is_with_no_engine(&prepared.submission.message_id);
        }
        let left = left.filter(|left| !left.confirmed.only_goes_on());
        let (key, message) = (&prepared.key, &prepared.submission.message_id);
        let to = self.open_draft(key).or_else(|| self.free_composer(key)).unwrap_or_else(|| key.clone());
        if let Some(PreparedPrompt { confirmed, comments, repeats, .. }) = left {
            let sent = (&prepared.submission, prepared.pressed, key);
            let draft = self.is_a_draft_again(sent, (confirmed, comments, repeats), &to);
            // An edit that was sent comes back while it is one still.
            let is_free = self.is_empty(&to) && (prepared.ends_edit || self.free_composer(&to).is_some());
            if is_free && !self.closed.contains(&to.window) {
                self.take(draft, &to);
            }
        }
        let Snapshot { submissions, outgoing, .. } = &mut self.snapshot;
        let of = submissions.get_mut(message).map(|sent| &mut sent.key);
        of.into_iter().chain(outgoing.get_mut(message).map(|rec| &mut rec.key)).for_each(|key| key.clone_from(&to));
        self.snapshot.media.comes_back(message, &to, &prepared.confirmed.revisions);
        self.files_go_along(key, &to);
        self.let_go(key);
        to
    }

    /// The user emptied the text of the draft of `key`. Of what came back into it only the files are left.
    pub(crate) fn text_is_cleared(&mut self, key: &DraftKey) {
        let back = self.back.get_mut(key).into_iter().flatten();
        back.filter(|repeated| !repeated.text.trim().is_empty()).for_each(|repeated| repeated.is_cleared = true);
    }

    /// The messages that came back into the draft of `key`, which is made of them whatever was changed in it since.
    pub(crate) fn back_in(&self, key: &DraftKey) -> Vec<Repeated> {
        self.back.get(key).cloned().unwrap_or_default()
    }

    /// The engine has `sent`: no draft says it or has its comments any more. One the user removed stays only
    /// once the engine is at it ([`Self::settle_outgoing_delivered`]).
    pub(crate) fn has_arrived(&mut self, sent: &SubmissionRecord) {
        let rec = self.snapshot.outgoing.get(&sent.submission.message_id);
        if rec.is_some_and(|rec| rec.wish == OutgoingWish::Drop) {
            return;
        }
        self.comments_sent(&sent.submission.message_id, &sent.key, sent.comments.clone());
        let temp_rec = OutgoingRecord::from_prepared(&PreparedPrompt::again(sent));
        self.purge_draft_copies_of(&sent.submission.message_id, &temp_rec);
        // The drafts it was made of are none any more.
        for repeated in &sent.repeats {
            self.gives_way(&repeated.message);
        }
        self.goes_on_without(&sent.submission.message_id);
    }

    /// An engine has another message that says what `message` does: what an engine has of this one is taken out of it, and
    /// it comes back into no draft. A command is in no queue it could be taken out of.
    fn gives_way(&mut self, message: &MessageId) {
        let Some(rec) = self.snapshot.outgoing.get_mut(message) else { return };
        if may_call(&rec.submission) {
            self.snapshot.outgoing.remove(message);
            return;
        }
        (rec.is_replaced, rec.disk_dirty) = (true, true);
        if rec.wish != OutgoingWish::Drop {
            rec.wish = OutgoingWish::BackToDraft;
        }
    }

    /// The engine has `message`: what repeats it goes out without it, and what says nothing else not at all.
    pub(crate) fn goes_on_without(&mut self, message: &MessageId) {
        let arrived = [message.clone()];
        let repeats_it = |rec: &OutgoingRecord| rec.unclear.iter().any(|sent| &sent.submission.message_id == message);
        let later = self.snapshot.outgoing.iter().filter(|(_, rec)| repeats_it(rec));
        for (later, rec) in later.map(|(id, rec)| (id.clone(), rec.clone())).collect::<Vec<_>>() {
            let prepared = rec.to_prepared();
            if rec.is_with_none() && prepared.has_files_to_read(&prepared.arrived(&arrived)) {
                // Its files are read as it goes out, and what is the same is none of it then.
            } else if rec.is_with_none() {
                self.earlier_arrived(&later, &arrived);
            } else if rec.is_in_draft() && prepared.without(&prepared.arrived(&arrived)).is_none() {
                self.gives_way(&later);
            }
        }
    }

    /// The engine `later` was to go to has `message`, which came back as nobody knew of it: it is on its way there again
    /// until it is said.
    pub(crate) fn is_there_after_all(&mut self, message: &MessageId, later: &MessageId) {
        let Some(rec) = self.snapshot.outgoing.get(later) else { return };
        let (key, engine) = (rec.key.clone(), rec.place.engine());
        // Taken back with the later one while no engine ran it is known by that one alone.
        if let Some(sent) = rec.unclear.iter().find(|sent| &sent.submission.message_id == message).cloned() {
            self.is_unknown_still(key, sent);
        }
        let Snapshot { submissions, outgoing, .. } = &mut self.snapshot;
        let Some(engine) = engine else { return };
        if let Some(sent) = submissions.get(message) {
            let again = || OutgoingRecord::from_prepared(&PreparedPrompt::again(sent));
            outgoing.entry(message.clone()).or_insert_with(again);
        }
        if let Some(rec) = outgoing.get_mut(message) {
            (rec.place, rec.disk_dirty) = (OutgoingPlace::There { engine }, true);
        }
    }

    /// Whether a later message says what `rec` does, or a draft it came back into: it comes back into none then.
    pub(crate) fn is_said_again(&self, rec: &OutgoingRecord) -> bool {
        let (message, pressed) = (&rec.submission.message_id, rec.pressed);
        let says_it = |later: &OutgoingRecord| later.repeats.iter().any(|repeated| &repeated.message == message);
        let mut later = self.snapshot.outgoing.values().filter(|later| later.pressed > pressed && !later.is_in_draft());
        later.any(says_it) || self.snapshot.is_in_a_draft(message)
    }

    /// The messages `arrived` before `message`, which repeats them and goes out without them. Whether anything of it
    /// is left to go out: else it is none any more, and what the user wanted of it they want of those.
    pub(crate) fn earlier_arrived(&mut self, message: &MessageId, arrived: &[MessageId]) -> bool {
        let Snapshot { submissions, outgoing, .. } = &mut self.snapshot;
        let (mut sent, mut rec) = (submissions.get_mut(message), outgoing.get_mut(message));
        // While it waits to go out again the submission is that of the attempt before.
        let going = sent.as_deref().filter(|sent| sent.is_on_its_way() || rec.is_none());
        let of = going.map(PreparedPrompt::again).or(rec.as_deref().map(OutgoingRecord::to_prepared));
        let Some(prepared) = of else { return true };
        let Some(left) = prepared.without(&prepared.arrived(arrived)) else {
            submissions.remove(message);
            // The user removed one of those meanwhile: this goes out once that is out of the engine, and was not sent now.
            let is_removed = |id: &MessageId| outgoing.get(id).is_some_and(|rec| rec.wish == OutgoingWish::Drop);
            if arrived.iter().any(is_removed)
                && let Some(rec) = outgoing.get_mut(message).filter(|rec| rec.wish != OutgoingWish::Drop)
            {
                (rec.place, rec.active_step) = (OutgoingPlace::Here { prior_engine: None }, None);
                (rec.saved_for, rec.disk_dirty) = (None, true);
                return false;
            }
            if let Some(rec) = outgoing.remove(message) {
                // One that is on its way out of the engine goes on with that.
                let stays = |rec: &&OutgoingRecord| !rec.is_taken_out();
                let there = arrived.iter().filter_map(|id| Some((id.clone(), outgoing.get(id).filter(stays)?.wish)));
                let there: Vec<_> = there.filter(|(_, wish)| *wish != rec.wish).collect();
                there.iter().for_each(|(id, _)| _ = self.has_wish(id, rec.wish));
            }
            self.release_attachments(&prepared.key);
            self.let_go(&prepared.key);
            return false;
        };
        if let Some(sent) = &mut sent {
            (sent.submission, sent.confirmed) = (left.submission.clone(), left.confirmed.clone());
            (sent.comments, sent.repeats) = (left.comments.clone(), left.repeats.clone());
            sent.unclear.clone_from(&left.unclear);
        }
        if let Some(rec) = &mut rec {
            (rec.submission, rec.confirmed, rec.disk_dirty) = (left.submission, left.confirmed, true);
            (rec.comments, rec.repeats, rec.unclear) = (left.comments, left.repeats, left.unclear);
        }
        true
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

    /// `window` is closed. What was written in it is a draft of its chat all the same.
    pub(crate) fn window_closed(&mut self, window: WindowId) {
        if !self.closed.contains(&window) {
            self.put_comment_down(window);
        }
        self.closed.insert(window);
        self.composing.retain(|key| key.window != window);
        self.snapshot.unsent.leaves_beside(window);
        self.composers(|key| key.window == window).iter().for_each(|key| self.let_go(key));
    }

    /// The composer of a closed window goes, unless something that was sent from it did not arrive yet. Its draft
    /// waits for a window that shows its chat.
    pub(crate) fn let_go(&mut self, key: &DraftKey) {
        if !self.closed.contains(&key.window) {
            return;
        }
        self.keep_draft(key);
        if self.snapshot.sent_from(key).next().is_none() {
            self.leaves_draft(key);
            self.empties(key);
            self.release_attachments(key);
        }
    }
}
