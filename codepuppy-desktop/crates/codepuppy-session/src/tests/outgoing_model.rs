//! Every order of events a message can meet, walked to the end over the state machine the application runs
//! ([`crate::outgoing`]), with a stand-in for the engines, the disk and the windows.
//!
//! What happens by itself, or is the next thing the user does, costs nothing and can happen at any time: a press, a
//! step and its answer, what an engine reports, the disk and the queue that are back. What goes wrong or is changed
//! costs one of [`TROUBLES`]: an answer that is lost, a write that fails, an engine that ends, a folder that is taken
//! back, a window that is closed, another account, the end of the application, a wish. How often the user sends it again
//! as it came back costs nothing either, nor that a look-up says nothing or that a request arrives after its answer was
//! given up: it is one message, and the engine takes it once. A second walk has two messages
//! of one chat and a third one two [`commands`]. None stops before it saw every state there is, and it fails where it
//! would have to.

mod commands;
mod owner;

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Debug;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::thread;

use codepuppy_contracts::entities::{
    AccountId, CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{ChangeSide, CommentedLine, DefiniteSendError, PromptAdmission, PromptDelivery};

use super::{account, ambiguous, definite, dir, here, signs_in};
use crate::dock::{DockEffect, InboxEvent, QueuedPrompt};
use crate::left_by_another::{Left, LookedUp, Whose};
use crate::on_its_way::{Repeated, Unclear};
use crate::outgoing::{
    ActiveStep, ChatWas, LiveEngine, OutgoingPlace, OutgoingRecord, OutgoingStep, OutgoingWish, OutgoingWorld,
    QueuedProbe, plan_outgoing_steps,
};
use crate::prompt::PromptOrigin;
use crate::service::{HeldBack, PromptReceipt, SessionService};
use crate::timeline::{EventSeq, LiveEvent, MessageRole, TimelineEvent};
use crate::{
    AttachmentRef, Command, ControlFailure, DraftKey, ReconcileOutcome, SendWaits, SessionEffect, SubmissionRecord,
    SubmissionState, TakenOut, UnsentTexts,
};

/// How much can go wrong or be changed on one way.
const TROUBLES: u8 = 3;
/// Every id but the first takes a message that nobody has any more, which takes one as well, or one that was changed.
const MAX_IDS: u8 = TROUBLES + 2;
const PDF_URL: &str = "file:///Users/a/project/report.pdf";
const MSG_TEXT: &str = "check report";

/// What every state is built and compared with, made once.
struct Fixture {
    /// The ids a message can get, in the order they are made, and what the queue has of each.
    messages: Vec<(MessageId, QueuedPrompt)>,
    session_id: SessionId,
    some_session: Option<SessionId>,
    workspace_id: WorkspaceId,
    directory: CanonicalDirectory,
    model: EngineModelRef,
    variant: ReasoningVariantId,
    pdf: AttachmentRef,
    pdf_digest: Sha256Digest,
    accounts: [Option<AccountId>; 2],
    probe_key_98: DraftKey,
    probe_key_99: DraftKey,
}

impl Fixture {
    fn new() -> Self {
        let ids = SequentialIdMint::default();
        let messages = (0..MAX_IDS).map(|_| {
            let message = ids.mint_message_id().unwrap();
            let id = InboxItemId::new(message.as_str()).unwrap();
            (
                message,
                QueuedPrompt { id, text: String::from(MSG_TEXT), files: Vec::new(), delivery: PromptDelivery::Queue },
            )
        });
        let session_id = SessionId::new("ses_1").unwrap();
        let workspace_id = WorkspaceId::new("ws_1").unwrap();
        let mk_key = |w| DraftKey {
            window: WindowId::new(w),
            workspace: workspace_id.clone(),
            session: Some(session_id.clone()),
        };
        Self {
            messages: messages.collect(),
            probe_key_98: mk_key(98),
            probe_key_99: mk_key(99),
            some_session: Some(session_id.clone()),
            session_id,
            workspace_id,
            directory: dir(),
            model: EngineModelRef {
                provider_id: ProviderId::new("byok").unwrap(),
                model_id: ModelId::new("deepseek-chat").unwrap(),
            },
            variant: ReasoningVariantId::new("high").unwrap(),
            pdf: AttachmentRef {
                mime: String::from("application/pdf"),
                url: String::from(PDF_URL),
                filename: Some(String::from("report.pdf")),
            },
            pdf_digest: Sha256Digest::hash_bytes(b"%PDF-1.7-v1"),
            accounts: ["a", "b"].map(account),
        }
    }

    /// The message with the `number`th id.
    fn id(&self, number: u8) -> &MessageId {
        &self.messages[usize::from(number) - 1].0
    }

    fn number(&self, id: &str) -> u8 {
        let at = self.messages.iter().position(|(message, _)| message.as_str() == id).unwrap();
        u8::try_from(at).unwrap() + 1
    }

    fn key_for(&self, window: u64) -> DraftKey {
        DraftKey {
            window: WindowId::new(window),
            workspace: self.workspace_id.clone(),
            session: self.some_session.clone(),
        }
    }

    fn draft_matches_intact(&self, svc: &SessionService, key: &DraftKey) -> bool {
        let Some(draft) = svc.snapshot().drafts.get(key) else { return false };
        draft.text == MSG_TEXT
            && draft.attachments.len() == 1
            && draft.attachments[0] == self.pdf
            && draft.revisions.get(PDF_URL) == Some(&self.pdf_digest.into())
            && draft.model.as_ref() == Some(&self.model)
            && draft.variant.as_ref() == Some(&self.variant)
            && svc.snapshot().comments_of(key).len() == 1
            && svc.snapshot().tier(key) == Some(PermissionTier::Ask)
    }
}

/// What each document says once it was written and read again, so that each is encoded once only. Documents that
/// [`tell_apart`] does not tell apart are compared.
type DiskCache = HashMap<u64, Vec<(UnsentTexts, Arc<UnsentTexts>, DiskDigest)>>;

/// What usually differs between two documents.
fn tell_apart(unsent: &UnsentTexts, fx: &Fixture) -> u64 {
    let mut hasher = DefaultHasher::new();
    unsent.of(Some(&fx.session_id)).map(str::len).hash(&mut hasher);
    for kept in unsent.outgoing.values() {
        (kept.place, kept.wish, kept.key.window, kept.is_unclear).hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DiskDigest {
    has_intact_draft: bool,
    has_any_text: bool,
    /// Each message by its number, and whether it is as it was sent.
    outgoing: [Option<(OutgoingPlace, OutgoingWish, bool)>; MAX_IDS as usize],
    /// Those a later one says, which are none of the user's any more.
    is_replaced: [bool; MAX_IDS as usize],
    /// Whether something in it is of the first account, and whether something is of the second.
    is_of: [bool; 2],
    /// Those that are to be taken out of the queue, and whether anything is.
    left: [bool; MAX_IDS as usize],
    is_left: bool,
}

impl DiskDigest {
    fn last(&self) -> Option<(OutgoingPlace, OutgoingWish, bool)> {
        self.outgoing
            .iter()
            .zip(self.is_replaced)
            .rev()
            .find_map(|(message, is_replaced)| message.filter(|_| !is_replaced))
    }
}

/// What of the message is in the draft that is open, or in the one a closed window left. As it was after the last
/// command that touches a draft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DraftFlags {
    open_intact: bool,
    open_any: bool,
    parked_intact: bool,
    parked_any: bool,
}

fn sample_comment_line() -> CommentedLine {
    CommentedLine {
        path: String::from("src/lib.rs"),
        side: ChangeSide::New,
        line: 42,
        is_changed: true,
        text: String::from("let ok = true;"),
        excerpt: None,
        turn: MessageId::new("msg_000000000000").unwrap(),
        patch: Sha256Digest::hash_bytes(b"@@ -42 +42 @@"),
    }
}

fn encode_and_digest(unsent: &UnsentTexts, fx: &Fixture, cache: &mut DiskCache) -> (Arc<UnsentTexts>, DiskDigest) {
    let alike = cache.entry(tell_apart(unsent, fx)).or_default();
    if let Some((_, doc, digest)) = alike.iter().find(|(known, ..)| known == unsent) {
        return (Arc::clone(doc), *digest);
    }
    let decoded = UnsentTexts::decode(&unsent.encode()).unwrap();
    let (mut outgoing, mut is_replaced) = ([None; MAX_IDS as usize], [false; MAX_IDS as usize]);
    for (id, p) in &decoded.outgoing {
        let intact = p.confirmed.text == MSG_TEXT
            && p.confirmed.attachments.len() == 1
            && p.confirmed.model.as_ref() == Some(&fx.model)
            && p.submission.tier == Some(PermissionTier::Ask);
        let number = usize::from(fx.number(id.as_str())) - 1;
        (outgoing[number], is_replaced[number]) = (Some((p.place, p.wish, intact)), p.is_replaced);
    }
    let mut probe_svc = SessionService::new();
    probe_svc.apply(Command::UnsentRead { texts: decoded.clone() }).unwrap();
    probe_svc.apply(Command::ChatShown { key: fx.probe_key_99.clone() }).unwrap();
    let has_intact_draft = fx.draft_matches_intact(&probe_svc, &fx.probe_key_99);
    let has_any_text = decoded.of(Some(&fx.session_id)).is_some();
    let mut left = [false; MAX_IDS as usize];
    for id in probe_svc.snapshot().left_in(&fx.session_id).messages {
        left[usize::from(fx.number(id.as_str())) - 1] = true;
    }
    let is_left = probe_svc.snapshot().engines.left.contains_key(&fx.session_id);
    let is_of = fx.accounts.each_ref().map(|account| {
        let mut whose =
            decoded.outgoing.values().map(|kept| &kept.whose).chain(decoded.unknown_in_drafts().map(|of| of.0));
        whose.any(|whose| *whose == Whose::Of(account.clone()))
    });
    let digest = DiskDigest { has_intact_draft, has_any_text, outgoing, is_replaced, is_of, left, is_left };
    let arc = Arc::new(decoded);
    alike.push((unsent.clone(), Arc::clone(&arc), digest));
    (arc, digest)
}

/// A step that began and did not end yet: its answer comes whenever it likes, whatever became of the message.
#[derive(Clone)]
struct Job {
    step: ActiveStep,
    message: u8,
    /// It went out as one that was sent before.
    is_unclear: bool,
    /// The messages it repeats of which nobody knew what became of them.
    unclear: Vec<u8>,
    /// The engine took it in and did not answer yet.
    arrived: bool,
    /// Another account is there since.
    is_stale: bool,
    /// It takes what another account left out of the queue.
    takes_out: bool,
    /// What a save writes.
    writes: Option<(Arc<UnsentTexts>, DiskDigest)>,
}

type JobDigest = (ActiveStep, u8, (bool, Vec<u8>), bool, [bool; 2], Option<DiskDigest>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RecordDigest {
    place: OutgoingPlace,
    wish: OutgoingWish,
    from_restart: bool,
    saved_for: Option<EngineGeneration>,
    disk_dirty: bool,
    is_unclear: bool,
    is_model_decided: bool,
    retried: bool,
    is_replaced: bool,
    active_step: Option<ActiveStep>,
    waits: u8,
    chat_was: ChatWas,
}

impl RecordDigest {
    fn of(rec: &OutgoingRecord, now_ms: u64) -> Self {
        let is_due = rec.retry_at_ms.is_none_or(|wait| now_ms >= wait.due_ms());
        Self {
            place: rec.place,
            wish: rec.wish,
            from_restart: rec.from_restart,
            saved_for: rec.saved_for,
            disk_dirty: rec.disk_dirty,
            is_unclear: rec.is_unclear,
            is_model_decided: rec.is_model_decided(),
            retried: rec.failures > 0,
            is_replaced: rec.is_replaced,
            active_step: rec.active_step,
            waits: if rec.waits_for_user() { 2 } else { u8::from(!is_due) },
            chat_was: rec.chat_was,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SentDigest {
    is_unconfirmed: bool,
    was_sent_before: bool,
}

impl SentDigest {
    fn of(sent: &SubmissionRecord) -> Self {
        let is_unconfirmed = matches!(sent.state, SubmissionState::Unconfirmed { .. });
        Self { is_unconfirmed, was_sent_before: sent.sent_before.is_some() }
    }
}

/// Whatever the next events depend on. An id is told apart by how many were made after it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StateKey {
    facts: [bool; 15],
    troubles: u8,
    changes: u8,
    engine: u8,
    queue: u8,
    delivered: u8,
    late: u8,
    jobs: Vec<JobDigest>,
    records: Vec<(u8, RecordDigest, Vec<u8>)>,
    sent: Vec<(u8, SentDigest)>,
    /// The messages that are to be taken out of the queue, whether an engine is asked for them now, and whether that is due again.
    left: Vec<(u8, bool, bool)>,
    /// The messages that are in the composer again.
    back: Vec<u8>,
    drafts: DraftFlags,
    queued: u8,
    fences: u8,
    gone: u8,
    disk: DiskDigest,
}

#[derive(Clone)]
struct World {
    sessions: SessionService,
    open_window: u64,
    window_open: bool,
    /// The number of the id the message has now; 0 before it was sent.
    message: u8,
    minted: u8,
    drop_wished: bool,
    /// It was stopped, and the user did not go on with it since.
    is_stopped: bool,
    queue_full: bool,
    disk_full: bool,
    /// Who is signed in: the first account or the second.
    is_b: bool,
    /// What is in the queue of the engines was sent by the second one.
    sent_by_b: bool,
    /// What is in the queue of the engines was sent by another account.
    is_of_another: bool,
    /// The engine that took in what is there.
    taken_by: u8,
    /// An engine was lost, another account came or it is another run, and the user did not go on since.
    rests: bool,
    troubles: u8,
    /// How often the user can still change what came back, which is another message then. What says the same goes out
    /// twice where nobody can tell that the first one arrived.
    changes: u8,
    /// Whether nobody can tell: a look-up says nothing, and a request arrives after its answer was given up.
    can_be_unheard: bool,
    /// Whether the disk and the queue of steps can be full. Where they cannot, what is written is there at once.
    can_be_full: bool,
    jobs: Vec<Job>,
    disk_doc: Arc<UnsentTexts>,
    disk_digest: DiskDigest,
    drafts: DraftFlags,
    now_ms: u64,
    seq: u64,
    /// The engine that runs or ran last. The next one starts once it is gone, and all share one database.
    engine: u8,
    engine_runs: bool,
    fence_taken_back: bool,
    /// The number of the id in the queue of the engines, and of the one that was carried out.
    queue: u8,
    delivered: u8,
    /// The message whose request is still on its way to the engine that runs, though nobody waits for its answer. One the
    /// engine let go of, or has not as it was asked for, does not come any more: that is as far as it can be asked.
    late: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Press,
    PressChanged,
    GoesOn,
    Wish(OutgoingWish),
    WindowOpen(bool),
    Pump,
    BackoffOver,
    Saved(bool),
    TakenIn,
    TakenInLate,
    SendAdmitted,
    SendLost,
    SendRefused,
    TurnedBack,
    Withdrawn { worked: bool, ok: bool },
    Asked { known: bool },
    TakenOut { worked: bool, ok: bool },
    LookedUp,
    Enqueued,
    Delivered,
    Said,
    Cancelled,
    EngineStarts,
    EngineRetired,
    EngineLost { keeps_queue: bool },
    FenceTakenBack,
    QueueFull(bool),
    DiskFull(bool),
    OtherAccount,
    SameAccount,
    Restart,
}

fn id_of(step: &OutgoingStep) -> &MessageId {
    match step {
        OutgoingStep::DropLocal { id }
        | OutgoingStep::ResetToHere { id }
        | OutgoingStep::PrepareEngine { id }
        | OutgoingStep::ReturnToDraft { id }
        | OutgoingStep::Save { id, .. }
        | OutgoingStep::Send { id, .. }
        | OutgoingStep::Withdraw { id, .. }
        | OutgoingStep::Ask { id, .. } => id,
        OutgoingStep::TakeOut { .. } => unreachable!("it is of no message"),
    }
}

/// The history of the chat as the engine of `generation` has it: nothing was said yet.
fn nothing_said(generation: EngineGeneration, seq: EventSeq) -> crate::timeline::HistorySnapshot {
    crate::timeline::HistorySnapshot {
        generation,
        seq,
        messages: Vec::new(),
        execution: crate::timeline::HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    }
}

/// A receipt of a send nobody knows the outcome of.
fn unknown() -> PromptReceipt {
    let lost = PromptReceipt::from(ambiguous(AmbiguousCause::Timeout));
    PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..lost }
}

fn started(message: &MessageId) -> TimelineEvent {
    TimelineEvent::MessageStarted { message_id: message.clone(), role: MessageRole::User, turn_id: None }
}

impl World {
    fn initial(changes: u8, troubles: u8, fx: &Fixture, cache: &mut DiskCache) -> Self {
        let mut sessions = SessionService::new();
        let open_window = 1;
        let key = fx.key_for(open_window);
        let (model, variant) = (Some(fx.model.clone()), Some(fx.variant.clone()));
        let (attachment, content) = (fx.pdf.clone(), Some(fx.pdf_digest));
        for command in [
            Command::AccountIs(here(1, fx.accounts[0].clone())),
            Command::UnsentRead { texts: UnsentTexts::default() },
            Command::ChatShown { key: key.clone() },
            Command::SelectTier { key: key.clone(), tier: PermissionTier::Ask },
            Command::SetDraftModel { key: key.clone(), model, variant },
            Command::EditDraft { key: key.clone(), text: String::from(MSG_TEXT) },
            Command::AttachToDraft { key: key.clone(), attachment, content },
        ] {
            sessions.apply(command).unwrap();
        }
        sessions.comment(&key, sample_comment_line(), String::from("verify edge case"));
        let (disk_doc, disk_digest) = encode_and_digest(&sessions.snapshot().unsent, fx, cache);
        let mut world = Self {
            sessions,
            open_window,
            window_open: true,
            message: 0,
            minted: 0,
            drop_wished: false,
            is_stopped: false,
            queue_full: false,
            disk_full: false,
            is_b: false,
            sent_by_b: false,
            is_of_another: false,
            taken_by: 0,
            rests: false,
            troubles,
            changes,
            can_be_unheard: false,
            can_be_full: true,
            jobs: Vec::new(),
            disk_doc,
            disk_digest,
            drafts: DraftFlags::default(),
            now_ms: 0,
            seq: 1,
            engine: 1,
            engine_runs: true,
            fence_taken_back: false,
            queue: 0,
            delivered: 0,
            late: 0,
        };
        world.refresh_drafts(fx);
        world
    }

    /// What there is of the last message that was sent and is not where it stays yet. One that a later message took the
    /// place of is not on the page.
    fn record(&self) -> Option<&OutgoingRecord> {
        self.sessions.snapshot().outgoing.values().rfind(|rec| !rec.is_replaced)
    }

    /// The number of the message [`Self::record`] is of.
    fn now(&self, fx: &Fixture) -> u8 {
        self.record().map_or(self.message, |rec| fx.number(rec.submission.message_id.as_str()))
    }

    fn refresh_drafts(&mut self, fx: &Fixture) {
        let snapshot = self.sessions.snapshot();
        if self.window_open {
            let key = fx.key_for(self.open_window);
            let open_intact = fx.draft_matches_intact(&self.sessions, &key);
            let open_any = snapshot.drafts.get(&key).is_some_and(|draft| !draft.is_blank())
                || !snapshot.comments_of(&key).is_empty();
            self.drafts = DraftFlags { open_intact, open_any, ..DraftFlags::default() };
            return;
        }
        self.drafts = DraftFlags::default();
        if snapshot.unsent.of(Some(&fx.session_id)).is_some() {
            let mut opened = self.sessions.clone();
            opened.apply(Command::ChatShown { key: fx.probe_key_98.clone() }).unwrap();
            self.drafts.parked_intact = fx.draft_matches_intact(&opened, &fx.probe_key_98);
            self.drafts.parked_any =
                opened.snapshot().drafts.get(&fx.probe_key_98).is_some_and(|draft| !draft.is_blank())
                    || !opened.snapshot().comments_of(&fx.probe_key_98).is_empty();
        }
    }

    /// What is written without a step of the message is written once nothing else is being written.
    fn flush(&mut self, fx: &Fixture, cache: &mut DiskCache) {
        self.sessions.snapshot.sync_outgoing_to_unsent();
        let is_writing = self.jobs.iter().any(|job| job.writes.is_some());
        if !self.disk_full && !is_writing && self.sessions.snapshot().unsent != *self.disk_doc {
            (self.disk_doc, self.disk_digest) = encode_and_digest(&self.sessions.snapshot().unsent, fx, cache);
        }
        self.refresh_drafts(fx);
    }

    fn is_said(&self, fx: &Fixture) -> bool {
        let timeline = self.sessions.snapshot().timeline(&fx.session_id);
        timeline.is_some_and(|timeline| (1..=self.minted).any(|id| timeline.message(fx.id(id)).is_some()))
    }

    /// What the queue the page shows has of it.
    fn queued(&self, fx: &Fixture) -> u8 {
        let timeline = self.sessions.snapshot().timeline(&fx.session_id);
        let queued = timeline.and_then(|timeline| timeline.dock().queue().iter().next().map(|item| item.id.as_str()));
        queued.map_or(0, |id| fx.number(id))
    }

    fn is_queued(&self, id: &MessageId, fx: &Fixture) -> bool {
        let timeline = self.sessions.snapshot().timeline(&fx.session_id);
        timeline.is_some_and(|timeline| timeline.dock().queue().iter().any(|item| item.id.as_str() == id.as_str()))
    }

    /// 1 for the last message that was sent, 2 for the one before it.
    fn seen(&self, id: u8) -> u8 {
        if id == 0 { 0 } else { 1 + self.minted - id }
    }

    fn generation(&self) -> EngineGeneration {
        EngineGeneration::new(u64::from(self.engine))
    }

    fn live(&self) -> Option<LiveEngine> {
        let live = LiveEngine { generation: self.generation(), fence_taken_back: self.fence_taken_back };
        self.engine_runs.then_some(live)
    }

    fn runs(&self, generation: EngineGeneration) -> bool {
        self.live().is_some_and(|live| live.generation == generation)
    }

    fn hears(&mut self, event: TimelineEvent, fx: &Fixture) {
        self.seq += 1;
        let live = LiveEvent { generation: self.generation(), seq: EventSeq::new(self.seq), event };
        self.sessions.apply_live_event(fx.session_id.clone(), live);
    }

    fn has(&self, message: u8) -> bool {
        self.queue == message || self.delivered == message
    }

    /// The engine takes `message` in. The same id twice is one message.
    fn takes(&mut self, message: u8) -> Result<(), String> {
        if self.fence_taken_back {
            return Err(String::from("I4: an engine with a folder that was taken back gets it"));
        }
        if !self.has(message) {
            if self.queue > 0 || self.delivered > 0 {
                return Err(format!("I1: it is carried out twice: queue={} delivered={}", self.queue, self.delivered));
            }
            (self.queue, self.is_of_another, self.sent_by_b) = (message, false, self.is_b);
            self.taken_by = self.engine;
        }
        Ok(())
    }

    fn begins(&mut self, step: &OutgoingStep, fx: &Fixture, cache: &mut DiskCache) -> Result<(), String> {
        let id = id_of(step).clone();
        let message = fx.number(id.as_str());
        let of = |world: &Self| world.sessions.snapshot().outgoing.get(&id).cloned();
        let was = of(self);
        let is_unclear = was.as_ref().is_some_and(|rec| rec.is_unclear);
        let is_removed = was.as_ref().is_some_and(|rec| rec.wish == OutgoingWish::Drop);
        let unclear = was.iter().flat_map(|rec| &rec.unclear);
        let unclear = unclear.map(|sent| fx.number(sent.submission.message_id.as_str())).collect();
        if let OutgoingStep::Send { engine, .. } = step {
            let is_revoked = self.fence_taken_back || self.sessions.snapshot().engines.is_revoked(*engine);
            let written = self.disk_digest.outgoing[usize::from(message) - 1];
            let is_written = matches!(written, Some((place, _, true)) if place.engine() == Some(*engine));
            for (is_wrong, what) in [
                (self.drop_wished || is_removed, "I3: it goes out though it was taken away"),
                (self.is_stopped, "I3: it goes out though it was stopped"),
                (is_revoked, "I4: it goes to an engine that still has a folder that was taken back"),
                (self.rests, "K: it goes out by itself in another run, for another account or after a loss"),
                (!is_written, "A: it goes out and the disk does not say so"),
                // The same message goes on by its own press.
                (
                    ![0, message].contains(&self.queue) && self.is_of_another,
                    "L: what another account sent goes on with it",
                ),
            ] {
                if is_wrong {
                    return Err(format!("{what}: {step:?}, disk={:?}", self.disk_digest));
                }
            }
        }
        self.sessions.begin_outgoing_step(step);
        let Some(active) = of(self).and_then(|rec| rec.active_step) else {
            self.flush(fx, cache);
            return Ok(());
        };
        let writes = matches!(active, ActiveStep::Save { .. }).then(|| {
            self.sessions.snapshot.sync_outgoing_to_unsent();
            encode_and_digest(&self.sessions.snapshot().unsent, fx, cache)
        });
        let is_writing = self.jobs.iter().any(|job| job.writes.is_some());
        // How a write of one that was sent again ends is walked with that of the later one: it ends at once.
        let is_quick = |doc: &Arc<UnsentTexts>| {
            *doc == self.disk_doc || (message < self.minted || !self.can_be_full) && !self.disk_full
        };
        if let (ActiveStep::Save { for_engine }, Some((doc, digest))) = (active, &writes)
            && is_quick(doc)
            && !is_writing
        {
            (self.disk_doc, self.disk_digest) = (Arc::clone(doc), *digest);
            self.sessions.settle_outgoing_save(&id, for_engine, true, self.now_ms);
        } else if self.queue_full {
            self.sessions.outgoing_step_not_begun(&id, self.now_ms);
        } else {
            self.jobs.push(Job {
                step: active,
                message,
                is_unclear,
                unclear,
                arrived: false,
                is_stale: false,
                takes_out: false,
                writes,
            });
        }
        self.refresh_drafts(fx);
        Ok(())
    }

    fn next(&self, fx: &Fixture, cache: &mut DiskCache) -> Result<Vec<(Event, bool, Self)>, String> {
        let mut out = Vec::new();
        self.the_user(fx, cache, &mut out);
        self.the_step(fx, cache, &mut out)?;
        for index in 0..self.jobs.len() {
            self.the_answer(index, fx, cache, &mut out)?;
        }
        self.the_engines(fx, cache, &mut out)?;
        self.the_surroundings(fx, cache, &mut out);
        Ok(out)
    }

    /// This one with one trouble less, if there is one left.
    fn troubled(&self) -> Option<Self> {
        (self.troubles > 0).then(|| Self { troubles: self.troubles - 1, ..self.clone() })
    }

    fn the_user(&self, fx: &Fixture, cache: &mut DiskCache, out: &mut Vec<(Event, bool, Self)>) {
        let rec = self.record();
        let key = fx.key_for(self.open_window);
        let is_there_to_send = self.window_open && self.drafts.open_intact && !self.drop_wished;
        let is_sent = |event: Event| match event {
            Event::PressChanged => self.changes > 0 && self.message > 0,
            _ => true,
        };
        let presses = [Event::Press, Event::PressChanged].into_iter().filter(|event| is_sent(*event));
        // The one it was made of can be on its way out of the engine still, as the user removed that.
        let is_no_other = |rec: &OutgoingRecord| rec.is_in_draft() || rec.wish == OutgoingWish::Drop;
        for event in presses.filter(|_| is_there_to_send && rec.is_none_or(is_no_other)) {
            let mut next = self.clone();
            if event == Event::PressChanged {
                next.changes -= 1;
                for text in [format!("{MSG_TEXT}\n\nor not"), String::from(MSG_TEXT)] {
                    next.sessions.apply(Command::EditDraft { key: key.clone(), text }).unwrap();
                }
            }
            let ids = SequentialIdMint::default();
            (0..self.minted).for_each(|_| drop(ids.mint_message_id()));
            let sent =
                next.sessions.prepare_prompt_submission(&key, fx.directory.clone(), PromptOrigin::Composer, &ids);
            next.message = fx.number(sent.unwrap().submission().message_id.as_str());
            next.minted = next.minted.max(next.message);
            (next.rests, next.is_stopped) = (false, false);
            next.flush(fx, cache);
            out.push((event, true, next));
        }
        let records = &self.sessions.snapshot().outgoing;
        if records.values().any(OutgoingRecord::waits_for_user) {
            let mut next = self.clone();
            next.sessions.goes_on(&key);
            next.rests = false;
            out.push((Event::GoesOn, true, next));
        }
        let Some(rec) = rec.filter(|_| self.window_open) else { return };
        for wish in [OutgoingWish::Drop, OutgoingWish::BackToDraft, OutgoingWish::Now] {
            let is_past = rec.wish == wish || (rec.wish, wish) == (OutgoingWish::Drop, OutgoingWish::BackToDraft);
            if is_past || wish == OutgoingWish::Now && rec.is_in_draft() {
                continue;
            }
            let Some(mut next) = self.troubled() else { break };
            next.wants(wish, fx);
            next.flush(fx, cache);
            out.push((Event::Wish(wish), false, next));
        }
        for (id, rec) in records {
            let OutgoingPlace::Unknown { engine, .. } = rec.place else { continue };
            if rec.wish != OutgoingWish::None || rec.active_step.is_some() {
                continue;
            }
            let mut next = self.clone();
            if self.sessions.snapshot().engines.is_left(id) {
                if !self.engine_runs {
                    continue;
                }
                // Where it is says nothing before an engine let go of it, unless it is in its chat.
                let place = match fx.number(id.as_str()) {
                    number if number == self.delivered => QueuedProbe::Delivered,
                    number if number == self.queue => QueuedProbe::StillQueued,
                    _ => QueuedProbe::Absent,
                };
                next.sessions.settle_look_up(id, LookedUp::Left(place)).unwrap();
            } else if self.runs(engine) && self.has(fx.number(id.as_str())) {
                next.sessions.settle_reconcile_probe(id, ReconcileOutcome::Accepted).unwrap();
            } else {
                next.sessions.finish_outgoing_return_to_draft(id);
            }
            next.flush(fx, cache);
            out.push((Event::LookedUp, true, next));
        }
    }

    /// The user deletes it, stops what waits in its chat, or wants it sent now, in the window that is open. A command is
    /// stopped wherever it is, and one that goes out now may not be in the queue the page shows.
    fn wants(&mut self, wish: OutgoingWish, fx: &Fixture) {
        let (key, message) = (fx.key_for(self.open_window), self.now(fx));
        let (id, item) = (fx.id(message), fx.messages[usize::from(message) - 1].1.id.clone());
        if self.record().is_some_and(|rec| rec.wish == OutgoingWish::Drop) {
            // It is gone for the user: whatever is pressed on what was its row reaches nobody.
            let (directory, before) = (fx.directory.clone(), self.sessions.snapshot().outgoing.clone());
            self.sessions.apply(Command::SendNow { key, directory, item }).unwrap_err();
            self.sessions.set_outgoing_wish(id, wish);
            assert_eq!((self.sessions.take_effects(), &self.sessions.snapshot().outgoing), (Vec::new(), &before));
            return;
        }
        // A draft that is a later message is there as before, and to be sent.
        let is_later = |own: &Repeated| own.message != *id;
        let is_in_later_one = self.drafts.open_any && self.sessions.back_in(&key).last().is_some_and(is_later);
        match wish {
            OutgoingWish::Drop => assert_eq!(self.sessions.delete_waiting(&key, &item), Ok(None)),
            OutgoingWish::Now if self.queued(fx) == message => {
                let directory = fx.directory.clone();
                self.sessions.apply(Command::SendNow { key, directory, item }).unwrap();
                for effect in self.sessions.take_effects() {
                    if let SessionEffect::Dock(DockEffect::SendNow(request)) = effect {
                        self.sessions.apply(Command::SendNowAnswered { request, result: Ok(()) }).unwrap();
                    }
                }
            }
            OutgoingWish::BackToDraft if self.record().is_some_and(OutgoingRecord::waits_to_go_out) => {
                let stopped = self.sessions.stop_waiting_in(&key);
                assert!(stopped.iter().any(|(stopped, _)| stopped == id), "it is not known to be of the chat");
            }
            _ => assert!(self.sessions.set_outgoing_wish(id, wish)),
        }
        self.drop_wished = wish == OutgoingWish::Drop && !is_in_later_one;
        self.is_stopped = wish == OutgoingWish::BackToDraft;
        self.rests &= wish != OutgoingWish::Now;
    }

    fn the_step(&self, fx: &Fixture, cache: &mut DiskCache, out: &mut Vec<(Event, bool, Self)>) -> Result<(), String> {
        let snapshot = self.sessions.snapshot();
        let planned = |may_start| {
            let world = OutgoingWorld {
                now_ms: self.now_ms,
                current_engine: self.live(),
                engines: &snapshot.engines,
                may_start: Some(may_start),
                blocked_by_call: &|_, _| false,
            };
            plan_outgoing_steps(&snapshot.outgoing, &world)
        };
        let mut steps = planned(true);
        // After several losses none starts until the user presses for one.
        let without = if self.engine_runs { Vec::new() } else { planned(false) };
        steps.extend(without.into_iter().filter(|step| !steps.contains(step)).collect::<Vec<_>>());
        for step in steps.iter().filter(|step| !matches!(step, OutgoingStep::PrepareEngine { .. })) {
            let mut next = self.clone();
            if let OutgoingStep::TakeOut { engine, .. } = step {
                next.sessions.begin_outgoing_step(step);
                let step = ActiveStep::Withdraw { engine: *engine };
                let (message, unclear) = (0, Vec::new());
                let (is_unclear, arrived, is_stale, takes_out) = (false, false, false, true);
                next.jobs.push(Job { step, message, is_unclear, unclear, arrived, is_stale, takes_out, writes: None });
                out.push((Event::Pump, true, next));
                continue;
            }
            next.begins(step, fx, cache)?;
            out.push((Event::Pump, true, next));
        }
        let due = snapshot.outgoing.values().filter_map(|rec| Some(rec.retry_at_ms?.due_ms()));
        let due = due.chain(snapshot.engines.left.values().filter_map(|left| left.retry_at_ms));
        for due in due.filter(|due| self.now_ms < *due && *due < u64::MAX) {
            out.push((Event::BackoffOver, true, Self { now_ms: due, ..self.clone() }));
        }
        Ok(())
    }

    fn the_answer(
        &self,
        index: usize,
        fx: &Fixture,
        cache: &mut DiskCache,
        out: &mut Vec<(Event, bool, Self)>,
    ) -> Result<(), String> {
        let job = &self.jobs[index];
        if job.takes_out {
            self.is_taken_out(index, fx, cache, out);
            return Ok(());
        }
        let id = fx.id(job.message);
        // Whether it costs a trouble, and the world without the job.
        let mut ends = |event: Event, is_free: bool, end: &mut dyn FnMut(&mut Self)| {
            let next = if is_free { Some(self.clone()) } else { self.troubled() };
            let Some(mut next) = next else { return };
            next.jobs.remove(index);
            end(&mut next);
            next.flush(fx, cache);
            out.push((event, is_free, next));
        };
        match job.step {
            // One is written after the other.
            ActiveStep::Save { .. } if self.jobs[..index].iter().any(|before| before.writes.is_some()) => {}
            ActiveStep::Save { for_engine } => {
                for saved in [true, false].into_iter().filter(|saved| !(*saved && self.disk_full)) {
                    ends(Event::Saved(saved), saved || self.disk_full, &mut |next| {
                        if saved {
                            (next.disk_doc, next.disk_digest) = job.writes.clone().unwrap();
                        }
                        next.sessions.settle_outgoing_save(id, for_engine, saved && !job.is_stale, next.now_ms);
                    });
                }
            }
            ActiveStep::Send { engine } => {
                let sent = |next: &mut Self, receipt: PromptReceipt| {
                    next.sessions.end_outgoing_send(id, Some(engine), receipt, !job.is_stale);
                };
                ends(Event::SendLost, !self.runs(engine), &mut |next| {
                    if self.can_be_unheard && self.runs(engine) && !job.arrived {
                        next.late = job.message;
                    }
                    sent(next, unknown());
                });
                let is_gone = !self.runs(engine);
                if (is_gone || self.runs(engine) && self.fence_taken_back) && !job.arrived {
                    // It is looked at right before the message leaves.
                    let turned_back = PromptReceipt::held_back(HeldBack::OldFence);
                    ends(Event::TurnedBack, true, &mut |next| sent(next, turned_back.clone()));
                }
                if !self.runs(engine) || self.fence_taken_back && !job.arrived {
                    return Ok(());
                }
                let is_found = job.is_unclear && self.has(job.message) && !job.arrived;
                if job.arrived || is_found {
                    let found = PromptReceipt {
                        probed: Some(ReconcileOutcome::Accepted),
                        found_before_send: true,
                        ..PromptReceipt::unanswered()
                    };
                    let receipt = if is_found { found } else { PromptAdmission::Admitted.into() };
                    ends(Event::SendAdmitted, true, &mut |next| sent(next, receipt.clone()));
                    if job.arrived || !self.can_be_unheard {
                        return Ok(());
                    }
                }
                let arrived = job.unclear.iter().filter(|earlier| self.has(**earlier));
                let arrived: Vec<_> = arrived.map(|earlier| fx.id(*earlier).clone()).collect();
                if !arrived.is_empty() {
                    // All it says is there already.
                    let there = PromptReceipt { arrived, ..PromptReceipt::unanswered() };
                    ends(Event::SendAdmitted, true, &mut |next| {
                        sent(next, there.clone());
                        let messages = &next.sessions.snapshot().outgoing;
                        let mut there = there.arrived.iter().filter_map(|id| messages.get(id));
                        let is_there = |rec: &OutgoingRecord| rec.place.engine() == Some(engine) && !rec.is_in_draft();
                        assert!(job.is_stale || there.all(is_there), "it is with {engine:?}, which said so");
                    });
                    // Or it does not say so, and this goes out whole.
                }
                if !is_found {
                    let refused = PromptReceipt::from(definite(DefiniteSendError::InvalidRequest));
                    ends(Event::SendRefused, false, &mut |next| {
                        if job.is_unclear && next.late == job.message {
                            // It was looked for before it went once more.
                            next.late = 0;
                        }
                        sent(next, refused.clone());
                    });
                }
                let mut next = self.clone();
                next.takes(job.message)?;
                next.jobs[index].arrived = true;
                out.push((Event::TakenIn, true, next));
            }
            ActiveStep::Withdraw { engine } => {
                let is_there = self.runs(engine) && self.queue == job.message;
                for (worked, ok) in [(true, true), (true, false), (false, false)] {
                    if worked && !self.runs(engine) || !worked && !is_there && self.runs(engine) {
                        continue;
                    }
                    let is_free = !self.runs(engine) || worked && ok;
                    ends(Event::Withdrawn { worked, ok }, is_free, &mut |next| {
                        if worked && is_there {
                            next.queue = 0;
                        }
                        if worked && ok && next.late == job.message {
                            next.late = 0;
                        }
                        let said = if ok && !job.is_stale { Ok(()) } else { Err(ControlFailure::Unconfirmed) };
                        next.sessions.settle_outgoing_withdraw(id, engine, said, next.now_ms);
                    });
                }
            }
            ActiveStep::Ask { engine } => {
                let can_say = self.runs(engine) && !job.is_stale;
                for known in [true, false].into_iter().filter(|known| can_say || !*known) {
                    let probe = match (known, self.delivered == job.message, self.queue == job.message) {
                        (false, ..) => QueuedProbe::StillUnknown,
                        (_, true, _) => QueuedProbe::Delivered,
                        (_, _, true) => QueuedProbe::StillQueued,
                        _ => QueuedProbe::Absent,
                    };
                    ends(Event::Asked { known }, known || !can_say, &mut |next| {
                        if probe == QueuedProbe::Absent && next.late == job.message {
                            next.late = 0;
                        }
                        let is_revoked = self.fence_taken_back || next.sessions.snapshot().engines.is_revoked(engine);
                        next.sessions.settle_outgoing_ask(id, engine, probe, is_revoked, next.now_ms);
                    });
                }
            }
        }
        Ok(())
    }

    /// How the step at `index`, which takes what another account left out of the queue, ends.
    fn is_taken_out(&self, index: usize, fx: &Fixture, cache: &mut DiskCache, out: &mut Vec<(Event, bool, Self)>) {
        let job = &self.jobs[index];
        let ActiveStep::Withdraw { engine } = job.step else { unreachable!() };
        let runs = self.runs(engine);
        for (worked, ok) in
            [(true, true), (true, false), (false, false)].into_iter().filter(|(worked, _)| runs || !worked)
        {
            let is_free = !runs || ok;
            let Some(mut next) = (if is_free { Some(self.clone()) } else { self.troubled() }) else { continue };
            next.jobs.remove(index);
            let left = next.sessions.snapshot().left_in(&fx.session_id).messages;
            let (arrived, gone) = left.iter().cloned().partition(|id| self.delivered == fx.number(id.as_str()));
            if worked && left.iter().any(|id| fx.number(id.as_str()) == self.queue) {
                next.queue = 0;
            }
            if ok && left.iter().any(|id| fx.number(id.as_str()) == self.late) {
                next.late = 0;
            }
            let taken = TakenOut { arrived, gone, has_looked: true, is_all: true, ..TakenOut::default() };
            let taken = if ok && !job.is_stale { taken } else { TakenOut::default() };
            next.sessions.settle_taken_out(&fx.session_id, engine, taken, next.now_ms);
            next.flush(fx, cache);
            out.push((Event::TakenOut { worked, ok }, is_free, next));
        }
    }

    /// No engine runs from now on.
    fn engine_ends(&mut self) {
        (self.engine_runs, self.fence_taken_back, self.late) = (false, false, 0);
    }

    fn the_engines(
        &self,
        fx: &Fixture,
        cache: &mut DiskCache,
        out: &mut Vec<(Event, bool, Self)>,
    ) -> Result<(), String> {
        if !self.engine_runs {
            let mut next = self.clone();
            (next.engine, next.engine_runs) = (self.engine + 1, true);
            next.seq += 1;
            let snapshot = nothing_said(next.generation(), EventSeq::new(next.seq));
            next.sessions.note_engines(next.generation(), next.live());
            next.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot }).unwrap();
            next.refresh_drafts(fx);
            out.push((Event::EngineStarts, true, next));
            return Ok(());
        }
        if self.late > 0 {
            // It was sent before the folder was taken back.
            let mut next = Self { late: 0, fence_taken_back: false, ..self.clone() };
            next.takes(self.late)?;
            next.fence_taken_back = self.fence_taken_back;
            out.push((Event::TakenInLate, true, next));
        }
        let queued = self.queued(fx);
        let mut says = |event: Event, said: TimelineEvent, (queue, delivered): (u8, u8)| {
            let mut next = Self { queue, delivered, ..self.clone() };
            next.hears(said, fx);
            next.flush(fx, cache);
            out.push((event, true, next));
        };
        // What another account sent is carried out by nothing but a message that is sent now, and so is what is to be taken
        // out once the engine that took it in is gone.
        let is_left = self.queue > 0 && self.taken_by != self.engine;
        let is_left = is_left && self.sessions.snapshot().engines.is_left(fx.id(self.queue));
        if self.queue > 0 && !self.is_of_another && !is_left {
            let (id, item) = &fx.messages[usize::from(self.queue) - 1];
            if self.queue != queued {
                let said = TimelineEvent::Inbox(InboxEvent::Enqueued { item: item.clone() });
                says(Event::Enqueued, said, (self.queue, 0));
            }
            says(Event::Delivered, started(id), (0, self.queue));
        } else if self.delivered > 0 && !self.is_said(fx) {
            says(Event::Said, started(fx.id(self.delivered)), (0, self.delivered));
        } else if queued > 0 && self.delivered == 0 {
            let id = fx.messages[usize::from(queued) - 1].1.id.clone();
            says(Event::Cancelled, TimelineEvent::Inbox(InboxEvent::Cancelled { id }), (0, 0));
        }
        if self.fence_taken_back {
            let mut next = self.clone();
            next.engine_ends();
            out.push((Event::EngineRetired, true, next));
        } else if let Some(mut next) = self.troubled() {
            next.fence_taken_back = true;
            next.sessions.note_engines(next.generation(), next.live());
            out.push((Event::FenceTakenBack, false, next));
        }
        for keeps_queue in [false, true] {
            let Some(mut next) = self.troubled().filter(|_| !keeps_queue || self.queue > 0) else { continue };
            next.engine_ends();
            next.queue = if keeps_queue { self.queue } else { 0 };
            next.sessions.engine_lost(self.generation());
            next.rests = next.record().is_some();
            next.flush(fx, cache);
            out.push((Event::EngineLost { keeps_queue }, false, next));
        }
        Ok(())
    }

    fn the_surroundings(&self, fx: &Fixture, cache: &mut DiskCache, out: &mut Vec<(Event, bool, Self)>) {
        let turned = |is_trouble: bool| if is_trouble { self.troubled() } else { Some(self.clone()) };
        let has_record = self.record().is_some();
        let can_turn = has_record && self.can_be_full;
        if can_turn && let Some(mut next) = turned(!self.queue_full) {
            next.queue_full = !self.queue_full;
            if self.queue_full {
                next.sessions.wake_outgoing_backoff_if(true);
            }
            out.push((Event::QueueFull(next.queue_full), self.queue_full, next));
        }
        if can_turn && let Some(mut next) = turned(!self.disk_full) {
            next.disk_full = !self.disk_full;
            if self.disk_full {
                next.sessions.wake_outgoing_backoff();
                next.flush(fx, cache);
            }
            out.push((Event::DiskFull(next.disk_full), self.disk_full, next));
        }
        if let Some(mut next) = turned(self.window_open) {
            next.window_open = !self.window_open;
            if self.window_open {
                next.sessions.apply(Command::WindowClosed { window: WindowId::new(self.open_window) }).unwrap();
            } else {
                next.open_window += 1;
                next.sessions.apply(Command::ChatShown { key: fx.key_for(next.open_window) }).unwrap();
            }
            next.flush(fx, cache);
            out.push((Event::WindowOpen(next.window_open), !self.window_open, next));
        }
        if has_record && let Some(mut next) = self.troubled() {
            next.is_b = !self.is_b;
            signs_in(&mut next.sessions, fx.accounts[usize::from(next.is_b)].clone());
            next.jobs.iter_mut().for_each(|job| job.is_stale = true);
            next.engine_ends();
            next.refresh_drafts(fx);
            next.is_of_another = self.queue > 0;
            next.rests = next.record().is_some();
            next.flush(fx, cache);
            out.push((Event::OtherAccount, false, next));
        }
        // The sign-in is over, or the same person signs in once more.
        if has_record && let Some(mut next) = self.troubled() {
            signs_in(&mut next.sessions, fx.accounts[usize::from(self.is_b)].clone());
            next.jobs.iter_mut().for_each(|job| job.is_stale = true);
            next.engine_ends();
            next.refresh_drafts(fx);
            next.rests = next.record().is_some();
            next.flush(fx, cache);
            out.push((Event::SameAccount, false, next));
        }
        // The sign-in and the messages are read in any order.
        for is_known_first in [false, true] {
            let Some(mut next) = self.troubled().filter(|_| !self.disk_full) else { return };
            let known = Command::AccountIs(here(1, fx.accounts[usize::from(self.is_b)].clone()));
            let read = Command::UnsentRead { texts: (*self.disk_doc).clone() };
            let mut sessions = SessionService::new();
            for command in if is_known_first { [known, read] } else { [read, known] } {
                sessions.apply(command).unwrap();
            }
            next.open_window += 1;
            if self.window_open {
                sessions.apply(Command::ChatShown { key: fx.key_for(next.open_window) }).unwrap();
            }
            (next.sessions, next.queue_full) = (sessions, false);
            next.rests = next.record().is_some();
            // What was wished as the application ended was not written yet: the message is as it was.
            let is_as_it_was = self.disk_digest.last().is_some_and(|(_, wish, _)| wish != OutgoingWish::Drop);
            next.drop_wished &= !is_as_it_was && !self.disk_digest.has_intact_draft;
            next.is_stopped = false;
            // Nor was another account that came and went, and whoever sent it is there again.
            next.is_of_another &= self.sent_by_b != self.is_b || self.disk_digest.left.contains(&true);
            next.jobs.clear();
            next.engine_ends();
            next.engine = 0;
            next.refresh_drafts(fx);
            out.push((Event::Restart, false, next));
        }
    }
}

/// Something that is walked over.
trait Walked: Clone + Send + Sync {
    type Event: Copy + Debug + Send;
    type Key: Clone + Debug + Eq + Hash + Send + Sync;

    fn key(&self, fx: &Fixture) -> Self::Key;

    /// What can follow, and whether that is what happens when nothing goes wrong any more.
    fn follows(&self, fx: &Fixture, cache: &mut DiskCache) -> Result<Vec<(Self::Event, bool, Self)>, String>;

    fn check(&self, fx: &Fixture) -> Result<(), String>;

    /// Whether the message is where it stays.
    fn is_ended(&self, fx: &Fixture) -> bool;
}

impl Walked for World {
    type Event = Event;
    type Key = StateKey;

    fn key(&self, fx: &Fixture) -> StateKey {
        let snapshot = self.sessions.snapshot();
        let record = self.record();
        let number = |id: &MessageId| self.seen(fx.number(id.as_str()));
        let back = self.sessions.back_in(&fx.key_for(self.open_window));
        let engines = (1..=self.engine).map(|number| (number, EngineGeneration::new(u64::from(number))));
        let mask = |is: &dyn Fn(EngineGeneration) -> bool| {
            engines.clone().filter(|(_, engine)| is(*engine)).fold(0, |mask, (number, _)| mask | (1u8 << number))
        };
        let key = fx.key_for(self.open_window);
        // Which number the last one has says nothing of what comes next.
        let seen_on_disk = |mut disk: DiskDigest| {
            disk.outgoing[..usize::from(self.minted)].reverse();
            disk.is_replaced[..usize::from(self.minted)].reverse();
            disk.left[..usize::from(self.minted)].reverse();
            // Nor does it matter which of the two is there.
            disk.is_of.rotate_left(usize::from(self.is_b));
            disk
        };
        let digest = |job: &Job| {
            let writes = job.writes.as_ref().map(|(_, digest)| seen_on_disk(*digest));
            let unclear = job.unclear.iter().map(|id| self.seen(*id)).collect();
            (
                job.step,
                self.seen(job.message),
                (job.is_unclear, unclear),
                job.arrived,
                [job.is_stale, job.takes_out],
                writes,
            )
        };
        let is_due = |left: &Left| left.retry_at_ms.is_none_or(|due| due <= self.now_ms);
        let left = |left: &Left| {
            let (is_asked, is_due) = (left.asked.is_some(), is_due(left));
            // It can be left something by no name of its own.
            left.messages.iter().map(number).chain([0]).map(|id| (id, is_asked, is_due)).collect::<Vec<_>>()
        };
        StateKey {
            facts: [
                self.message > 0,
                self.window_open,
                self.drop_wished,
                self.is_stopped,
                self.queue_full,
                self.disk_full,
                self.engine_runs,
                self.fence_taken_back,
                self.is_said(fx),
                !self.sessions.outlived.is_empty(),
                self.is_of_another,
                self.sent_by_b != self.is_b,
                self.queue > 0 && self.taken_by == self.engine,
                self.rests,
                record.is_some_and(|rec| rec.key.window == key.window),
            ],
            troubles: self.troubles,
            changes: self.changes,
            engine: self.engine,
            queue: self.seen(self.queue),
            delivered: self.seen(self.delivered),
            late: self.seen(self.late),
            jobs: self.jobs.iter().map(digest).collect(),
            records: snapshot
                .outgoing
                .iter()
                .map(|(id, rec)| {
                    let unclear = rec.unclear.iter().map(|sent| number(&sent.submission.message_id));
                    (number(id), RecordDigest::of(rec, self.now_ms), unclear.collect())
                })
                .collect(),
            sent: snapshot.submissions.iter().map(|(id, sent)| (number(id), SentDigest::of(sent))).collect(),
            left: snapshot.engines.left.values().flat_map(left).collect(),
            back: back.iter().map(|repeated| number(&repeated.message)).collect(),
            drafts: self.drafts,
            queued: self.seen(self.queued(fx)),
            fences: mask(&|engine| snapshot.engines.is_revoked(engine)),
            gone: mask(&|engine| snapshot.engines.is_gone(engine)),
            disk: seen_on_disk(self.disk_digest),
        }
    }

    fn follows(&self, fx: &Fixture, cache: &mut DiskCache) -> Result<Vec<(Event, bool, Self)>, String> {
        self.next(fx, cache)
    }

    fn check(&self, fx: &Fixture) -> Result<(), String> {
        let (drafts, has) = (self.drafts, (self.queue, self.delivered));
        let says = |what: &str| Err(format!("{what}: queue and delivered={has:?} {drafts:?}"));
        if self.message == 0 {
            return Ok(());
        }
        if self.is_said(fx) && (drafts.open_any || drafts.parked_any) {
            return says("I2: it arrived and is there to be sent again");
        }
        // One no engine has yet asks for the other before it goes out, and goes only without it.
        let messages = &self.sessions.snapshot().outgoing;
        let asks_for_it = |rec: &OutgoingRecord| {
            let is_other = |sent: &Unclear| messages.contains_key(&sent.submission.message_id);
            !matches!(rec.place, OutgoingPlace::There { .. }) && rec.unclear.iter().any(is_other)
        };
        let is_wanted = |rec: &OutgoingRecord| matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now);
        let is_going = |rec: &&OutgoingRecord| !rec.is_in_draft() && is_wanted(rec) && !asks_for_it(rec);
        if messages.values().filter(is_going).count() > 1 {
            return says("I1: it is on its way twice");
        }
        // What a later one says is no row beside that, and a press on the row it was has nobody send it.
        for (id, _) in messages.iter().filter(|(_, rec)| rec.is_replaced) {
            let (mut pressed, item) = (self.sessions.clone(), InboxItemId::new(id.as_str()).unwrap());
            pressed.wants_now(&item, None);
            let is_there = |key| self.sessions.snapshot().on_its_way(&key).iter().any(|sent| sent.message == id);
            if [1, 2].into_iter().any(|window| is_there(fx.key_for(window))) {
                return says("B: it is shown beside the later one that says it");
            }
            if pressed.snapshot().outgoing[id].wish == OutgoingWish::Now {
                return says("I1: it goes now beside the later one that says it");
            }
        }
        // Nothing asks an engine for one that is on its way no more, and that no later one says that is still to be let go,
        // and the next turn of the chat carries it out.
        let engines = &self.sessions.snapshot().engines;
        let is_to_go = |id: &MessageId| {
            let mut said = messages.values().filter(|rec| rec.wish == OutgoingWish::Drop).flat_map(|rec| &rec.unclear);
            messages.contains_key(id) || said.any(|sent| sent.submission.message_id == *id)
        };
        let is_seen_to = |id| is_to_go(id) || engines.is_left(id) || !self.jobs.is_empty();
        if self.drop_wished && self.queue > 0 && !is_seen_to(fx.id(self.queue)) {
            return says("I3: it was taken away, and an engine has it still");
        }
        let is_delivered = self.delivered > 0;
        let Some(rec) = self.record() else {
            let is_intact = drafts.open_intact || drafts.parked_intact;
            let is_somewhere = is_delivered || is_intact || self.drop_wished;
            return if is_somewhere { Ok(()) } else { says("I2: it is nowhere, or not as it was") };
        };
        let (key, message) = (fx.key_for(self.open_window), self.now(fx));
        let id = fx.id(message);
        let is_shown = |id| self.sessions.snapshot().on_its_way(&key).iter().any(|sent| sent.message == id);
        if !rec.is_in_draft() && !is_delivered && !self.is_queued(id, fx) && !is_shown(id) {
            return says("B: it counts and is shown nowhere");
        }
        // So is an earlier one the engine of this account is known to have, unless the later one says it.
        if let Some(earlier) = (1..message).find(|number| *number == self.queue).map(|number| fx.id(number))
            && !self.is_of_another
            && self.sessions.snapshot().is_admitted(earlier)
            && !messages.get(earlier).is_some_and(|rec| rec.is_replaced)
            && !self.is_queued(earlier, fx)
            && !is_shown(earlier)
        {
            return says("B: an earlier one counts and is shown nowhere");
        }
        if rec.waits_for_user() && rec.chat_was != ChatWas::AtWork {
            return says("W: it waits for the user though nothing was at work before it");
        }
        // The page says that it goes out by itself, or that it waits for the user, and so it is however long that takes.
        let snapshot = self.sessions.snapshot();
        if rec.place.is_here() && rec.active_step.is_none() && is_wanted(rec) && !asks_for_it(rec) {
            let world = OutgoingWorld {
                now_ms: u64::MAX - 1,
                current_engine: None,
                engines: &snapshot.engines,
                may_start: Some(true),
                blocked_by_call: &|_, rec| snapshot.has_to_follow(rec, true),
            };
            let goes_on = !plan_outgoing_steps(&BTreeMap::from([(id.clone(), rec.clone())]), &world).is_empty();
            let says_so = snapshot.waits_in(&rec.key, true);
            let says_so = says_so.map(|waits| matches!(waits, SendWaits::Engine | SendWaits::Disk));
            if says_so != Some(goes_on) {
                return says("W: the page does not say what it waits for");
            }
        }
        let is_on_the_disk =
            self.disk_digest.last().is_some_and(|(_, _, intact)| intact) || self.disk_digest.has_intact_draft;
        if !self.drop_wished && !rec.place.is_here() && !is_delivered && !is_on_the_disk {
            return says("A: it left and the disk does not have it");
        }
        Ok(())
    }

    fn is_ended(&self, _: &Fixture) -> bool {
        if self.message == 0 {
            return true;
        }
        if self.record().is_some() {
            return false;
        }
        let is_in_a_draft = self.drafts.open_any || self.drafts.parked_any;
        if !is_in_a_draft && self.delivered > 0 {
            return true;
        }
        let is_intact = self.drafts.open_intact || self.drafts.parked_intact;
        self.queue + self.delivered == 0 && if self.drop_wished { !is_in_a_draft } else { is_intact }
    }
}

/// The next steps of `sessions` while `engine` runs. What is sent behind a command waits for it, as the application has
/// it ([`Snapshot::has_to_follow`]).
fn planned(
    sessions: &SessionService,
    now_ms: u64,
    engine: Option<EngineGeneration>,
    may_start: bool,
) -> Vec<OutgoingStep> {
    let snapshot = sessions.snapshot();
    let world = OutgoingWorld {
        now_ms,
        current_engine: engine.map(|generation| LiveEngine { generation, fence_taken_back: false }),
        engines: &snapshot.engines,
        may_start: Some(may_start),
        blocked_by_call: &|_, rec| snapshot.has_to_follow(rec, true),
    };
    let mut steps = plan_outgoing_steps(&snapshot.outgoing, &world);
    // An engine comes by itself here: that step only says which model it is.
    let is_decided = |id: &MessageId| snapshot.outgoing.get(id).is_some_and(OutgoingRecord::is_model_decided);
    steps.retain(|step| !matches!(step, OutgoingStep::PrepareEngine { id } if is_decided(id)));
    steps
}

/// What becomes of two messages of one chat, the second pressed whenever the user likes.
#[derive(Clone)]
struct Pair {
    sessions: SessionService,
    key: DraftKey,
    pressed: u8,
    queue_full: bool,
    troubles: u8,
    jobs: Vec<(ActiveStep, u8)>,
    now_ms: u64,
    seq: u64,
    engine: u8,
    engine_runs: bool,
    queue: Vec<u8>,
    delivered: BTreeSet<u8>,
    /// The first one was refused, and the user sent it once more, after the second one.
    is_again: bool,
    /// Whether an engine starts when one is needed.
    may_start: bool,
    /// The number of the message each of them is: the first one is another one then where nobody has it.
    numbers: [u8; 2],
    /// The later one went out before the earlier one, which was still going to.
    overtook: bool,
}

const SAID: [&str; 2] = ["first of all", "and then this"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairEvent {
    Press,
    PressAgain,
    GoesOn,
    Wish(u8, OutgoingWish),
    Stop,
    Pump,
    BackoffOver,
    LookedUp(u8),
    Saved(u8, bool),
    TakenIn(u8),
    SendAdmitted(u8),
    SendLost(u8),
    SendRefused(u8),
    Found(u8),
    Withdrawn(u8),
    Asked(u8),
    Delivered(u8),
    QueueFull(bool),
    EngineStarts,
    EngineLost,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PairKey {
    facts: [bool; 4],
    numbers: [u8; 2],
    pressed: u8,
    troubles: u8,
    engine: u8,
    queue: Vec<u8>,
    delivered: BTreeSet<u8>,
    jobs: Vec<(ActiveStep, u8)>,
    records: [Option<RecordDigest>; 2],
    sent: [Option<SentDigest>; 2],
    /// Those that are to be taken out of the queue.
    left: [bool; MAX_IDS as usize],
    outlived: [bool; 2],
    is_in_draft: [bool; 2],
    is_lost: bool,
}

impl Pair {
    /// Whether an engine carried out what `number` says. 3 says what 1 did, and does not go out once that arrived.
    fn is_delivered(&self, number: u8) -> bool {
        self.delivered.contains(&number) || number == 3 && self.delivered.contains(&1)
    }

    fn initial(may_start: bool, fx: &Fixture) -> Self {
        let mut sessions = SessionService::new();
        let key = fx.key_for(1);
        let (model, variant) = (Some(fx.model.clone()), Some(fx.variant.clone()));
        for command in [
            Command::UnsentRead { texts: UnsentTexts::default() },
            Command::ChatShown { key: key.clone() },
            Command::SetDraftModel { key: key.clone(), model, variant },
            Command::EditDraft { key: key.clone(), text: String::from(SAID[0]) },
        ] {
            sessions.apply(command).unwrap();
        }
        let (queue, delivered, jobs) = (Vec::new(), BTreeSet::new(), Vec::new());
        let (engine, engine_runs, troubles) = (1, true, TROUBLES - 1);
        let (pressed, queue_full, now_ms, seq, is_again, overtook) = (0, false, 0, 1, false, false);
        Self {
            sessions,
            key,
            pressed,
            queue_full,
            troubles,
            jobs,
            now_ms,
            seq,
            engine,
            engine_runs,
            queue,
            delivered,
            is_again,
            may_start,
            numbers: [1, 2],
            overtook,
        }
    }

    fn generation(&self) -> EngineGeneration {
        EngineGeneration::new(u64::from(self.engine))
    }

    fn runs(&self, engine: EngineGeneration) -> bool {
        self.engine_runs && engine == self.generation()
    }

    fn typed(&self) -> &str {
        self.sessions.snapshot().drafts.get(&self.key).map_or("", |draft| draft.text.as_str())
    }

    /// Whether `said` is there to be sent: in the composer, or beside it as a message that came back.
    fn is_to_be_sent(&self, said: &str) -> bool {
        let mut waiting = self.sessions.snapshot().unsent.waiting_for(&self.key);
        self.typed().contains(said) || waiting.any(|draft| draft.text.contains(said))
    }

    fn record(&self, fx: &Fixture, number: u8) -> Option<&OutgoingRecord> {
        self.sessions.snapshot().outgoing.get(fx.id(number))
    }

    /// The two, the one that was sent last behind the other one.
    const fn in_their_order(&self) -> [u8; 2] {
        let [first, second] = self.numbers;
        if self.is_again { [second, first] } else { [first, second] }
    }

    /// Those that were sent.
    fn sent(&self) -> impl Iterator<Item = u8> + use<> {
        self.numbers.into_iter().take(usize::from(self.pressed))
    }

    fn plan(&self) -> Vec<OutgoingStep> {
        planned(&self.sessions, self.now_ms, self.engine_runs.then(|| self.generation()), self.may_start)
    }

    /// All of `steps` in their order, as the application begins them.
    fn begins(&mut self, steps: &[OutgoingStep], fx: &Fixture) {
        for step in steps {
            if let OutgoingStep::PrepareEngine { id } = step {
                self.sessions.decide_outgoing_model(id, Some(fx.model.clone()), Some(fx.variant.clone()));
            }
            self.sessions.begin_outgoing_step(step);
            if let OutgoingStep::TakeOut { chat, engine } = step {
                self.is_taken_out(chat, *engine, fx);
                continue;
            }
            for number in self.sent() {
                let is_new = |step: &ActiveStep| !self.jobs.contains(&(*step, number));
                let Some(active) = self.record(fx, number).and_then(|rec| rec.active_step).filter(is_new) else {
                    continue;
                };
                if self.queue_full {
                    self.sessions.outgoing_step_not_begun(fx.id(number), self.now_ms);
                } else {
                    self.jobs.push((active, number));
                }
            }
        }
    }

    /// The engine lets go of what is left in `chat` at once. What else can come of that is walked with one message.
    fn is_taken_out(&mut self, chat: &SessionId, engine: EngineGeneration, fx: &Fixture) {
        let left = self.sessions.snapshot().left_in(chat).messages;
        let (arrived, gone): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|id| self.delivered.contains(&fx.number(id.as_str())));
        self.queue.retain(|queued| !gone.contains(fx.id(*queued)));
        let taken = TakenOut { arrived, gone, has_looked: true, is_all: true, ..TakenOut::default() };
        self.sessions.settle_taken_out(chat, engine, taken, self.now_ms);
    }

    fn the_answer(&self, index: usize, fx: &Fixture, out: &mut Vec<(PairEvent, bool, Self)>) {
        let (step, number) = self.jobs[index];
        let id = fx.id(number);
        let has_it = self.queue.contains(&number) || self.delivered.contains(&number);
        let mut ends = |event: PairEvent, is_free: bool, end: &mut dyn FnMut(&mut Self)| {
            let next = if is_free { Some(self.clone()) } else { self.troubled() };
            let Some(mut next) = next else { return };
            next.jobs.remove(index);
            end(&mut next);
            out.push((event, is_free, next));
        };
        match step {
            ActiveStep::Save { for_engine } => {
                for saved in [true, false] {
                    ends(PairEvent::Saved(number, saved), saved, &mut |next| {
                        next.sessions.settle_outgoing_save(id, for_engine, saved, next.now_ms);
                    });
                }
            }
            // One is handed over after the other.
            ActiveStep::Send { .. }
                if self.jobs[..index].iter().any(|(before, _)| matches!(before, ActiveStep::Send { .. })) => {}
            ActiveStep::Send { engine } => {
                let sent = |next: &mut Self, receipt: PromptReceipt| {
                    next.sessions.end_outgoing_send(id, Some(engine), receipt, true);
                };
                ends(PairEvent::SendLost(number), !self.runs(engine), &mut |next| sent(next, unknown()));
                if !self.runs(engine) {
                    return;
                }
                if has_it {
                    ends(PairEvent::SendAdmitted(number), true, &mut |next| {
                        sent(next, PromptAdmission::Admitted.into());
                    });
                    return;
                }
                // Looked for before what repeats it goes out ([`crate::send_what_did_not_arrive`]).
                let is_found = |sent: &Unclear| {
                    let earlier = fx.number(sent.submission.message_id.as_str());
                    self.queue.contains(&earlier) || self.delivered.contains(&earlier)
                };
                let unclear = self.record(fx, number).into_iter().flat_map(|rec| &rec.unclear);
                let arrived: Vec<_> =
                    unclear.filter(|sent| is_found(sent)).map(|sent| sent.submission.message_id.clone()).collect();
                if !arrived.is_empty() {
                    ends(PairEvent::Found(number), true, &mut |next| {
                        sent(next, PromptReceipt { arrived: arrived.clone(), ..PromptReceipt::unanswered() });
                    });
                    return;
                }
                ends(PairEvent::SendRefused(number), false, &mut |next| {
                    sent(next, definite(DefiniteSendError::InvalidRequest).into());
                });
                let mut next = self.clone();
                next.queue.push(number);
                let is_now = self.record(fx, number).is_some_and(|rec| rec.wish == OutgoingWish::Now);
                let is_going = |rec: &OutgoingRecord| {
                    matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now)
                        && !matches!(rec.place, OutgoingPlace::There { .. } | OutgoingPlace::Unknown { .. })
                };
                let [earlier, later] = self.in_their_order();
                next.overtook |= number == later && !is_now && self.record(fx, earlier).is_some_and(is_going);
                out.push((PairEvent::TakenIn(number), true, next));
            }
            ActiveStep::Withdraw { engine } => ends(PairEvent::Withdrawn(number), true, &mut |next| {
                if self.runs(engine) {
                    next.queue.retain(|queued| *queued != number);
                }
                next.sessions.settle_outgoing_withdraw(id, engine, Ok(()), next.now_ms);
            }),
            ActiveStep::Ask { engine } => {
                let probe = match (self.runs(engine), self.queue.contains(&number)) {
                    (false, _) => QueuedProbe::StillUnknown,
                    (_, true) => QueuedProbe::StillQueued,
                    _ if has_it => QueuedProbe::Delivered,
                    _ => QueuedProbe::Absent,
                };
                ends(PairEvent::Asked(number), true, &mut |next| {
                    next.sessions.settle_outgoing_ask(id, engine, probe, false, next.now_ms);
                });
            }
        }
    }

    fn troubled(&self) -> Option<Self> {
        (self.troubles > 0).then(|| Self { troubles: self.troubles - 1, ..self.clone() })
    }
}

impl Walked for Pair {
    type Event = PairEvent;
    type Key = PairKey;

    fn key(&self, fx: &Fixture) -> PairKey {
        let snapshot = self.sessions.snapshot();
        let each = self.numbers.map(|number| fx.id(number));
        PairKey {
            facts: [self.engine_runs, self.queue_full, self.is_again, self.overtook],
            numbers: self.numbers,
            pressed: self.pressed,
            troubles: self.troubles,
            engine: self.engine,
            queue: self.queue.clone(),
            delivered: self.delivered.clone(),
            jobs: self.jobs.clone(),
            records: each.map(|id| snapshot.outgoing.get(id).map(|rec| RecordDigest::of(rec, self.now_ms))),
            sent: each.map(|id| snapshot.submissions.get(id).map(SentDigest::of)),
            left: std::array::from_fn(|index| snapshot.engines.is_left(&fx.messages[index].0)),
            outlived: each.map(|id| self.sessions.outlived.contains(id)),
            is_in_draft: SAID.map(|said| self.is_to_be_sent(said)),
            is_lost: self.sessions.snapshot().engines.is_gone(self.generation()),
        }
    }

    fn follows(&self, fx: &Fixture, _: &mut DiskCache) -> Result<Vec<(PairEvent, bool, Self)>, String> {
        let mut out = Vec::new();
        if self.pressed < 2 && self.typed() == SAID[usize::from(self.pressed)] {
            let mut next = self.clone();
            let ids = SequentialIdMint::default();
            (0..self.pressed).for_each(|_| drop(ids.mint_message_id()));
            let (key, folder) = (self.key.clone(), fx.directory.clone());
            next.sessions.prepare_prompt_submission(&key, folder, PromptOrigin::Composer, &ids).unwrap();
            next.pressed += 1;
            if next.pressed == 1 {
                next.sessions.apply(Command::EditDraft { key, text: String::from(SAID[1]) }).unwrap();
            }
            out.push((PairEvent::Press, true, next));
        }
        let is_back = self.record(fx, 1).is_none() && self.typed() == SAID[0];
        if self.pressed == 2 && is_back && !self.is_again && !self.delivered.contains(&1) {
            let (mut next, ids) = (self.clone(), SequentialIdMint::default());
            (0..self.pressed).for_each(|_| drop(ids.mint_message_id()));
            let folder = fx.directory.clone();
            let sent = next.sessions.prepare_prompt_submission(&self.key, folder, PromptOrigin::Composer, &ids);
            (next.is_again, next.numbers[0]) = (true, fx.number(sent.unwrap().submission().message_id.as_str()));
            out.push((PairEvent::PressAgain, true, next));
        }
        let snapshot = self.sessions.snapshot();
        if snapshot.outgoing.values().any(OutgoingRecord::waits_for_user) {
            let mut next = self.clone();
            next.sessions.goes_on(&self.key);
            out.push((PairEvent::GoesOn, true, next));
        }
        if let Some(mut next) = self.troubled()
            && !next.sessions.stop_waiting_in(&self.key).is_empty()
        {
            out.push((PairEvent::Stop, false, next));
        }
        for number in self.sent() {
            let Some(rec) = self.record(fx, number) else { continue };
            for wish in [OutgoingWish::Now, OutgoingWish::BackToDraft] {
                if let Some(mut next) = self.troubled().filter(|_| rec.wish == OutgoingWish::None && !rec.is_in_draft())
                {
                    next.sessions.set_outgoing_wish(fx.id(number), wish);
                    out.push((PairEvent::Wish(number, wish), false, next));
                }
            }
            if rec.is_in_draft() && rec.active_step.is_none() {
                let mut next = self.clone();
                if self.queue.contains(&number) || self.delivered.contains(&number) {
                    next.sessions.settle_reconcile_probe(fx.id(number), ReconcileOutcome::Accepted).unwrap();
                } else {
                    next.sessions.finish_outgoing_return_to_draft(fx.id(number));
                }
                out.push((PairEvent::LookedUp(number), true, next));
            }
            let due = rec.retry_at_ms.map(|wait| wait.due_ms());
            if let Some(due) = due.filter(|due| self.now_ms < *due && *due < u64::MAX) {
                out.push((PairEvent::BackoffOver, true, Self { now_ms: due, ..self.clone() }));
            }
        }
        let steps = self.plan();
        if !steps.is_empty() {
            let mut next = self.clone();
            next.begins(&steps, fx);
            out.push((PairEvent::Pump, true, next));
        }
        (0..self.jobs.len()).for_each(|index| self.the_answer(index, fx, &mut out));
        let turned = if self.queue_full { Some(self.clone()) } else { self.troubled() };
        if let Some(mut next) = turned {
            next.queue_full = !self.queue_full;
            next.sessions.wake_outgoing_backoff_if(true);
            out.push((PairEvent::QueueFull(next.queue_full), self.queue_full, next));
        }
        let mut next = self.clone();
        next.seq += 1;
        if !self.engine_runs {
            (next.engine, next.engine_runs) = (self.engine + 1, true);
            let snapshot = nothing_said(next.generation(), EventSeq::new(next.seq));
            next.sessions.note_engines(next.generation(), None);
            next.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot }).unwrap();
            out.push((PairEvent::EngineStarts, true, next));
            return Ok(out);
        }
        if let Some(number) = self.queue.first().filter(|queued| !snapshot.engines.is_left(fx.id(**queued))) {
            next.queue.remove(0);
            next.delivered.insert(*number);
            let live = LiveEvent {
                generation: self.generation(),
                seq: EventSeq::new(next.seq),
                event: started(fx.id(*number)),
            };
            next.sessions.apply_live_event(fx.session_id.clone(), live);
            out.push((PairEvent::Delivered(*number), true, next));
        }
        if let Some(mut next) = self.troubled() {
            next.engine_runs = false;
            next.sessions.engine_lost(self.generation());
            out.push((PairEvent::EngineLost, false, next));
        }
        Ok(out)
    }

    fn check(&self, fx: &Fixture) -> Result<(), String> {
        if self.overtook {
            return Err(String::from("E: the later one went before the earlier one, which was still to go"));
        }
        for (number, said) in self.sent().zip(SAID) {
            let is_there = self.queue.contains(&number) || self.is_delivered(number);
            let is_there = is_there || number == 3 && self.queue.contains(&1) && self.record(fx, 1).is_some();
            let is_in_the_draft = self.is_to_be_sent(said);
            if self.record(fx, number).is_none() && !is_there && !is_in_the_draft {
                return Err(format!("I2: {number} is nowhere"));
            }
            if self.is_delivered(number) && is_in_the_draft {
                return Err(format!("I2: {number} arrived and is there to be sent again"));
            }
        }
        if self.delivered.contains(&1) && self.delivered.contains(&3) {
            return Err(String::from("I1: the first one is carried out twice"));
        }
        // Whoever is not going out by itself holds nobody up.
        let waits = |rec: &OutgoingRecord| rec.active_step.is_some() || rec.retry_at_ms.is_some();
        let is_out_of_the_way = |rec: &OutgoingRecord| {
            // Nothing goes to the chat before an engine let go of what the user took back.
            matches!(rec.place, OutgoingPlace::There { .. } | OutgoingPlace::Unknown { .. })
                && !rec.is_being_taken_back()
        };
        let [earlier, later] = self.in_their_order();
        let is_free_to_go = self.engine_runs
            && self.record(fx, earlier).is_none_or(is_out_of_the_way)
            && self.record(fx, later).is_some_and(|rec| rec.place.is_here() && !waits(rec));
        let later = fx.id(later);
        let begins = |step: &OutgoingStep| match step {
            // Nothing goes to the chat before that.
            OutgoingStep::TakeOut { .. } => true,
            OutgoingStep::DropLocal { .. } | OutgoingStep::ResetToHere { .. } => false,
            step => id_of(step) == later,
        };
        if is_free_to_go && !self.plan().iter().any(begins) {
            return Err(String::from("E: the later one waits for an earlier one that goes nowhere by itself"));
        }
        Ok(())
    }

    fn is_ended(&self, fx: &Fixture) -> bool {
        let is_somewhere = |(number, said): (u8, &str)| {
            self.record(fx, number).is_none() && self.is_delivered(number) != self.is_to_be_sent(said)
        };
        self.record(fx, 1).is_none() && self.queue.is_empty() && self.numbers.into_iter().zip(SAID).all(is_somewhere)
    }
}

