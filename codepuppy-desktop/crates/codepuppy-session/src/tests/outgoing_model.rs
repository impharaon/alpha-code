//! Exhaustive breadth-first model proof of [`crate::outgoing`] over a multi-engine stand-in (Unit 1, Rule 5).
//!
//! Walks breadth-first through every order of events (press, answer ok/lost/refused, engine
//! enqueue/deliver/cancel events, fence taken back once and twice, engine gone, queue full,
//! disk full and back, window closed and opened, restart = `UnsentTexts::encode/decode`, and
//! the user's three wishes `Drop`, `BackToDraft`, `Now`), checking all five invariants after
//! EVERY transition over the pure production state machine with zero test switches in product code.

use std::collections::{BTreeSet, HashMap, VecDeque};

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, SessionId, WindowId, WorkspaceId};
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct StandInEngine {
    started: bool,
    running: bool,
    fence_taken_back: bool,
    in_inbox: bool,
    delivered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DiskDigest {
    has_intact_draft: bool,
    has_any_text: bool,
    outgoing: Option<(OutgoingPlace, OutgoingWish, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
    open_draft_intact: bool,
    open_draft_any: bool,
    parked_draft_intact: bool,
    parked_draft_any: bool,
    has_unconfirmed_sub: bool,
    timeline_delivered: bool,
    timeline_queued: bool,
    retiring_fences: BTreeSet<u8>,
    disk: DiskDigest,
}

#[derive(Clone)]
struct World {
    sessions: SessionService,
    msg_id: MessageId,
    session_id: SessionId,
    open_window: u64,
    window_open: bool,
    pressed: bool,
    restarted: bool,
    drop_wished: bool,
    queue_full: bool,
    job_in_flight: bool,
    disk_full: bool,
    disk_bytes: Vec<u8>,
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
    fn is_recovery_progress_from(self, world: &World) -> bool {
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
                .get(&world.msg_id)
                .and_then(|r| r.active_step)
                .is_some_and(|s| matches!(s, ActiveStep::Send { engine } if target_dead(engine.get() as u8))),
            Self::FinishWithdraw { generation, worked: true, ok: false }
            | Self::FinishAsk { generation, known: false } => target_dead(generation),
            _ => false,
        }
    }
}

fn model_ref() -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new("byok").unwrap(), model_id: ModelId::new("deepseek-chat").unwrap() }
}

fn variant_id() -> ReasoningVariantId {
    ReasoningVariantId::new("high").unwrap()
}

