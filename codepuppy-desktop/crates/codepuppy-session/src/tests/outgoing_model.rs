//! Exhaustive breadth-first model proof of [`crate::outgoing`] over a multi-engine stand-in (Unit 1, Rule 5).
//!
//! Walks breadth-first through every order of events (press, answer ok/lost/refused, engine
//! enqueue/deliver/cancel events, fence taken back once and twice, engine gone, queue full,
//! disk full and back, window closed and opened, restart = `UnsentTexts::encode/decode`, and
//! the user's three wishes `Drop`, `BackToDraft`, `Now`), checking all five invariants after
//! EVERY transition over the pure production state machine with zero test switches in product code.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::thread;

use codepuppy_contracts::entities::{
    CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{ChangeSide, CommentedLine, DefiniteSendError, PromptAdmission, PromptDelivery};

use super::{ambiguous, definite, dir};
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::outgoing::{
    ActiveStep, EnginePresence, LiveEngine, OutgoingPlace, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe,
    plan_outgoing_steps,
};
use crate::prompt::PromptOrigin;
use crate::service::{PromptReceipt, SessionService};
use crate::timeline::{EventSeq, LiveEvent, MessageRole, TimelineEvent};
use crate::{AttachmentRef, Command, ControlFailure, DraftKey, ReconcileOutcome, SubmissionState, UnsentTexts};

const MAX_GENS: usize = 4;
const PDF_URL: &str = "file:///Users/a/project/report.pdf";
const MSG_TEXT: &str = "check report";

/// What every state is built and compared with, made once.
struct Fixture {
    msg_id: MessageId,
    item_id: InboxItemId,
    session_id: SessionId,
    some_session: Option<SessionId>,
    workspace_id: WorkspaceId,
    directory: CanonicalDirectory,
    model: EngineModelRef,
    variant: ReasoningVariantId,
    pdf: AttachmentRef,
    pdf_digest: Sha256Digest,
    queued_prompt: QueuedPrompt,
    probe_key_98: DraftKey,
    probe_key_99: DraftKey,
}

impl Fixture {
    fn new() -> Self {
        let msg_id = MessageId::new("msg_000000000001").unwrap();
        let item_id = InboxItemId::new(msg_id.as_str()).unwrap();
        let session_id = SessionId::new("ses_1").unwrap();
        let workspace_id = WorkspaceId::new("ws_1").unwrap();
        let mk_key = |w| DraftKey {
            window: WindowId::new(w),
            workspace: workspace_id.clone(),
            session: Some(session_id.clone()),
        };
        Self {
            queued_prompt: QueuedPrompt {
                id: item_id.clone(),
                text: String::from(MSG_TEXT),
                delivery: PromptDelivery::Queue,
            },
            probe_key_98: mk_key(98),
            probe_key_99: mk_key(99),
            some_session: Some(session_id.clone()),
            msg_id,
            item_id,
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
        }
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
            && draft.revisions.get(PDF_URL) == Some(&self.pdf_digest)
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct StandInEngine {
    started: bool,
    running: bool,
    fence_taken_back: bool,
    in_inbox: bool,
    delivered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct RecordDigest {
    place: OutgoingPlace,
    wish: OutgoingWish,
    from_restart: bool,
    saved_for: Option<EngineGeneration>,
    disk_dirty: bool,
    retried: bool,
    active_step: Option<ActiveStep>,
    backing_off: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DiskDigest {
    has_intact_draft: bool,
    has_any_text: bool,
    outgoing: Option<(OutgoingPlace, OutgoingWish, bool)>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct StateKey {
    pressed: bool,
    restarted: bool,
    drop_wished: bool,
    window_open: bool,
    open_window_id: u64,
    queue_full: bool,
    job_in_flight: bool,
    disk_full: bool,
    active_gen: Option<u8>,
    max_gen: u8,
    revocations: u8,
    engines: [StandInEngine; MAX_GENS],
    record: Option<RecordDigest>,
    drafts: DraftFlags,
    has_unconfirmed_sub: bool,
    timeline_delivered: bool,
    timeline_queued: bool,
    retiring_fences_mask: u8,
    disk: DiskDigest,
}

#[derive(Clone)]
struct World {
    sessions: SessionService,
    open_window: u64,
    window_open: bool,
    pressed: bool,
    restarted: bool,
    drop_wished: bool,
    queue_full: bool,
    job_in_flight: bool,
    disk_full: bool,
    disk_doc: Arc<UnsentTexts>,
    disk_digest: DiskDigest,
    drafts: DraftFlags,
    now_ms: u64,
    seq: u64,
    active_gen: Option<u8>,
    max_gen: u8,
    revocations: u8,
    engines: [StandInEngine; MAX_GENS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Press,
    Pump,
    FinishSave,
    FinishSendAdmitted,
    FinishSendLostAdmitted,
    FinishSendLostAbsent,
    FinishSendRefused,
    EngineEnqueue(u8),
    EngineDeliver(u8),
    EngineCancel(u8),
    FinishWithdraw { generation: u8, worked: bool, ok: bool },
    FinishAsk { generation: u8, known: bool },
    TakeFenceBack,
    EngineGone(u8),
    QueueFull,
    QueueBack,
    DiskFull,
    DiskBack,
    WindowClose,
    WindowOpen,
    Restart,
    Wish(OutgoingWish),
    AdvanceBackoff,
    ReconcileUnknown,
}

impl Event {
    /// Whether this event represents normal progress / recovery once transient faults stop (used for I5 liveness).
    fn is_recovery_progress_from(self, world: &World, fx: &Fixture) -> bool {
        let target_dead = |g: u8| !world.engines[(g - 1) as usize].running;
        match self {
            Self::Press
            | Self::Pump
            | Self::FinishSave
            | Self::FinishSendAdmitted
            | Self::EngineEnqueue(_)
            | Self::EngineDeliver(_)
            | Self::EngineCancel(_)
            | Self::FinishWithdraw { worked: true, ok: true, .. }
            | Self::FinishAsk { known: true, .. }
            | Self::QueueBack
            | Self::DiskBack
            | Self::WindowOpen
            | Self::AdvanceBackoff
            | Self::ReconcileUnknown => true,
            Self::FinishSendLostAbsent => world
                .sessions
                .snapshot()
                .outgoing
                .get(&fx.msg_id)
                .and_then(|r| r.active_step)
                .is_some_and(|s| matches!(s, ActiveStep::Send { engine } if target_dead(engine.get() as u8))),
            Self::FinishWithdraw { generation, worked: true, ok: false }
            | Self::FinishAsk { generation, known: false } => target_dead(generation),
            _ => false,
        }
    }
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
    let decoded = UnsentTexts::decode(&unsent.encode());
    let outgoing = decoded.outgoing.get(&fx.msg_id).map(|p| {
        let intact = p.confirmed.text == MSG_TEXT
            && p.confirmed.attachments.len() == 1
            && p.confirmed.model.as_ref() == Some(&fx.model)
            && p.submission.tier == Some(PermissionTier::Ask);
        (p.place, p.wish, intact)
    });
    let mut probe_svc = SessionService::new();
    probe_svc.apply(Command::UnsentRead { texts: decoded.clone() }).unwrap();
    probe_svc.apply(Command::ChatShown { key: fx.probe_key_99.clone() }).unwrap();
    let has_intact_draft = fx.draft_matches_intact(&probe_svc, &fx.probe_key_99);
    let has_any_text = decoded.of(Some(&fx.session_id)).is_some();
    let digest = DiskDigest { has_intact_draft, has_any_text, outgoing };
    let arc = Arc::new(decoded);
    alike.push((unsent.clone(), Arc::clone(&arc), digest));
    (arc, digest)
}

fn describe_key(key: &StateKey) -> String {
    format!(
        "place={:?}, wish={:?}, step={:?}, engines={:?}, win_open={}, q_full={}, d_full={}, restarted={}",
        key.record.as_ref().map(|r| r.place),
        key.record.as_ref().map(|r| r.wish),
        key.record.as_ref().and_then(|r| r.active_step),
        key.engines.map(|e| (e.running, e.fence_taken_back, e.in_inbox, e.delivered)),
        key.window_open,
        key.queue_full,
        key.disk_full,
        key.restarted,
    )
}

impl World {
    fn initial(fx: &Fixture, cache: &mut DiskCache) -> Self {
        let mut sessions = SessionService::new();
        let open_window = 1;
        let key = fx.key_for(open_window);
        sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
        sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
        sessions.apply(Command::SelectTier { key: key.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions
            .apply(Command::SetDraftModel {
                key: key.clone(),
                model: Some(fx.model.clone()),
                variant: Some(fx.variant.clone()),
            })
            .unwrap();
        sessions.apply(Command::EditDraft { key: key.clone(), text: String::from(MSG_TEXT) }).unwrap();
        sessions
            .apply(Command::AttachToDraft {
                key: key.clone(),
                attachment: fx.pdf.clone(),
                content: Some(fx.pdf_digest.clone()),
            })
            .unwrap();
        sessions.comment(&key, sample_comment_line(), String::from("verify edge case"));

        let mut engines = [StandInEngine::default(); MAX_GENS];
        engines[0] = StandInEngine { started: true, running: true, ..StandInEngine::default() };

        let (disk_doc, disk_digest) = encode_and_digest(&sessions.snapshot().unsent, fx, cache);
        let mut world = Self {
            sessions,
            open_window,
            window_open: true,
            pressed: false,
            restarted: false,
            drop_wished: false,
            queue_full: false,
            job_in_flight: false,
            disk_full: false,
            disk_doc,
            disk_digest,
            drafts: DraftFlags::default(),
            now_ms: 0,
            seq: 1,
            active_gen: Some(1),
            max_gen: 1,
            revocations: 0,
            engines,
        };
        world.refresh_drafts(fx);
        world
    }

    fn refresh_drafts(&mut self, fx: &Fixture) {
        if self.window_open {
            let key = fx.key_for(self.open_window);
            let open_intact = fx.draft_matches_intact(&self.sessions, &key);
            let open_any = self.sessions.snapshot().drafts.get(&key).is_some_and(|d| !d.is_blank())
                || !self.sessions.snapshot().comments_of(&key).is_empty();
            self.drafts = DraftFlags { open_intact, open_any, parked_intact: false, parked_any: false };
        } else {
            let has_closed_entry = self.sessions.snapshot().closed_chat_drafts.contains_key(&fx.some_session);
            let has_unsent_entry = self.sessions.snapshot().unsent.of(Some(&fx.session_id)).is_some();
            if !has_closed_entry && !has_unsent_entry {
                self.drafts = DraftFlags::default();
                return;
            }
            let mut probe_svc = self.sessions.clone();
            probe_svc.apply(Command::ChatShown { key: fx.probe_key_98.clone() }).unwrap();
            let parked_intact = fx.draft_matches_intact(&probe_svc, &fx.probe_key_98);
            let parked_any = has_closed_entry
                || probe_svc.snapshot().drafts.get(&fx.probe_key_98).is_some_and(|d| !d.is_blank())
                || !probe_svc.snapshot().comments_of(&fx.probe_key_98).is_empty();
            self.drafts = DraftFlags { open_intact: false, open_any: false, parked_intact, parked_any };
        }
    }

    fn commit_disk(&mut self, fx: &Fixture, cache: &mut DiskCache) {
        if self.sessions.snapshot().unsent != *self.disk_doc {
            let (doc, digest) = encode_and_digest(&self.sessions.snapshot().unsent, fx, cache);
            self.disk_doc = doc;
            self.disk_digest = digest;
        }
    }

    fn flush_disk_if_able(&mut self, fx: &Fixture, cache: &mut DiskCache) {
        self.sessions.snapshot.sync_outgoing_to_unsent();
        if !self.disk_full {
            self.commit_disk(fx, cache);
        }
    }

    fn timeline_delivered(&self, fx: &Fixture) -> bool {
        self.sessions.snapshot().timeline(&fx.session_id).is_some_and(|t| t.message(&fx.msg_id).is_some())
    }

    fn timeline_queued(&self, fx: &Fixture) -> bool {
        self.sessions
            .snapshot()
            .timeline(&fx.session_id)
            .is_some_and(|t| t.dock().queue().iter().any(|q| q.id == fx.item_id))
    }

    fn any_engine_delivered(&self) -> bool {
        self.engines.iter().any(|e| e.delivered)
    }

    fn state_key(&self, fx: &Fixture) -> StateKey {
        let snap = self.sessions.snapshot();
        let record = snap.outgoing.get(&fx.msg_id).map(|r| RecordDigest {
            place: r.place,
            wish: r.wish,
            from_restart: r.from_restart,
            saved_for: r.saved_for,
            disk_dirty: r.disk_dirty,
            retried: r.failures > 0,
            active_step: r.active_step,
            backing_off: r.retry_at_ms.is_some_and(|w| self.now_ms < w.due_ms()),
        });
        let has_unconfirmed_sub =
            snap.submissions.get(&fx.msg_id).is_some_and(|s| matches!(s.state, SubmissionState::Unconfirmed { .. }));
        let retiring_fences_mask = snap.retiring_fences.iter().fold(0u8, |m, g| m | (1u8 << (g.get() - 1)));
        StateKey {
            pressed: self.pressed,
            restarted: self.restarted,
            drop_wished: self.drop_wished,
            window_open: self.window_open,
            open_window_id: self.open_window,
            queue_full: self.queue_full,
            job_in_flight: self.job_in_flight,
            disk_full: self.disk_full,
            active_gen: self.active_gen,
            max_gen: self.max_gen,
            revocations: self.revocations,
            engines: self.engines,
            record,
            drafts: self.drafts,
            has_unconfirmed_sub,
            timeline_delivered: self.timeline_delivered(fx),
            timeline_queued: self.timeline_queued(fx),
            retiring_fences_mask,
            disk: self.disk_digest,
        }
    }

    fn live_engine(&self) -> Option<LiveEngine> {
        let g = self.active_gen?;
        let slot = self.engines[(g - 1) as usize];
        slot.running.then(|| LiveEngine {
            generation: EngineGeneration::new(u64::from(g)),
            fence_taken_back: slot.fence_taken_back,
        })
    }

    fn presence_of(&self, generation: EngineGeneration) -> EnginePresence {
        let idx = (generation.get() as usize).wrapping_sub(1);
        let Some(slot) = self.engines.get(idx) else { return EnginePresence::Gone };
        if slot.running {
            EnginePresence::Running { fence_taken_back: slot.fence_taken_back }
        } else {
            EnginePresence::Gone
        }
    }

    fn next_seq(&mut self) -> EventSeq {
        self.seq += 1;
        EventSeq::new(self.seq)
    }

    fn sync_timeline_generation(&mut self, g: u8, fx: &Fixture) {
        let seq = self.next_seq();
        let snapshot = crate::timeline::HistorySnapshot {
            generation: EngineGeneration::new(u64::from(g)),
            seq,
            messages: Vec::new(),
            execution: crate::timeline::HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        let _ = self.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot });
    }

    fn start_or_advance_engine(&mut self, fx: &Fixture) -> bool {
        if let Some(cur) = self.active_gen {
            let slot = self.engines[(cur - 1) as usize];
            if slot.running && !slot.fence_taken_back {
                return false;
            }
        }
        if let Some((idx, _)) = self
            .engines
            .iter()
            .enumerate()
            .take(usize::from(self.max_gen))
            .find(|(_, e)| e.running && !e.fence_taken_back)
        {
            let g = (idx + 1) as u8;
            self.active_gen = Some(g);
            self.sync_timeline_generation(g, fx);
            return true;
        }
        if usize::from(self.max_gen) < MAX_GENS {
            self.max_gen += 1;
            let idx = usize::from(self.max_gen - 1);
            self.engines[idx] = StandInEngine { started: true, running: true, ..StandInEngine::default() };
            self.active_gen = Some(self.max_gen);
            self.sync_timeline_generation(self.max_gen, fx);
            return true;
        }
        false
    }

    /// Checks whether this world is a valid terminal "ended" state for I5 liveness.
    fn is_ended(&self, fx: &Fixture) -> bool {
        if !self.pressed {
            return true;
        }
        if !self.sessions.snapshot().outgoing.is_empty() {
            return false;
        }
        if self.engines.iter().any(|e| e.fence_taken_back && e.in_inbox) {
            return false;
        }
        if self.drop_wished {
            return !self.engines.iter().any(|e| e.in_inbox) && !self.drafts.open_any && !self.drafts.parked_any;
        }
        if self.any_engine_delivered() || self.timeline_delivered(fx) {
            return !self.drafts.open_any && !self.drafts.parked_any;
        }
        let in_draft = if self.window_open { self.drafts.open_intact } else { self.drafts.parked_intact };
        in_draft && !self.engines.iter().any(|e| e.in_inbox)
    }

    /// Checks safety invariants I1..I4 on this world; returns `Err(description)` on the first violation.
    fn check_safety(&self, action: impl fmt::Display, fx: &Fixture) -> Result<(), String> {
        let holders = self.engines.iter().filter(|e| e.in_inbox || e.delivered).count();
        if holders > 1 {
            return Err(format!("I1 (two engines have it) after {action}: engines={:?}", self.engines));
        }
        if !self.pressed {
            return Ok(());
        }
        let delivered = self.any_engine_delivered() || self.timeline_delivered(fx);
        if delivered && (self.drafts.open_any || self.drafts.parked_any) {
            return Err(format!(
                "I2/F581 (delivered message still present in open or parked draft) after {action}: open={}, parked={}",
                self.drafts.open_any, self.drafts.parked_any
            ));
        }
        if !self.drop_wished {
            let snap = self.sessions.snapshot();
            let rec = snap.outgoing.get(&fx.msg_id);
            let intact_draft = self.drafts.open_intact || self.drafts.parked_intact;
            if rec.is_none() && !delivered && !intact_draft {
                let key = fx.key_for(self.open_window);
                return Err(format!(
                    "I2 (message is nowhere or lost attachment/comment/model/tier) after {action}: open_any={}, parked_any={}, restarted={}, draft={:?}, comments={}, tier={:?}",
                    self.drafts.open_any,
                    self.drafts.parked_any,
                    self.restarted,
                    snap.drafts.get(&key),
                    snap.comments_of(&key).len(),
                    snap.tier(&key),
                ));
            }
            let left_for_engine = rec.is_some_and(|r| {
                matches!(r.active_step, Some(ActiveStep::Send { .. }))
                    || matches!(
                        r.place,
                        OutgoingPlace::Going { .. } | OutgoingPlace::There { .. } | OutgoingPlace::Leaving { .. }
                    )
            });
            if left_for_engine && !delivered {
                let disk = self.disk_digest;
                let on_disk_intact = disk.outgoing.is_some_and(|(_, _, intact)| intact) || disk.has_intact_draft;
                if !on_disk_intact {
                    return Err(format!(
                        "Rule 1 / I2 (not intact on disk while in flight/queued on engine) after {action}: disk={disk:?}, rec={:?}",
                        rec.map(|r| (r.place, r.active_step))
                    ));
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
    fn successors(&self, fx: &Fixture, cache: &mut DiskCache) -> Result<Vec<(Event, Self)>, String> {
        let mut out = Vec::new();
        let rec = self.sessions.snapshot().outgoing.get(&fx.msg_id).cloned();

        // 1. Press (initial press, or user retry from `Unknown` / returned draft when window is open).
        let can_press = self.window_open
            && !self.drop_wished
            && !self.any_engine_delivered()
            && !self.timeline_delivered(fx)
            && self.drafts.open_intact
            && rec.as_ref().is_none_or(|r| r.is_in_draft() && r.active_step.is_none());
        if can_press {
            let mut next = self.clone();
            let ids = SequentialIdMint::default();
            let key = fx.key_for(next.open_window);
            let prepared = next
                .sessions
                .prepare_prompt_submission(&key, fx.directory.clone(), PromptOrigin::Composer, &ids)
                .unwrap();
            assert_eq!(prepared.submission().message_id, fx.msg_id, "message identity must stay constant");
            next.pressed = true;
            next.flush_disk_if_able(fx, cache);
            next.refresh_drafts(fx);
            out.push((Event::Press, next));
        }

        // 2. Driver pump (`plan_outgoing_steps`).
        if let Some(ref r) = rec
            && r.active_step.is_none()
            && r.retry_at_ms.is_none_or(|w| self.now_ms >= w.due_ms())
        {
            let cur = self.live_engine();
            let presence = |g| self.presence_of(g);
            let blocked = |_: &MessageId, _: &_| false;
            let steps = {
                let snap = self.sessions.snapshot();
                let world = OutgoingWorld {
                    now_ms: self.now_ms,
                    current_engine: cur,
                    retiring_fences: &snap.retiring_fences,
                    engine_of: &presence,
                    blocked_by_call: &blocked,
                };
                plan_outgoing_steps(&snap.outgoing, &world)
            };
            if let Some(step) = steps.into_iter().next() {
                let mut next = self.clone();
                let mut touched_drafts = false;
                match &step {
                    OutgoingStep::Send { engine, .. } => {
                        if next.drop_wished {
                            return Err(format!("I3 (Send emitted after Drop wish): {step:?}"));
                        }
                        let slot = next.engines[(engine.get() as usize) - 1];
                        if slot.fence_taken_back || next.sessions.snapshot().retiring_fences.contains(engine) {
                            return Err(format!("I4 (Send emitted to engine with taken-back fence): {step:?}"));
                        }
                        next.sessions.begin_outgoing_step(&step);
                        if next.queue_full {
                            next.sessions.outgoing_step_not_begun(&fx.msg_id, next.now_ms);
                        } else {
                            next.job_in_flight = true;
                        }
                        touched_drafts = true;
                    }
                    OutgoingStep::Save { .. } | OutgoingStep::Withdraw { .. } | OutgoingStep::Ask { .. } => {
                        next.sessions.begin_outgoing_step(&step);
                        if next.queue_full {
                            next.sessions.outgoing_step_not_begun(&fx.msg_id, next.now_ms);
                        } else {
                            next.job_in_flight = true;
                        }
                    }
                    OutgoingStep::PrepareEngine { .. } => {
                        next.start_or_advance_engine(fx);
                    }
                    OutgoingStep::DropLocal { .. }
                    | OutgoingStep::ReturnToDraft { .. }
                    | OutgoingStep::ResetToHere { .. } => {
                        next.sessions.begin_outgoing_step(&step);
                        next.flush_disk_if_able(fx, cache);
                        touched_drafts = true;
                    }
                }
                if touched_drafts {
                    next.refresh_drafts(fx);
                }
                if next.state_key(fx) != self.state_key(fx) {
                    out.push((Event::Pump, next));
                }
            }
        }

        // 3. Active step completions (`Save`, `Send`, `Withdraw`, `Ask`).
        if let Some(ref r) = rec
            && self.job_in_flight
        {
            match r.active_step {
                Some(ActiveStep::Save { for_engine }) => {
                    let mut next = self.clone();
                    next.job_in_flight = false;
                    let saved = !next.disk_full;
                    next.sessions.snapshot.sync_outgoing_to_unsent();
                    if saved {
                        next.commit_disk(fx, cache);
                    }
                    next.sessions.settle_outgoing_save(&fx.msg_id, for_engine, saved, next.now_ms);
                    next.sessions.snapshot.sync_outgoing_to_unsent();
                    out.push((Event::FinishSave, next));
                }
                Some(ActiveStep::Send { engine }) => {
                    let g = engine.get() as u8;
                    let idx = (g - 1) as usize;
                    let slot = self.engines[idx];
                    let already_on_engine = r.is_unclear && (slot.in_inbox || slot.delivered);

                    // 3a. Admitted (or found_before_send if already on engine).
                    if slot.running {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        if !already_on_engine && !slot.delivered {
                            next.engines[idx].in_inbox = true;
                        }
                        let receipt = if already_on_engine {
                            PromptReceipt {
                                probed: Some(ReconcileOutcome::Accepted),
                                found_before_send: true,
                                ..PromptReceipt::unanswered()
                            }
                        } else {
                            PromptReceipt::from(PromptAdmission::Admitted)
                        };
                        next.sessions.settle_prompt_submission(&fx.msg_id, receipt).unwrap();
                        next.sessions.snapshot.sync_outgoing_to_unsent();
                        next.refresh_drafts(fx);
                        out.push((Event::FinishSendAdmitted, next));
                    }
                    // 3b. Answer lost AFTER engine admitted it into its inbox (`Unconfirmed`).
                    if slot.running && !already_on_engine && !slot.delivered {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        next.engines[idx].in_inbox = true;
                        let receipt = PromptReceipt {
                            probed: Some(ReconcileOutcome::StillUnknown),
                            ..PromptReceipt::from(ambiguous(AmbiguousCause::Timeout))
                        };
                        next.sessions.settle_prompt_submission(&fx.msg_id, receipt).unwrap();
                        next.flush_disk_if_able(fx, cache);
                        next.refresh_drafts(fx);
                        out.push((Event::FinishSendLostAdmitted, next));
                    }
                    // 3c. Answer lost BEFORE reaching engine (`Unconfirmed`).
                    if !already_on_engine {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        let receipt = PromptReceipt {
                            probed: Some(ReconcileOutcome::StillUnknown),
                            ..PromptReceipt::from(ambiguous(AmbiguousCause::Transport))
                        };
                        next.sessions.settle_prompt_submission(&fx.msg_id, receipt).unwrap();
                        next.flush_disk_if_able(fx, cache);
                        next.refresh_drafts(fx);
                        out.push((Event::FinishSendLostAbsent, next));
                    }
                    // 3d. Definite refusal (`Rejected`).
                    if !already_on_engine && !slot.in_inbox && !slot.delivered {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        let receipt = PromptReceipt::from(definite(DefiniteSendError::InvalidRequest));
                        next.sessions.settle_prompt_submission(&fx.msg_id, receipt).unwrap();
                        next.flush_disk_if_able(fx, cache);
                        next.refresh_drafts(fx);
                        out.push((Event::FinishSendRefused, next));
                    }
                    // 3e. SSE `InboxEnqueued` arrives BEFORE HTTP `Send` returns!
                    if !already_on_engine && slot.running && !slot.in_inbox && !slot.delivered {
                        let mut next = self.clone();
                        next.engines[idx].in_inbox = true;
                        let seq = next.next_seq();
                        next.sessions.apply_live_event(
                            fx.session_id.clone(),
                            LiveEvent {
                                generation: engine,
                                seq,
                                event: TimelineEvent::Inbox(InboxEvent::Enqueued { item: fx.queued_prompt.clone() }),
                            },
                        );
                        next.job_in_flight = next
                            .sessions
                            .snapshot()
                            .outgoing
                            .get(&fx.msg_id)
                            .is_some_and(|rec| rec.active_step.is_some());
                        next.sessions.snapshot.sync_outgoing_to_unsent();
                        next.refresh_drafts(fx);
                        out.push((Event::EngineEnqueue(g), next));
                    }
                }
                Some(ActiveStep::Withdraw { engine }) => {
                    let g = engine.get() as u8;
                    let idx = (g - 1) as usize;
                    for (worked, ok) in [(true, true), (true, false), (false, false)] {
                        if !worked && !self.engines[idx].in_inbox {
                            continue;
                        }
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        if worked {
                            next.engines[idx].in_inbox = false;
                        }
                        let res = if ok { Ok(()) } else { Err(ControlFailure::Unconfirmed) };
                        next.sessions.settle_outgoing_withdraw(&fx.msg_id, engine, res);
                        next.sessions.snapshot.sync_outgoing_to_unsent();
                        out.push((Event::FinishWithdraw { generation: g, worked, ok }, next));
                    }
                }
                Some(ActiveStep::Ask { engine }) => {
                    let g = engine.get() as u8;
                    let idx = (g - 1) as usize;
                    for known in [true, false] {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        let slot = next.engines[idx];
                        let probe = if !known || !slot.running {
                            QueuedProbe::StillUnknown
                        } else if slot.delivered {
                            QueuedProbe::Delivered
                        } else if slot.in_inbox {
                            QueuedProbe::StillQueued
                        } else {
                            QueuedProbe::Absent
                        };
                        let revoked =
                            slot.fence_taken_back || next.sessions.snapshot().retiring_fences.contains(&engine);
                        next.sessions.settle_outgoing_ask(&fx.msg_id, engine, probe, revoked, next.now_ms);
                        next.flush_disk_if_able(fx, cache);
                        next.refresh_drafts(fx);
                        out.push((Event::FinishAsk { generation: g, known }, next));
                    }
                }
                None => {}
            }
        }

        // 4. Engine SSE events (`Enqueued`, `Delivered`, `Cancelled`).
        let timeline_queued = self.timeline_queued(fx);
        for g in 1..=(self.max_gen) {
            let idx = (g - 1) as usize;
            let engine = EngineGeneration::new(u64::from(g));
            if !self.engines[idx].running {
                continue;
            }
            if self.engines[idx].in_inbox && !timeline_queued {
                let mut next = self.clone();
                let seq = next.next_seq();
                next.sessions.apply_live_event(
                    fx.session_id.clone(),
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::Inbox(InboxEvent::Enqueued { item: fx.queued_prompt.clone() }),
                    },
                );
                next.sessions.snapshot.sync_outgoing_to_unsent();
                next.refresh_drafts(fx);
                out.push((Event::EngineEnqueue(g), next));
            }
            if self.engines[idx].in_inbox {
                let mut next = self.clone();
                next.engines[idx].in_inbox = false;
                next.engines[idx].delivered = true;
                let seq = next.next_seq();
                next.sessions.apply_live_event(
                    fx.session_id.clone(),
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::MessageStarted {
                            message_id: fx.msg_id.clone(),
                            role: MessageRole::User,
                            turn_id: None,
                        },
                    },
                );
                next.flush_disk_if_able(fx, cache);
                next.refresh_drafts(fx);
                out.push((Event::EngineDeliver(g), next));
            }
            if !self.engines[idx].in_inbox && timeline_queued {
                let mut next = self.clone();
                let seq = next.next_seq();
                next.sessions.apply_live_event(
                    fx.session_id.clone(),
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::Inbox(InboxEvent::Cancelled { id: fx.item_id.clone() }),
                    },
                );
                next.sessions.snapshot.sync_outgoing_to_unsent();
                next.refresh_drafts(fx);
                out.push((Event::EngineCancel(g), next));
            }
        }

        // 5. Fence taken back (once and twice!).
        if self.pressed
            && self.revocations < 2
            && let Some(cur) = self.active_gen
        {
            let idx = (cur - 1) as usize;
            if self.engines[idx].running && !self.engines[idx].fence_taken_back {
                let mut next = self.clone();
                next.engines[idx].fence_taken_back = true;
                next.revocations += 1;
                next.sessions.note_retiring_fence(EngineGeneration::new(u64::from(cur)), true);
                out.push((Event::TakeFenceBack, next));
            }
        }

        // 6. Engine gone (crash or retirement exit).
        if self.pressed {
            for g in 1..=(self.max_gen) {
                let idx = (g - 1) as usize;
                let can_stop = self.engines[idx].running
                    && (self.engines[idx].fence_taken_back
                        || usize::from(self.max_gen) + usize::from(2 - self.revocations) < MAX_GENS);
                if can_stop {
                    let mut next = self.clone();
                    next.engines[idx].running = false;
                    next.engines[idx].in_inbox = false;
                    if next.active_gen == Some(g) {
                        next.active_gen = None;
                    }
                    out.push((Event::EngineGone(g), next));
                }
            }
        }

        // 7. Queue full / back, Disk full / back, Window close / open.
        if self.pressed && rec.is_some() {
            if !self.queue_full {
                let mut next = self.clone();
                next.queue_full = true;
                out.push((Event::QueueFull, next));
            } else {
                let mut next = self.clone();
                next.queue_full = false;
                next.sessions.wake_outgoing_backoff_if(true);
                out.push((Event::QueueBack, next));
            }
            if !self.disk_full {
                let mut next = self.clone();
                next.disk_full = true;
                out.push((Event::DiskFull, next));
            } else {
                let mut next = self.clone();
                next.disk_full = false;
                next.sessions.wake_outgoing_backoff();
                next.flush_disk_if_able(fx, cache);
                out.push((Event::DiskBack, next));
            }
        }

        if self.pressed {
            if self.window_open {
                let mut next = self.clone();
                let win = WindowId::new(next.open_window);
                next.sessions.apply(Command::WindowClosed { window: win }).unwrap();
                next.window_open = false;
                next.flush_disk_if_able(fx, cache);
                next.refresh_drafts(fx);
                out.push((Event::WindowClose, next));
            } else {
                let mut next = self.clone();
                next.open_window += 1;
                next.window_open = true;
                let key = fx.key_for(next.open_window);
                next.sessions.apply(Command::ChatShown { key }).unwrap();
                next.flush_disk_if_able(fx, cache);
                next.refresh_drafts(fx);
                out.push((Event::WindowOpen, next));
            }
        }

        // 8. Restart = `UnsentTexts::decode(&disk_bytes)` (once per trace).
        let can_restart = self.pressed && !self.restarted && !self.disk_full && !self.any_engine_delivered();
        if can_restart {
            let mut next = self.clone();
            let decoded = (*next.disk_doc).clone();
            let mut fresh = SessionService::new();
            for (i, slot) in next.engines.iter().enumerate() {
                if slot.fence_taken_back {
                    fresh.note_retiring_fence(EngineGeneration::new((i + 1) as u64), true);
                }
            }
            fresh.apply(Command::UnsentRead { texts: decoded }).unwrap();
            next.open_window += 1;
            if next.window_open {
                let key = fx.key_for(next.open_window);
                fresh.apply(Command::ChatShown { key }).unwrap();
            }
            next.sessions = fresh;
            if let Some(g) = next.active_gen {
                next.sync_timeline_generation(g, fx);
            }
            next.restarted = true;
            next.queue_full = false;
            next.job_in_flight = false;
            next.refresh_drafts(fx);
            out.push((Event::Restart, next));
        }

        // 9. User's three wishes (`Drop`, `BackToDraft`, `Now`) when a window is open.
        if self.window_open
            && let Some(ref r) = rec
            && r.wish == OutgoingWish::None
        {
            for wish in [OutgoingWish::Drop, OutgoingWish::BackToDraft, OutgoingWish::Now] {
                if wish == OutgoingWish::Now && r.is_in_draft() {
                    continue;
                }
                let mut next = self.clone();
                next.sessions.set_outgoing_wish(&fx.msg_id, wish);
                if wish == OutgoingWish::Drop {
                    next.drop_wished = true;
                }
                next.flush_disk_if_able(fx, cache);
                next.refresh_drafts(fx);
                out.push((Event::Wish(wish), next));
            }
        }

        // 10. Advance backoff timer when sleeping on retry.
        if let Some(due) = rec.as_ref().and_then(|r| r.retry_at_ms).map(|w| w.due_ms()).filter(|&due| self.now_ms < due)
        {
            let mut next = self.clone();
            next.now_ms = due;
            out.push((Event::AdvanceBackoff, next));
        }

        // 11. User manual reconcile on `Unknown { engine, .. }`.
        if let Some(OutgoingPlace::Unknown { engine, .. }) = rec
            .as_ref()
            .filter(|r| {
                !r.from_restart && r.active_step.is_none() && matches!(r.wish, OutgoingWish::None | OutgoingWish::Now)
            })
            .map(|r| r.place)
        {
            let idx = (engine.get() as usize) - 1;
            let mut next = self.clone();
            if self.engines[idx].running && (next.engines[idx].in_inbox || next.engines[idx].delivered) {
                let _ = next.sessions.settle_reconcile_probe(&fx.msg_id, ReconcileOutcome::Accepted);
                if next.engines[idx].delivered {
                    next.sessions.settle_outgoing_delivered(&fx.msg_id);
                }
            } else {
                next.sessions.finish_outgoing_return_to_draft(&fx.msg_id);
            }
            next.flush_disk_if_able(fx, cache);
            next.refresh_drafts(fx);
            out.push((Event::ReconcileUnknown, next));
        }

        Ok(out)
    }
}

struct BfsOutcome {
    states_walked: usize,
    max_depth: usize,
    failure: Option<String>,
}

fn recovery_priority(ev: Event) -> Option<u8> {
    match ev {
        Event::DiskBack => Some(0),
        Event::QueueBack => Some(1),
        Event::AdvanceBackoff => Some(2),
        Event::FinishSave => Some(3),
        Event::FinishSendAdmitted => Some(4),
        Event::FinishWithdraw { worked: true, .. } => Some(5),
        Event::FinishAsk { .. } => Some(6),
        Event::FinishSendLostAbsent => Some(7),
        Event::Pump => Some(8),
        Event::EngineDeliver(_) => Some(9),
        Event::EngineCancel(_) => Some(10),
        Event::ReconcileUnknown => Some(11),
        Event::WindowOpen => Some(12),
        _ => None,
    }
}

fn reaches_end_under_recovery(start: &World, fx: &Fixture, cache: &mut DiskCache) -> bool {
    let mut cur = start.clone();
    let mut visited = BTreeSet::new();
    for _ in 0..40 {
        if cur.is_ended(fx) {
            return true;
        }
        if !visited.insert(cur.state_key(fx)) {
            return false;
        }
        let Ok(nexts) = cur.successors(fx, cache) else { return false };
        let best = nexts
            .into_iter()
            .filter(|(ev, _)| ev.is_recovery_progress_from(&cur, fx))
            .filter_map(|(ev, nw)| Some((recovery_priority(ev)?, nw)))
            .min_by_key(|(prio, _)| *prio);
        let Some((_, next_world)) = best else { return false };
        cur = next_world;
    }
    cur.is_ended(fx)
}

/// How many walk at the same time, and how many states they share out at once.
const WALKERS: usize = 4;
const SHARE: usize = 1_024;

/// What follows one state, as the walker that looked found it.
struct Found {
    event: Event,
    is_recovery: bool,
    is_ended: bool,
    key: StateKey,
    world: World,
    violation: Option<String>,
}

fn look_around(world: &World, fx: &Fixture, cache: &mut DiskCache) -> Result<Vec<Found>, String> {
    let found = |(event, next): (Event, World)| Found {
        event,
        is_recovery: event.is_recovery_progress_from(world, fx),
        is_ended: next.is_ended(fx),
        key: next.state_key(fx),
        violation: next.check_safety(format_args!("{event:?}"), fx).err(),
        world: next,
    };
    Ok(world.successors(fx, cache)?.into_iter().map(found).collect())
}

/// [`look_around`] from each of `batch`, in its order.
fn look_around_each(
    batch: &[(usize, usize)],
    worlds: &[World],
    fx: &Fixture,
    caches: &mut [DiskCache],
) -> Vec<Result<Vec<Found>, String>> {
    let share = batch.len().div_ceil(caches.len());
    thread::scope(|scope| {
        let walkers: Vec<_> = batch
            .chunks(share)
            .zip(caches)
            .map(|(part, cache)| {
                scope.spawn(move || part.iter().map(|(id, _)| look_around(&worlds[*id], fx, cache)).collect::<Vec<_>>())
            })
            .collect();
        walkers.into_iter().flat_map(|walker| walker.join().unwrap()).collect()
    })
}

/// Marks in `can_end` whatever a recovery leads from to one of `ended`.
fn leads_to(mut ended: Vec<usize>, reverse_recovery_edges: &[Vec<usize>], can_end: &mut [bool]) {
    while let Some(target) = ended.pop() {
        for &before in &reverse_recovery_edges[target] {
            if !std::mem::replace(&mut can_end[before], true) {
                ended.push(before);
            }
        }
    }
}

fn run_bfs(max_states: usize) -> BfsOutcome {
    let fx = Fixture::new();
    let mut caches = vec![DiskCache::new(); WALKERS];
    let root = World::initial(&fx, &mut caches[0]);
    if let Err(err) = root.check_safety("initial", &fx) {
        return BfsOutcome { states_walked: 1, max_depth: 0, failure: Some(err) };
    }

    let root_key = root.state_key(&fx);
    let mut index_of: HashMap<StateKey, usize> = HashMap::with_capacity(max_states + 64);
    index_of.insert(root_key, 0);

    let mut ended_flags: Vec<bool> = Vec::with_capacity(max_states + 64);
    ended_flags.push(root.is_ended(&fx));
    let mut reverse_recovery_edges: Vec<Vec<usize>> = vec![Vec::new()];
    let mut keys: Vec<StateKey> = vec![root_key];
    let mut worlds: Vec<World> = vec![root];
    let mut parents: Vec<Option<(usize, Event)>> = vec![None];
    let trace_of = |parents: &[Option<(usize, Event)>], mut cur: usize| -> String {
        let mut steps = Vec::new();
        while let Some((p, ev)) = parents[cur] {
            steps.push(format!("{ev:?}"));
            cur = p;
        }
        steps.reverse();
        steps.join(" -> ")
    };
    let describe = |id: usize, keys: &[StateKey]| -> String {
        if id == 0 { String::from("initial") } else { describe_key(&keys[id]) }
    };
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
    queue.push_back((0, 0));
    let mut max_depth = 0;

    while ended_flags.len() < max_states && !queue.is_empty() {
        let batch: Vec<(usize, usize)> = queue.drain(..queue.len().min(SHARE)).collect();
        let around = look_around_each(&batch, &worlds, &fx, &mut caches);
        for ((u, depth), nexts) in batch.into_iter().zip(around) {
            if ended_flags.len() >= max_states {
                break;
            }
            max_depth = max_depth.max(depth);
            let nexts = match nexts {
                Ok(list) => list,
                Err(violation) => {
                    return BfsOutcome {
                        states_walked: ended_flags.len(),
                        max_depth,
                        failure: Some(format!("[{}] {} -> {violation}", trace_of(&parents, u), describe(u, &keys))),
                    };
                }
            };
            for Found { event: ev, is_recovery, is_ended, key, world, violation } in nexts {
                if let Some(violation) = violation {
                    return BfsOutcome {
                        states_walked: ended_flags.len(),
                        max_depth: max_depth.max(depth + 1),
                        failure: Some(format!(
                            "[{}] {} -> {ev:?}: {violation}",
                            trace_of(&parents, u),
                            describe(u, &keys)
                        )),
                    };
                }
                let v = if let Some(&existing) = index_of.get(&key) {
                    existing
                } else {
                    let id = ended_flags.len();
                    index_of.insert(key, id);
                    ended_flags.push(is_ended);
                    reverse_recovery_edges.push(Vec::new());
                    parents.push(Some((u, ev)));
                    keys.push(key);
                    worlds.push(world);
                    queue.push_back((id, depth + 1));
                    id
                };
                if is_recovery {
                    reverse_recovery_edges[v].push(u);
                }
            }
        }
    }

    let mut can_end = ended_flags.clone();
    let ended = (0..can_end.len()).filter(|id| can_end[*id]).collect();
    leads_to(ended, &reverse_recovery_edges, &mut can_end);
    // From those nobody looked around at, and those that lead only to them, each walks on by itself.
    let open: Vec<usize> = (0..can_end.len()).filter(|id| !can_end[*id]).collect();
    let share = open.len().div_ceil(WALKERS).max(1);
    let ended = thread::scope(|scope| {
        let walkers: Vec<_> = open
            .chunks(share)
            .zip(&mut caches)
            .map(|(part, cache)| {
                let (worlds, fx) = (&worlds, &fx);
                let ends = move |id: &&usize| reaches_end_under_recovery(&worlds[**id], fx, cache);
                scope.spawn(move || part.iter().filter(ends).copied().collect::<Vec<_>>())
            })
            .collect();
        walkers.into_iter().flat_map(|walker| walker.join().unwrap()).collect::<Vec<_>>()
    });
    ended.iter().for_each(|id| can_end[*id] = true);
    leads_to(ended, &reverse_recovery_edges, &mut can_end);
    if let Some((stuck_id, _)) = can_end.iter().enumerate().find(|(_, ok)| !**ok) {
        return BfsOutcome {
            states_walked: ended_flags.len(),
            max_depth,
            failure: Some(format!(
                "I5 (state never ends when events come again): [{}] {}",
                trace_of(&parents, stuck_id),
                describe(stuck_id, &keys)
            )),
        };
    }

    BfsOutcome { states_walked: ended_flags.len(), max_depth, failure: None }
}

#[test]
fn bfs_model_proves_all_five_invariants_across_two_engines_restarts_revocations_and_wishes() {
    let outcome = run_bfs(45_000);
    eprintln!("[outgoing_model] states_walked={}, max_depth={}", outcome.states_walked, outcome.max_depth);
    assert_eq!(outcome.failure, None, "BFS model found violation: {:?}", outcome.failure);
    assert!(outcome.states_walked >= 45_000, "BFS model must walk all 45,000 states: {}", outcome.states_walked);
    assert_eq!(outcome.max_depth, 9, "BFS model must reach depth 9");
}