/// How many walk at the same time, and how many states they share out at once.
const WALKERS: usize = 4;
const SHARE: usize = 1_024;
/// There are fewer states than this. One more is a walk that does not end.
const MOST: usize = 600_000;

struct Found<W: Walked> {
    event: W::Event,
    is_recovery: bool,
    is_ended: bool,
    key: W::Key,
    /// Unless that state was seen before.
    world: Option<W>,
    violation: Option<String>,
}

fn look_around<W: Walked>(
    world: &W,
    known: &HashMap<W::Key, usize>,
    fx: &Fixture,
    cache: &mut DiskCache,
) -> Result<Vec<Found<W>>, String> {
    let found = |(event, is_recovery, world): (W::Event, bool, W)| {
        let (key, violation, is_ended) = (world.key(fx), world.check(fx).err(), world.is_ended(fx));
        let world = (!known.contains_key(&key)).then_some(world);
        Found { event, is_recovery, is_ended, key, violation, world }
    };
    Ok(world.follows(fx, cache)?.into_iter().map(found).collect())
}

/// [`look_around`] from each of `batch`, in its order.
fn look_around_each<W: Walked>(
    batch: &[(usize, usize, W)],
    known: &HashMap<W::Key, usize>,
    fx: &Fixture,
    caches: &mut [DiskCache],
) -> Vec<Result<Vec<Found<W>>, String>> {
    let share = batch.len().div_ceil(caches.len());
    thread::scope(|scope| {
        let walkers: Vec<_> = batch
            .chunks(share)
            .zip(caches)
            .map(|(part, cache)| {
                scope.spawn(move || {
                    part.iter().map(|(.., world)| look_around(world, known, fx, cache)).collect::<Vec<_>>()
                })
            })
            .collect();
        walkers.into_iter().flat_map(|walker| walker.join().unwrap()).collect()
    })
}