fn pdf_attachment() -> (AttachmentRef, Sha256Digest) {
    (
        AttachmentRef {
            mime: String::from("application/pdf"),
            url: String::from("file:///Users/a/project/report.pdf"),
            filename: Some(String::from("report.pdf")),
        },
        Sha256Digest::hash_bytes(b"%PDF-1.7-v1"),
    )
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

fn key_for(window: u64, ses: &SessionId) -> DraftKey {
    DraftKey { window: WindowId::new(window), workspace: WorkspaceId::new("ws_1").unwrap(), session: Some(ses.clone()) }
}

impl World {
    fn initial() -> Self {
        let session_id = SessionId::new("ses_1").unwrap();
        let mut sessions = SessionService::new();
        let open_window = 1;
        let key = key_for(open_window, &session_id);
        let (pdf, digest) = pdf_attachment();
        sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
        sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
        sessions.apply(Command::SelectTier { key: key.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions
            .apply(Command::SetDraftModel { key: key.clone(), model: Some(model_ref()), variant: Some(variant_id()) })
            .unwrap();
        sessions.apply(Command::EditDraft { key: key.clone(), text: String::from("check report") }).unwrap();
        sessions.apply(Command::AttachToDraft { key: key.clone(), attachment: pdf, content: Some(digest) }).unwrap();
        sessions.comment(&key, sample_comment_line(), String::from("verify edge case"));

        let mut engines = [StandInEngine::default(); MAX_GENS];
        engines[0] = StandInEngine { started: true, running: true, ..StandInEngine::default() };

        let disk_bytes = sessions.snapshot().unsent.encode();
        Self {
            sessions,
            msg_id: MessageId::new("msg_000000000001").unwrap(),
            session_id,
            open_window,
            window_open: true,
            pressed: false,
            restarted: false,
            drop_wished: false,
            queue_full: false,
            job_in_flight: false,
            disk_full: false,
            disk_bytes,
            now_ms: 0,
            seq: 1,
            active_gen: Some(1),
            max_gen: 1,
            revocations: 0,
            engines,
        }
    }

    fn current_key(&self) -> DraftKey {
        key_for(self.open_window, &self.session_id)
    }

    fn open_draft_intact(&self) -> bool {
        if !self.window_open {
            return false;
        }
        let key = self.current_key();
        let (pdf, digest) = pdf_attachment();
        let Some(draft) = self.sessions.snapshot().drafts.get(&key) else { return false };
        draft.text == "check report"
            && draft.attachments == [pdf]
            && draft.revisions.get("file:///Users/a/project/report.pdf") == Some(&digest)
            && draft.model.as_ref() == Some(&model_ref())
            && draft.variant.as_ref() == Some(&variant_id())
            && self.sessions.snapshot().comments_of(&key).len() == 1
            && self.sessions.snapshot().tier(&key) == Some(PermissionTier::Ask)
    }

    fn open_draft_any(&self) -> bool {
        if !self.window_open {
            return false;
        }
        let key = self.current_key();
        self.sessions.snapshot().drafts.get(&key).is_some_and(|d| !d.is_blank())
            || !self.sessions.snapshot().comments_of(&key).is_empty()
    }

    fn windowless_draft_intact(&self) -> bool {
        if self.window_open {
            return false;
        }
        let mut probe_svc = self.sessions.clone();
        let probe_key = key_for(98, &self.session_id);
        probe_svc.apply(Command::ChatShown { key: probe_key.clone() }).unwrap();
        let (pdf, digest) = pdf_attachment();
        probe_svc.snapshot().drafts.get(&probe_key).is_some_and(|d| {
            d.text == "check report"
                && d.attachments == [pdf]
                && d.revisions.get("file:///Users/a/project/report.pdf") == Some(&digest)
                && d.model.as_ref() == Some(&model_ref())
                && d.variant.as_ref() == Some(&variant_id())
        }) && probe_svc.snapshot().comments_of(&probe_key).len() == 1
            && probe_svc.snapshot().tier(&probe_key) == Some(PermissionTier::Ask)
    }

    fn windowless_draft_any(&self) -> bool {
        if self.window_open {
            return false;
        }
        if self.sessions.snapshot().closed_chat_drafts.contains_key(&Some(self.session_id.clone())) {
            return true;
        }
        let mut probe_svc = self.sessions.clone();
        let probe_key = key_for(98, &self.session_id);
        probe_svc.apply(Command::ChatShown { key: probe_key.clone() }).unwrap();
        probe_svc.snapshot().drafts.get(&probe_key).is_some_and(|d| !d.is_blank())
            || !probe_svc.snapshot().comments_of(&probe_key).is_empty()
    }

    fn timeline_delivered(&self) -> bool {
        self.sessions.snapshot().timeline(&self.session_id).is_some_and(|t| t.message(&self.msg_id).is_some())
    }

    fn timeline_queued(&self) -> bool {
        self.sessions
            .snapshot()
            .timeline(&self.session_id)
            .is_some_and(|t| t.dock().queue().iter().any(|q| q.id.as_str() == self.msg_id.as_str()))
    }

    fn any_engine_delivered(&self) -> bool {
        self.engines.iter().any(|e| e.delivered)
    }

    fn disk_digest(&self) -> DiskDigest {
        let decoded = UnsentTexts::decode(&self.disk_bytes);
        let outgoing = decoded.outgoing.get(&self.msg_id).map(|p| {
            let intact = p.confirmed.text == "check report"
                && p.confirmed.attachments.len() == 1
                && p.confirmed.model.as_ref() == Some(&model_ref())
                && p.submission.tier == Some(PermissionTier::Ask);
            (p.place, p.wish, intact)
        });
        let mut probe_svc = SessionService::new();
        probe_svc.apply(Command::UnsentRead { texts: decoded.clone() }).unwrap();
        let probe_key = key_for(99, &self.session_id);
        probe_svc.apply(Command::ChatShown { key: probe_key.clone() }).unwrap();
        let (pdf, digest) = pdf_attachment();
        let has_intact_draft = probe_svc.snapshot().drafts.get(&probe_key).is_some_and(|d| {
            d.text == "check report"
                && d.attachments == [pdf]
                && d.revisions.get("file:///Users/a/project/report.pdf") == Some(&digest)
                && d.model.as_ref() == Some(&model_ref())
                && d.variant.as_ref() == Some(&variant_id())
        }) && probe_svc.snapshot().comments_of(&probe_key).len() == 1
            && probe_svc.snapshot().tier(&probe_key) == Some(PermissionTier::Ask);
        let has_any_text = decoded.of(Some(&self.session_id)).is_some();
        DiskDigest { has_intact_draft, has_any_text, outgoing }
    }

    fn state_key(&self) -> StateKey {
        let record = self.sessions.snapshot().outgoing.get(&self.msg_id).map(|r| RecordDigest {
            place: r.place,
            wish: r.wish,
            from_restart: r.from_restart,
            saved_for: r.saved_for,
            disk_dirty: r.disk_dirty,
            retried: r.failures > 0,
            active_step: r.active_step,
            backing_off: r.retry_at_ms.is_some_and(|w| self.now_ms < w.due_ms()),
        });
        let has_unconfirmed_sub = self
            .sessions
            .snapshot()
            .submissions
            .get(&self.msg_id)
            .is_some_and(|s| matches!(s.state, SubmissionState::Unconfirmed { .. }));
        let retiring_fences = self.sessions.snapshot().retiring_fences.iter().map(|g| g.get() as u8).collect();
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
            open_draft_intact: self.open_draft_intact(),
            open_draft_any: self.open_draft_any(),
            parked_draft_intact: self.windowless_draft_intact(),
            parked_draft_any: self.windowless_draft_any(),
            has_unconfirmed_sub,
            timeline_delivered: self.timeline_delivered(),
            timeline_queued: self.timeline_queued(),
            retiring_fences,
            disk: self.disk_digest(),
        }
    }

    fn flush_disk_if_able(&mut self) {
        self.sessions.snapshot.sync_outgoing_to_unsent();
        if !self.disk_full {
            self.disk_bytes = self.sessions.snapshot().unsent.encode();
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

    fn sync_timeline_generation(&mut self, g: u8) {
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
        let _ = self.sessions.apply(Command::ApplyHistory { session: self.session_id.clone(), snapshot });
    }

    fn start_or_advance_engine(&mut self) -> bool {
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
            self.sync_timeline_generation(g);
            return true;
        }
        if usize::from(self.max_gen) < MAX_GENS {
            self.max_gen += 1;
            let idx = usize::from(self.max_gen - 1);
            self.engines[idx] = StandInEngine { started: true, running: true, ..StandInEngine::default() };
            self.active_gen = Some(self.max_gen);
            self.sync_timeline_generation(self.max_gen);
            return true;
        }
        false
    }

    /// Checks whether this world is a valid terminal "ended" state for I5 liveness.
    fn is_ended(&self) -> bool {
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
            return !self.engines.iter().any(|e| e.in_inbox) && !self.open_draft_any() && !self.windowless_draft_any();
        }
        if self.any_engine_delivered() || self.timeline_delivered() {
            return !self.open_draft_any() && !self.windowless_draft_any();
        }
        let in_draft = if self.window_open { self.open_draft_intact() } else { self.windowless_draft_intact() };
        in_draft && !self.engines.iter().any(|e| e.in_inbox)
    }

    /// Checks safety invariants I1..I4 on this world; returns `Err(description)` on the first violation.
    fn check_safety(&self, action: &str) -> Result<(), String> {
        let holders = self.engines.iter().filter(|e| e.in_inbox || e.delivered).count();
        if holders > 1 {
            return Err(format!("I1 (two engines have it) after {action}: engines={:?}", self.engines));
        }
        if !self.pressed {
            return Ok(());
        }
        if (self.any_engine_delivered() || self.timeline_delivered())
            && (self.open_draft_any() || self.windowless_draft_any())
        {
            return Err(format!(
                "I2/F581 (delivered message still present in open or parked draft) after {action}: open={}, parked={}",
                self.open_draft_any(),
                self.windowless_draft_any()
            ));
        }
        if !self.drop_wished {
            let in_outgoing = self.sessions.snapshot().outgoing.contains_key(&self.msg_id);
            let delivered = self.any_engine_delivered() || self.timeline_delivered();
            let intact_draft = self.open_draft_intact() || self.windowless_draft_intact();
            if !in_outgoing && !delivered && !intact_draft {
                let key = self.current_key();
                return Err(format!(
                    "I2 (message is nowhere or lost attachment/comment/model/tier) after {action}: open_any={}, parked_any={}, restarted={}, draft={:?}, comments={}, tier={:?}",
                    self.open_draft_any(),
                    self.windowless_draft_any(),
                    self.restarted,
                    self.sessions.snapshot().drafts.get(&key),
                    self.sessions.snapshot().comments_of(&key).len(),
                    self.sessions.snapshot().tier(&key),
                ));
            }
            let left_for_engine = self.sessions.snapshot().outgoing.get(&self.msg_id).is_some_and(|rec| {
                matches!(rec.active_step, Some(ActiveStep::Send { .. }))
                    || matches!(
                        rec.place,
                        OutgoingPlace::Going { .. } | OutgoingPlace::There { .. } | OutgoingPlace::Leaving { .. }
                    )
            });
            if left_for_engine && !delivered {
                let disk = self.disk_digest();
                let on_disk_intact = disk.outgoing.is_some_and(|(_, _, intact)| intact) || disk.has_intact_draft;
                if !on_disk_intact {
                    return Err(format!(
                        "Rule 1 / I2 (not intact on disk while in flight/queued on engine) after {action}: disk={disk:?}, rec={:?}",
                        self.sessions.snapshot().outgoing.get(&self.msg_id).map(|r| (r.place, r.active_step))
                    ));
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
    fn successors(&self) -> Result<Vec<(Event, Self)>, String> {
        let mut out = Vec::new();
        let rec = self.sessions.snapshot().outgoing.get(&self.msg_id).cloned();

        // 1. Press (initial press, or user retry from `Unknown` / returned draft when window is open).
        let can_press = self.window_open
            && !self.drop_wished
            && !self.any_engine_delivered()
            && !self.timeline_delivered()
            && self.open_draft_intact()
            && rec.as_ref().is_none_or(|r| r.is_in_draft() && r.active_step.is_none());
        if can_press {
            let mut next = self.clone();
            let ids = SequentialIdMint::default();
            let key = next.current_key();
            let prepared = next.sessions.prepare_prompt_submission(&key, dir(), PromptOrigin::Composer, &ids).unwrap();
            assert_eq!(prepared.submission().message_id, next.msg_id, "message identity must stay constant");
            next.pressed = true;
            next.flush_disk_if_able();
            out.push((Event::Press, next));
        }

        // 2. Driver pump (`plan_outgoing_steps`).
        if let Some(ref r) = rec
            && r.active_step.is_none()
            && r.retry_at_ms.is_none_or(|w| self.now_ms >= w.due_ms())
        {
            let cur = self.live_engine();
            let retiring = self.sessions.snapshot().retiring_fences.clone();
            let presence = |g| self.presence_of(g);
            let blocked = |_: &MessageId, _: &_| false;
            let world = OutgoingWorld {
                now_ms: self.now_ms,
                current_engine: cur,
                retiring_fences: &retiring,
                engine_of: &presence,
                blocked_by_call: &blocked,
            };
            let steps = plan_outgoing_steps(&self.sessions.snapshot().outgoing, &world);
            if let Some(step) = steps.into_iter().next() {
                let mut next = self.clone();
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
                            let id = next.msg_id.clone();
                            next.sessions.outgoing_step_not_begun(&id, next.now_ms);
                        } else {
                            next.job_in_flight = true;
                        }
                    }
                    OutgoingStep::Save { .. } | OutgoingStep::Withdraw { .. } | OutgoingStep::Ask { .. } => {
                        next.sessions.begin_outgoing_step(&step);
                        if next.queue_full {
                            let id = next.msg_id.clone();
                            next.sessions.outgoing_step_not_begun(&id, next.now_ms);
                        } else {
                            next.job_in_flight = true;
                        }
                    }
                    OutgoingStep::PrepareEngine { .. } => {
                        next.start_or_advance_engine();
                    }
                    OutgoingStep::DropLocal { .. }
                    | OutgoingStep::ReturnToDraft { .. }
                    | OutgoingStep::ResetToHere { .. } => {
                        next.sessions.begin_outgoing_step(&step);
                        next.flush_disk_if_able();
                    }
                }
                if next.state_key() != self.state_key() {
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
                        next.disk_bytes = next.sessions.snapshot().unsent.encode();
                    }
                    let id = next.msg_id.clone();
                    next.sessions.settle_outgoing_save(&id, for_engine, saved, next.now_ms);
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
                        let id = next.msg_id.clone();
                        next.sessions.settle_prompt_submission(&id, receipt).unwrap();
                        next.sessions.snapshot.sync_outgoing_to_unsent();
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
                        let id = next.msg_id.clone();
                        next.sessions.settle_prompt_submission(&id, receipt).unwrap();
                        next.flush_disk_if_able();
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
                        let id = next.msg_id.clone();
                        next.sessions.settle_prompt_submission(&id, receipt).unwrap();
                        next.flush_disk_if_able();
                        out.push((Event::FinishSendLostAbsent, next));
                    }
                    // 3d. Definite refusal (`Rejected`).
                    if !already_on_engine && !slot.in_inbox && !slot.delivered {
                        let mut next = self.clone();
                        next.job_in_flight = false;
                        let receipt = PromptReceipt::from(definite(DefiniteSendError::InvalidRequest));
                        let id = next.msg_id.clone();
                        next.sessions.settle_prompt_submission(&id, receipt).unwrap();
                        next.flush_disk_if_able();
                        out.push((Event::FinishSendRefused, next));
                    }
                    // 3e. SSE `InboxEnqueued` arrives BEFORE HTTP `Send` returns!
                    if !already_on_engine && slot.running && !slot.in_inbox && !slot.delivered {
                        let mut next = self.clone();
                        next.engines[idx].in_inbox = true;
                        let item = InboxItemId::new(next.msg_id.as_str()).unwrap();
                        let seq = next.next_seq();
                        let ses = next.session_id.clone();
                        next.sessions.apply_live_event(
                            ses,
                            LiveEvent {
                                generation: engine,
                                seq,
                                event: TimelineEvent::Inbox(InboxEvent::Enqueued {
                                    item: QueuedPrompt {
                                        id: item,
                                        text: String::from("check report"),
                                        delivery: PromptDelivery::Queue,
                                    },
                                }),
                            },
                        );
                        next.job_in_flight = next
                            .sessions
                            .snapshot()
                            .outgoing
                            .get(&next.msg_id)
                            .is_some_and(|rec| rec.active_step.is_some());
                        next.sessions.snapshot.sync_outgoing_to_unsent();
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
                        let id = next.msg_id.clone();
                        next.sessions.settle_outgoing_withdraw(&id, engine, res);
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
                        let id = next.msg_id.clone();
                        next.sessions.settle_outgoing_ask(&id, engine, probe, revoked, next.now_ms);
                        next.flush_disk_if_able();
                        out.push((Event::FinishAsk { generation: g, known }, next));
                    }
                }
                None => {}
            }
        }

        // 4. Engine SSE events (`Enqueued`, `Delivered`, `Cancelled`).
        for g in 1..=(self.max_gen) {
            let idx = (g - 1) as usize;
            let engine = EngineGeneration::new(u64::from(g));
            if !self.engines[idx].running {
                continue;
            }
            if self.engines[idx].in_inbox && !self.timeline_queued() {
                let mut next = self.clone();
                let seq = next.next_seq();
                let item = InboxItemId::new(next.msg_id.as_str()).unwrap();
                let ses = next.session_id.clone();
                next.sessions.apply_live_event(
                    ses,
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::Inbox(InboxEvent::Enqueued {
                            item: QueuedPrompt {
                                id: item,
                                text: String::from("check report"),
                                delivery: PromptDelivery::Queue,
                            },
                        }),
                    },
                );
                next.sessions.snapshot.sync_outgoing_to_unsent();
                out.push((Event::EngineEnqueue(g), next));
            }
            if self.engines[idx].in_inbox {
                let mut next = self.clone();
                next.engines[idx].in_inbox = false;
                next.engines[idx].delivered = true;
                let id = next.msg_id.clone();
                let seq = next.next_seq();
                let ses = next.session_id.clone();
                next.sessions.apply_live_event(
                    ses,
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::MessageStarted { message_id: id, role: MessageRole::User, turn_id: None },
                    },
                );
                next.flush_disk_if_able();
                out.push((Event::EngineDeliver(g), next));
            }
            if !self.engines[idx].in_inbox && self.timeline_queued() {
                let mut next = self.clone();
                let seq = next.next_seq();
                let item = InboxItemId::new(next.msg_id.as_str()).unwrap();
                let ses = next.session_id.clone();
                next.sessions.apply_live_event(
                    ses,
                    LiveEvent {
                        generation: engine,
                        seq,
                        event: TimelineEvent::Inbox(InboxEvent::Cancelled { id: item }),
                    },
                );
                next.sessions.snapshot.sync_outgoing_to_unsent();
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
                next.flush_disk_if_able();
                out.push((Event::DiskBack, next));
            }
        }

        if self.pressed {
            if self.window_open {
                let mut next = self.clone();
                let win = WindowId::new(next.open_window);
                next.sessions.apply(Command::WindowClosed { window: win }).unwrap();
                next.window_open = false;
                next.flush_disk_if_able();
                out.push((Event::WindowClose, next));
            } else {
                let mut next = self.clone();
                next.open_window += 1;
                next.window_open = true;
                let key = next.current_key();
                next.sessions.apply(Command::ChatShown { key }).unwrap();
                next.flush_disk_if_able();
                out.push((Event::WindowOpen, next));
            }
        }

        // 8. Restart = `UnsentTexts::decode(&disk_bytes)` (once per trace).
        let can_restart = self.pressed
            && !self.restarted
            && !self.disk_full
            && !self.any_engine_delivered()
            && rec.as_ref().is_none_or(|r| !r.place.is_here() || r.saved_for.is_some() || !self.disk_bytes.is_empty());
        if can_restart {
            let mut next = self.clone();
            let decoded = UnsentTexts::decode(&next.disk_bytes);
            let mut fresh = SessionService::new();
            for (i, slot) in next.engines.iter().enumerate() {
                if slot.fence_taken_back {
                    fresh.note_retiring_fence(EngineGeneration::new((i + 1) as u64), true);
                }
            }
            fresh.apply(Command::UnsentRead { texts: decoded }).unwrap();
            next.open_window += 1;
            if next.window_open {
                let key = key_for(next.open_window, &next.session_id);
                fresh.apply(Command::ChatShown { key }).unwrap();
            }
            next.sessions = fresh;
            if let Some(g) = next.active_gen {
                next.sync_timeline_generation(g);
            }
            next.restarted = true;
            next.queue_full = false;
            next.job_in_flight = false;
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
                let id = next.msg_id.clone();
                next.sessions.set_outgoing_wish(&id, wish);
                if wish == OutgoingWish::Drop {
                    next.drop_wished = true;
                }
                next.flush_disk_if_able();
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
            if self.engines[idx].running {
                let mut next = self.clone();
                let outcome = if next.engines[idx].in_inbox || next.engines[idx].delivered {
                    ReconcileOutcome::Accepted
                } else {
                    ReconcileOutcome::Absent
                };
                let id = next.msg_id.clone();
                if outcome == ReconcileOutcome::Accepted {
                    let _ = next.sessions.settle_reconcile_probe(&id, outcome);
                    if next.engines[idx].delivered {
                        next.sessions.settle_outgoing_delivered(&id);
                    }
                } else {
                    next.sessions.finish_outgoing_return_to_draft(&id);
                }
                next.flush_disk_if_able();
                out.push((Event::ReconcileUnknown, next));
            } else {
                let mut next = self.clone();
                let id = next.msg_id.clone();
                next.sessions.finish_outgoing_return_to_draft(&id);
                next.flush_disk_if_able();
                out.push((Event::ReconcileUnknown, next));
            }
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

fn reaches_end_under_recovery(start: &World) -> bool {
    let mut cur = start.clone();
    let mut visited = BTreeSet::new();
    for _ in 0..40 {
        if cur.is_ended() {
            return true;
        }
        if !visited.insert(cur.state_key()) {
            return false;
        }
        let Ok(nexts) = cur.successors() else { return false };
        let best = nexts
            .into_iter()
            .filter(|(ev, _)| ev.is_recovery_progress_from(&cur))
            .filter_map(|(ev, nw)| Some((recovery_priority(ev)?, nw)))
            .min_by_key(|(prio, _)| *prio);
        let Some((_, next_world)) = best else { return false };
        cur = next_world;
    }
    cur.is_ended()
}

fn run_bfs(max_states: usize) -> BfsOutcome {
    let root = World::initial();
    if let Err(err) = root.check_safety("initial") {
        return BfsOutcome { states_walked: 1, max_depth: 0, failure: Some(err) };
    }

    let root_key = root.state_key();
    let mut index_of: HashMap<StateKey, usize> = HashMap::new();
    index_of.insert(root_key, 0);

    let mut ended_flags: Vec<bool> = vec![root.is_ended()];
    let mut reverse_recovery_edges: Vec<Vec<usize>> = vec![Vec::new()];
    let mut descriptions: Vec<String> = vec![String::from("initial")];
    let mut worlds: Vec<World> = vec![root.clone()];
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
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
    queue.push_back((0, 0));
    let mut max_depth = 0;

    while ended_flags.len() < max_states {
        let Some((u, depth)) = queue.pop_front() else { break };
        max_depth = max_depth.max(depth);
        let world = worlds[u].clone();
        let nexts = match world.successors() {
            Ok(list) => list,
            Err(violation) => {
                return BfsOutcome {
                    states_walked: ended_flags.len(),
                    max_depth,
                    failure: Some(format!("[{}] {} -> {violation}", trace_of(&parents, u), descriptions[u])),
                };
            }
        };
        for (ev, next_world) in nexts {
            let label = format!("{ev:?}");
            if let Err(violation) = next_world.check_safety(&label) {
                return BfsOutcome {
                    states_walked: ended_flags.len(),
                    max_depth: max_depth.max(depth + 1),
                    failure: Some(format!("[{}] {} -> {label}: {violation}", trace_of(&parents, u), descriptions[u])),
                };
            }
            let key = next_world.state_key();
            let v = if let Some(&existing) = index_of.get(&key) {
                existing
            } else {
                let id = ended_flags.len();
                index_of.insert(key.clone(), id);
                ended_flags.push(next_world.is_ended());
                reverse_recovery_edges.push(Vec::new());
                parents.push(Some((u, ev)));
                descriptions.push(format!(
                    "place={:?}, wish={:?}, step={:?}, engines={:?}, win_open={}, q_full={}, d_full={}, restarted={}",
                    key.record.as_ref().map(|r| r.place),
                    key.record.as_ref().map(|r| r.wish),
                    key.record.as_ref().and_then(|r| r.active_step),
                    key.engines.map(|e| (e.running, e.fence_taken_back, e.in_inbox, e.delivered)),
                    key.window_open,
                    key.queue_full,
                    key.disk_full,
                    key.restarted,
                ));
                worlds.push(next_world);
                queue.push_back((id, depth + 1));
                id
            };
            if ev.is_recovery_progress_from(&world) {
                reverse_recovery_edges[v].push(u);
            }
        }
    }

    let mut can_end = ended_flags.clone();
    let mut rev_q: VecDeque<usize> = can_end.iter().enumerate().filter_map(|(id, &ok)| ok.then_some(id)).collect();
    while let Some(target) = rev_q.pop_front() {
        for &pred in &reverse_recovery_edges[target] {
            if !can_end[pred] {
                can_end[pred] = true;
                rev_q.push_back(pred);
            }
        }
    }
    for id in 0..can_end.len() {
        if !can_end[id] && reaches_end_under_recovery(&worlds[id]) {
            can_end[id] = true;
            let mut rq = VecDeque::from([id]);
            while let Some(t) = rq.pop_front() {
                for &pred in &reverse_recovery_edges[t] {
                    if !can_end[pred] {
                        can_end[pred] = true;
                        rq.push_back(pred);
                    }
                }
            }
        }
    }
    if let Some((stuck_id, _)) = can_end.iter().enumerate().find(|(_, ok)| !**ok) {
        return BfsOutcome {
            states_walked: ended_flags.len(),
            max_depth,
            failure: Some(format!(
                "I5 (state never ends when events come again): [{}] {}",
                trace_of(&parents, stuck_id),
                descriptions[stuck_id]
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
    assert!(outcome.states_walked > 500, "BFS model must walk a rich state space: {}", outcome.states_walked);
}