/// Walks from `root` over every state there is. How many those are and how far the last one is, or the first way that
/// leads to something that must not be.
fn walk<W: Walked>(fx: &Fixture, root: impl FnOnce(&mut DiskCache) -> W) -> Result<(usize, usize), String> {
    let mut caches = vec![DiskCache::new(); WALKERS];
    let root = root(&mut caches[0]);
    root.check(fx)?;
    let mut known: HashMap<W::Key, usize> = HashMap::from([(root.key(fx), 0)]);
    let mut can_end = vec![root.is_ended(fx)];
    let mut led_here_by: Vec<Vec<usize>> = vec![Vec::new()];
    let mut parents: Vec<Option<(usize, W::Event)>> = vec![None];
    let way = |parents: &[Option<(usize, W::Event)>], mut to: usize| {
        let mut steps = Vec::new();
        while let Some((before, event)) = parents[to] {
            steps.push(format!("{event:?}"));
            to = before;
        }
        steps.reverse();
        steps.join(" -> ")
    };
    let (mut depth, mut open) = (0, vec![(0, 0, root)]);
    while !open.is_empty() {
        let batch: Vec<_> = open.drain(..open.len().min(SHARE)).collect();
        for ((from, far, _), found) in batch.iter().zip(look_around_each(&batch, &known, fx, &mut caches)) {
            let found = found.map_err(|wrong| format!("[{}] {wrong}", way(&parents, *from)))?;
            for Found { event, is_recovery, is_ended, key, world, violation } in found {
                if let Some(wrong) = violation {
                    return Err(format!("[{} -> {event:?}] {wrong} {key:?}", way(&parents, *from)));
                }
                let next = can_end.len();
                let to = *known.entry(key).or_insert(next);
                if to == next
                    && let Some(world) = world
                {
                    can_end.push(is_ended);
                    led_here_by.push(Vec::new());
                    parents.push(Some((*from, event)));
                    open.push((to, far + 1, world));
                    depth = depth.max(far + 1);
                }
                if is_recovery {
                    led_here_by[to].push(*from);
                }
            }
        }
        if can_end.len() > MOST {
            return Err(format!("it stopped at {} states with {} still to look at", can_end.len(), open.len()));
        }
    }
    let mut ended: Vec<usize> = (0..can_end.len()).filter(|state| can_end[*state]).collect();
    while let Some(to) = ended.pop() {
        for from in std::mem::take(&mut led_here_by[to]) {
            if !std::mem::replace(&mut can_end[from], true) {
                ended.push(from);
            }
        }
    }
    match can_end.iter().position(|can_end| !can_end) {
        Some(stuck) => {
            let key = known.iter().find(|(_, state)| **state == stuck).map(|(key, _)| format!("{key:?}"));
            Err(format!("I5: it never ends: [{}] {}", way(&parents, stuck), key.unwrap_or_default()))
        }
        None => Ok((can_end.len(), depth)),
    }
}

/// Walks from `root`, which has at least `most` states behind it.
fn walks(what: &str, most: usize, root: impl FnOnce(&Fixture, &mut DiskCache) -> World) {
    let fx = Fixture::new();
    let seen = walk(&fx, |cache| root(&fx, cache));
    eprintln!("[outgoing_model] {what}: states and depth: {seen:?}");
    assert!(seen.as_ref().is_ok_and(|(states, _)| *states > most), "{seen:?}");
}

#[test]
fn whatever_happens_to_a_message_it_is_carried_out_once_or_there_to_be_sent() {
    walks("as it is", 45_000, |fx, cache| World::initial(0, TROUBLES, fx, cache));
}

/// The same message, however often it is pressed, is taken by the engine once: also where nobody can tell that it has it,
/// because a look-up says nothing or because the request arrives after its answer was given up. The disk and the queue of
/// steps are walked above.
#[test]
fn a_plain_message_that_is_sent_again_is_accepted_once_whatever_is_heard_of_it() {
    walks("unheard", 45_000, |fx, cache| World {
        can_be_unheard: true,
        can_be_full: false,
        ..World::initial(0, TROUBLES, fx, cache)
    });
}

/// One the user changed as it came back is another one, and goes out for what the first did not say.
#[test]
fn a_message_that_was_changed_is_carried_out_once_or_there_to_be_sent() {
    walks("changed", 25_000, |fx, cache| World::initial(1, TROUBLES - 1, fx, cache));
}

/// [`a_message_that_was_changed_is_carried_out_once_or_there_to_be_sent`] with all that can go wrong, but for the disk and
/// the queue of steps, where the first arrived and nobody heard of that.
fn arrived_unheard(fx: &Fixture, cache: &mut DiskCache, is_there: &[Event]) -> World {
    let way = [Event::Press, Event::Pump, Event::Pump].iter().chain(is_there).chain(&[Event::SendLost]);
    let world = World { can_be_full: false, ..World::initial(1, TROUBLES, fx, cache) };
    along(world, way, fx, cache)
}

/// `world` after what happens on this `way`.
fn along<'a>(world: World, way: impl Iterator<Item = &'a Event>, fx: &Fixture, cache: &mut DiskCache) -> World {
    way.fold(world, |world, event| {
        let mut next = world.follows(fx, cache).unwrap().into_iter();
        next.find(|(of, ..)| of == event).unwrap_or_else(|| panic!("no {event:?}")).2
    })
}

/// In the run after, the engine that outlived the one before has the message. A folder is taken back, so that engine ends
/// and the message is here again: it goes out once the user sends it, and not because "now" was pressed in the run before.
#[test]
fn a_message_found_in_another_run_does_not_go_on_by_itself_when_its_engine_ends() {
    let (fx, mut cache) = (Fixture::new(), DiskCache::default());
    let mut world = arrived_unheard(&fx, &mut cache, &[Event::TakenIn, Event::EngineLost { keeps_queue: true }]);
    world.troubles = TROUBLES;
    let way = [
        Event::Press,
        Event::Wish(OutgoingWish::Now),
        Event::Restart,
        Event::EngineStarts,
        Event::Pump,
        Event::Asked { known: true },
        Event::FenceTakenBack,
        Event::EngineRetired,
        Event::Pump,
        Event::EngineStarts,
    ];
    let world = along(world, way.iter(), &fx, &mut cache);
    let next = world.follows(&fx, &mut cache).map(|next| next.len()).err();
    assert_eq!((next, world.record().map(OutgoingRecord::waits_for_user)), (None, Some(true)));
}

/// An engine is lost before it has the message, however far that had come. What the user sent once the page said that this
/// engine does not speak any more is for the next one, and goes there without another press. Every other one is in the
/// composer again, as that one is if the first engine that is started for it is lost as well, also where the user knew of
/// the loss before, and its window is told once.
#[test]
fn a_message_no_engine_has_goes_to_the_next_or_is_back_in_the_composer_after_a_loss() {
    use Event::{EngineLost, EngineStarts, Press, Pump, Saved, TakenIn, TurnedBack};
    let lost = EngineLost { keeps_queue: false };
    let ways: [&[Event]; 4] = [
        &[Press, lost],
        &[Press, Pump, lost, Saved(true)],
        &[Press, Pump, Saved(true), lost],
        &[Press, Pump, Saved(true), Pump, lost, TurnedBack],
    ];
    let is_back = |mut world: World, fx: &Fixture, way: &[Event]| {
        let told = world.sessions.take_returned_queued();
        let seen = (world.record().is_none(), world.drafts.open_intact, told);
        assert_eq!(seen, (true, true, vec![fx.key_for(1)]), "{way:?}");
    };
    for way in ways {
        let (fx, mut cache) = (Fixture::new(), DiskCache::default());
        let at_rest = World::initial(0, TROUBLES, &fx, &mut cache);
        let mut cut_off = at_rest.clone();
        is_back(along(at_rest, way.iter(), &fx, &mut cache), &fx, way);

        let snapshot = nothing_said(cut_off.generation(), EventSeq::new(cut_off.seq));
        cut_off.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot }).unwrap();
        cut_off.sessions.apply(Command::StreamDisconnected).unwrap();
        if way.len() == 2 {
            let known = [lost, Press, EngineStarts, lost];
            is_back(along(cut_off.clone(), known.iter(), &fx, &mut cache), &fx, &known);
        }
        let mut goes_on = along(cut_off, way.iter(), &fx, &mut cache);
        let seen = goes_on.record().map(|rec| (rec.place, rec.waits_for_user()));
        assert_eq!(seen, Some((OutgoingPlace::Here { prior_engine: None }, false)), "{way:?}");
        is_back(along(goes_on.clone(), [EngineStarts, lost].iter(), &fx, &mut cache), &fx, way);
        // It was sent for this engine.
        goes_on.rests = false;
        let arrives = [EngineStarts, Pump, Saved(true), Pump, TakenIn];
        assert_eq!(along(goes_on, arrives.iter(), &fx, &mut cache).queue, 1, "{way:?}");
    }
}

#[test]
fn a_message_that_was_changed_is_carried_out_once_where_the_first_arrived_unheard() {
    walks("arrived unheard", 40_000, |fx, cache| arrived_unheard(fx, cache, &[Event::TakenIn]));
}

#[test]
fn a_message_that_was_changed_is_carried_out_once_where_the_first_outlived_its_engine() {
    let is_there = [Event::TakenIn, Event::EngineLost { keeps_queue: true }];
    walks("outlived its engine", 40_000, |fx, cache| arrived_unheard(fx, cache, &is_there));
}

#[test]
fn two_messages_of_one_chat_go_in_their_order_and_none_waits_for_one_that_stays() {
    let fx = Fixture::new();
    for may_start in [true, false] {
        let seen = walk(&fx, |_| Pair::initial(may_start, &fx));
        eprintln!("[outgoing_model] states and depth of two: {may_start}: {seen:?}");
        assert!(seen.is_ok(), "{seen:?}");
    }
}

/// What is wrong with any world on this `way` from `world`, by its first words, or how much of the way is left where
/// nothing of the kind can happen any more.
fn goes_wrong(world: World, way: &[Event], fx: &Fixture, cache: &mut DiskCache) -> Result<usize, String> {
    let (mut open, mut left) = (vec![(way, world)], way.len());
    while let Some((way, world)) = open.pop() {
        left = left.min(way.len());
        let next = world.check(fx).and_then(|()| world.follows(fx, cache));
        let next = next.map_err(|wrong| wrong.chars().take(60).collect::<String>())?;
        let Some((event, rest)) = way.split_first() else { continue };
        open.extend(next.into_iter().filter(|(of, ..)| of == event).map(|(_, _, next)| (rest, next)));
    }
    Ok(left)
}

/// The first message is with an engine the host replaced before that let go of it, and the user sent a later one that was
/// made of it. An engine that was replaced is gone as one that was lost is: the next one is asked to let go of the first
/// before the later one goes out, also when that one is lost before, and whatever becomes of the later one then.
#[test]
fn an_engine_that_was_replaced_is_gone_as_one_that_was_lost_is() {
    use Event::*;

    let (fx, mut cache) = (Fixture::new(), DiskCache::default());
    let mut unheard = arrived_unheard(&fx, &mut cache, &[TakenIn]);
    unheard.troubles = 4;
    let is_unheard = [TakenOut { worked: false, ok: false }, BackoffOver];
    let is_replaced = [&[PressChanged, Pump, FenceTakenBack, EngineRetired][..], &is_unheard, &[EngineStarts]].concat();
    let goes_out = [Pump, TakenOut { worked: true, ok: true }, Pump, Pump];
    let is_lost = [EngineLost { keeps_queue: false }, GoesOn, EngineStarts];
    let is_removed =
        [SendLost, Wish(OutgoingWish::Drop), Pump, Withdrawn { worked: true, ok: true }, Pump, Asked { known: true }];
    let ways = [
        [&is_replaced[..], &is_lost, &goes_out, &[TakenIn, SendLost, Enqueued]].concat(),
        [&is_replaced[..], &goes_out, &is_removed].concat(),
        [&is_replaced[..], &goes_out, &[SendLost, LookedUp, Press, Pump, Pump, TakenIn]].concat(),
    ];
    let wrong = ways.map(|way| goes_wrong(unheard.clone(), &way, &fx, &mut cache));
    assert_eq!(wrong, [const { Ok(0) }; 3]);
}

/// Orders that only a walk with a fourth trouble comes upon, each followed through everything its events can lead to.
/// The engine that let go of the first message takes the later one in, which only the queue says in the next run: the
/// first is none any more then. And what was written for one engine is no answer to what is to be written for the next.
#[test]
fn what_takes_a_fourth_trouble_to_meet_is_carried_out_once_too() {
    use Event::*;

    let (fx, mut cache) = (Fixture::new(), DiskCache::default());
    let mut unheard = arrived_unheard(&fx, &mut cache, &[TakenIn]);
    unheard.troubles = 4;
    let is_let_go = [Pump, TakenOut { worked: true, ok: true }];
    let is_unheard = [TakenOut { worked: false, ok: false }, BackoffOver, EngineStarts];
    let first_is_let_go = [
        PressChanged,
        Pump,
        Wish(OutgoingWish::Now),
        TakenOut { worked: true, ok: true },
        Pump,
        Pump,
        TakenIn,
        Restart,
        EngineStarts,
        Enqueued,
    ];
    let mut writes_late = vec![Press, Pump, Saved(true), Pump, SendLost, PressChanged];
    writes_late.extend(is_let_go);
    writes_late.extend([Pump, Saved(true), Pump, SendLost, LookedUp, Press, Pump, OtherAccount, Press, EngineStarts]);
    writes_late.extend(is_let_go);
    writes_late.extend([Pump, Saved(true)]);
    let is_answer = [&writes_late[..], &[Pump, TakenIn]].concat();
    writes_late.extend([Saved(true), Pump, TakenIn]);
    // The later one is over with its engine, and the first is a draft in the tier the later one was sent in.
    let mut both_come_back = vec![PressChanged, Pump, Wish(OutgoingWish::BackToDraft), Enqueued];
    both_come_back.push(EngineLost { keeps_queue: false });
    both_come_back.extend(is_unheard.into_iter().chain(is_let_go).chain([Restart]));
    // The user takes the later one back and removes what is a draft again then, while no engine let go of the first.
    let mut first_is_removed = vec![PressChanged, Pump, FenceTakenBack, EngineRetired];
    first_is_removed.extend([Wish(OutgoingWish::BackToDraft), Wish(OutgoingWish::Drop), Restart, EngineStarts]);
    first_is_removed.extend(is_let_go);
    // The same where the queue has it still, and the later one comes back with the engine.
    let mut removed_is_queued = vec![PressChanged, Pump, EngineLost { keeps_queue: true }];
    removed_is_queued.extend([Wish(OutgoingWish::Drop), Restart, EngineStarts]);
    removed_is_queued.extend(is_let_go);
    // Nobody knows whether the removed one is with the engine that is gone. It is asked for however often the later one
    // is taken back and sent.
    let outlived = arrived_unheard(&fx, &mut cache, &[TakenIn, EngineLost { keeps_queue: true }]);
    let mut is_asked_for = vec![PressChanged, Wish(OutgoingWish::BackToDraft), Wish(OutgoingWish::Drop), Press];
    is_asked_for.extend([Wish(OutgoingWish::BackToDraft), Press, EngineStarts]);
    is_asked_for.extend(is_let_go.into_iter().chain([Pump]));
    // The first was with an engine that was lost, which is no word about where the later one is.
    let mut later_is_there = vec![PressChanged, Pump, FenceTakenBack, EngineLost { keeps_queue: false }, GoesOn];
    later_is_there.extend(is_unheard.into_iter().chain(is_let_go));
    later_is_there.extend([Pump, Pump, TakenIn, SendLost, Enqueued]);
    let ways = [
        (World { troubles: 4, ..outlived }, is_asked_for),
        (unheard.clone(), later_is_there),
        (unheard.clone(), removed_is_queued),
        (unheard.clone(), first_is_let_go.to_vec()),
        (unheard.clone(), both_come_back),
        (unheard, first_is_removed),
        (World::initial(1, 3, &fx, &mut cache), writes_late),
        (World::initial(1, 3, &fx, &mut cache), is_answer),
    ];
    let wrong = ways.map(|(world, way)| goes_wrong(world, &way, &fx, &mut cache));
    // On the last way the write for the engine before ends nothing, and the later one does not go out.
    assert_eq!(wrong, [Ok(0), Ok(0), Ok(0), Ok(0), Ok(0), Ok(0), Ok(0), Ok(2)]);
}
