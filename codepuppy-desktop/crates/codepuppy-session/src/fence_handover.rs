//! Moving queued prompts intact off an engine whose folder fence was taken back (EP, I-41).
//!
//! The running step on the retiring engine may finish, but messages still waiting in that engine's
//! inbox must not begin inside the old fence. One function ([`SessionService::advance_queued_handover`])
//! owns the exact order of steps:
//! 1. Withdraw the queued item from the retiring engine (`CancelQueued`).
//! 2. Probe the retiring engine read-only by message id (`probe_admitted`).
//! 3. Send the kept submission intact to the next engine ONLY when the probe proves `Absent`.
//!
//! If the answer is lost (`StillUnknown`), the item stays tracked by id and is only probed again,
//! never sent blindly. A queued item with no kept submission (queued from another client or before
//! restart) is never guessed or withdrawn: it stays where it is and the page says so for as long as
//! it remains waiting in that retiring generation.

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::session::PromptSubmissionSnapshot;

use crate::service::{PreparedPrompt, SessionService};
use crate::{ControlFailure, Draft, DraftKey, ReconcileOutcome};

/// Full submission fixed at send time, kept in memory from admission until the engine reports the
/// message delivered or cancelled, so it can move intact to the next engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptQueuedSubmission {
    pub key: DraftKey,
    pub submission: PromptSubmissionSnapshot,
    pub confirmed: Draft,
    pub comments_count: usize,
}

/// Where a queued item stands as it leaves an engine whose fence was taken back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuedMovePhase {
    /// Step 1: withdrawing the item from the retiring engine's inbox.
    Withdrawing,
    /// Step 2: probing the retiring engine by message id to confirm it is genuinely absent.
    Probing,
    /// The probe returned `StillUnknown`; tracked by id for another probe, never sent blindly.
    Unknown,
    /// The probe returned `Accepted` (already delivered or still owned by the retiring engine): never resend.
    Settled,
}

/// Per-item migration state kept while moving a queued prompt off a retiring engine generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueuedMove {
    pub(crate) generation: EngineGeneration,
    pub(crate) session: SessionId,
    pub(crate) item: InboxItemId,
    pub(crate) kept: KeptQueuedSubmission,
    pub(crate) phase: QueuedMovePhase,
}

/// Input to the single queued-handover state machine ([`SessionService::advance_queued_handover`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueuedMoveEvent {
    /// Engine `generation` has a folder taken back from its fence: scan every chat's queued items.
    FenceRetiring { generation: EngineGeneration },
    /// The withdraw control (`CancelQueued`) for `(session, item)` on `generation` answered.
    WithdrawAnswered {
        generation: EngineGeneration,
        session: SessionId,
        item: InboxItemId,
        result: Result<(), ControlFailure>,
    },
    /// The read-only probe (`probe_admitted`) for `(session, item)` on `generation` settled.
    ProbeSettled { generation: EngineGeneration, session: SessionId, item: InboxItemId, outcome: ReconcileOutcome },
}

/// One step the host must carry out for queued-message handover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueuedMoveStep {
    /// Withdraw `item` from `session` on the retiring engine `generation`.
    Withdraw { generation: EngineGeneration, session: SessionId, item: InboxItemId },
    /// Probe `message_id` in `session` on the retiring engine `generation`.
    Probe { generation: EngineGeneration, session: SessionId, message_id: MessageId, item: InboxItemId },
    /// Confirmed absent on the retiring engine: send this intact submission once to the next engine.
    SendToNextEngine(Box<PreparedPrompt>),
}

impl SessionService {
    /// Drains the queued-handover steps emitted by [`Self::advance_queued_handover`].
    pub fn take_queued_move_steps(&mut self) -> Vec<QueuedMoveStep> {
        std::mem::take(&mut self.queued_move_steps)
    }

    /// Advances queued-message handover off a retiring engine generation. Owns the complete
    /// withdraw -> probe-absent -> send-intact order across all chats (whether shown in a window or not).
    pub(crate) fn advance_queued_handover(&mut self, event: QueuedMoveEvent) {
        match event {
            QueuedMoveEvent::FenceRetiring { generation } => {
                let queued_items: Vec<(SessionId, InboxItemId)> = self
                    .snapshot
                    .timelines
                    .iter()
                    .flat_map(|(session, timeline)| {
                        timeline.dock().queue().iter().map(move |queued| (session.clone(), queued.id.clone()))
                    })
                    .collect();
                for (session, item) in queued_items {
                    let key = (session.clone(), item.clone());
                    if let Some(existing) = self.snapshot.queued_moves.get_mut(&key) {
                        if existing.generation == generation && existing.phase == QueuedMovePhase::Unknown {
                            existing.phase = QueuedMovePhase::Probing;
                            self.queued_move_steps.push(QueuedMoveStep::Probe {
                                generation,
                                session,
                                message_id: existing.kept.submission.message_id.clone(),
                                item,
                            });
                        }
                        continue;
                    }
                    let kept =
                        MessageId::new(item.as_str()).ok().and_then(|id| self.snapshot.kept_queued.get(&id).cloned());
                    if let Some(kept) = kept {
                        self.snapshot.queued_moves.insert(
                            key,
                            QueuedMove {
                                generation,
                                session: session.clone(),
                                item: item.clone(),
                                kept,
                                phase: QueuedMovePhase::Withdrawing,
                            },
                        );
                        self.queued_move_steps.push(QueuedMoveStep::Withdraw { generation, session, item });
                    } else {
                        // Queued via another path (no kept submission): leave it in place and tell the page.
                        self.snapshot.stays_in_old_fence.insert(key, generation);
                    }
                }
            }
            QueuedMoveEvent::WithdrawAnswered { generation, session, item, result: _ } => {
                let key = (session.clone(), item.clone());
                let Some(moving) = self.snapshot.queued_moves.get_mut(&key) else { return };
                if moving.generation != generation || moving.phase != QueuedMovePhase::Withdrawing {
                    return;
                }
                // Always probe read-only after withdrawing (whether Ok, Refused, or Unconfirmed) so a
                // message that already began on the old engine is never sent a second time.
                moving.phase = QueuedMovePhase::Probing;
                self.queued_move_steps.push(QueuedMoveStep::Probe {
                    generation,
                    session,
                    message_id: moving.kept.submission.message_id.clone(),
                    item,
                });
            }
            QueuedMoveEvent::ProbeSettled { generation, session, item, outcome } => {
                let key = (session.clone(), item.clone());
                let matches = self
                    .snapshot
                    .queued_moves
                    .get(&key)
                    .is_some_and(|m| m.generation == generation && m.phase == QueuedMovePhase::Probing);
                if !matches {
                    return;
                }
                match outcome {
                    ReconcileOutcome::Absent => {
                        let Some(moving) = self.snapshot.queued_moves.remove(&key) else { return };
                        let message_id = moving.kept.submission.message_id.clone();
                        self.snapshot.kept_queued.remove(&message_id);
                        if let Some(ids) = self.snapshot.admitted.get_mut(&session) {
                            ids.retain(|id| id != &message_id);
                        }
                        let prepared = PreparedPrompt::for_relocation(moving.kept);
                        self.queued_move_steps.push(QueuedMoveStep::SendToNextEngine(Box::new(prepared)));
                    }
                    ReconcileOutcome::Accepted => {
                        // Already delivered or still held by the retiring engine: never withdraw or send again.
                        if let Some(moving) = self.snapshot.queued_moves.get_mut(&key) {
                            moving.phase = QueuedMovePhase::Settled;
                        }
                    }
                    ReconcileOutcome::StillUnknown => {
                        // No answer: stay tracked by id so a later probe checks it; never send blindly.
                        if let Some(moving) = self.snapshot.queued_moves.get_mut(&key) {
                            moving.phase = QueuedMovePhase::Unknown;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{
        CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId, WindowId, WorkspaceId,
    };
    use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
    use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT};
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_contracts::session::{PromptAdmission, PromptDelivery, PromptPartSnapshotV1};

    use super::*;
    use crate::dock::{InboxEvent, QueuedPrompt};
    use crate::prompt::PromptOrigin;
    use crate::service::SubmitOutcome;
    use crate::timeline::{EventSeq, LiveEvent, MessageRole, TimelineEvent};
    use crate::{AttachmentRef, Command, PromptReconcilePort, PromptTransportPort};

    struct AdmitAll;
    impl PromptTransportPort for AdmitAll {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            PromptAdmission::Admitted
        }
    }
    impl PromptReconcilePort for AdmitAll {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::Absent
        }
    }

    fn key(window: u64, ws: &str, ses: &str) -> DraftKey {
        DraftKey {
            window: WindowId::new(window),
            workspace: WorkspaceId::new(ws).unwrap(),
            session: Some(SessionId::new(ses).unwrap()),
        }
    }

    fn dir(path: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(path).unwrap()
    }

    fn live(gen_id: u64, seq: u64, event: TimelineEvent) -> LiveEvent {
        LiveEvent { generation: EngineGeneration::new(gen_id), seq: EventSeq::new(seq), event }
    }

    fn model(name: &str) -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new("deepseek-byok").unwrap(), model_id: ModelId::new(name).unwrap() }
    }

    #[test]
    fn withdraws_probes_absent_and_sends_intact_across_chats_and_projects() {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let gen1 = EngineGeneration::new(1);
        let (ses_a, ses_b) = (SessionId::new("ses_a").unwrap(), SessionId::new("ses_b").unwrap());
        let (key_a, key_b) = (key(1, "ws_a", "ses_a"), key(2, "ws_b", "ses_b"));
        let (dir_a, dir_b) = (dir("/work/proj-a"), dir("/work/proj-b"));

        // Chat A: Ask, model-a + variant "high", file attachment.
        sessions.apply(Command::SelectTier { key: key_a.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions
            .apply(Command::SetDraftModel {
                key: key_a.clone(),
                model: Some(model("model-a")),
                variant: Some(ReasoningVariantId::new("high").unwrap()),
            })
            .unwrap();
        sessions.apply(Command::EditDraft { key: key_a.clone(), text: String::from("fix a") }).unwrap();
        sessions
            .apply(Command::AttachToDraft {
                key: key_a.clone(),
                attachment: AttachmentRef {
                    mime: String::from("text/markdown"),
                    url: String::from("file:///work/proj-a/spec.md"),
                    filename: Some(String::from("spec.md")),
                },
                content: None,
            })
            .unwrap();
        let SubmitOutcome::Admitted { message_id: msg_a, .. } =
            sessions.submit_prompt(&key_a, dir_a.clone(), PromptOrigin::Composer, &AdmitAll, &ids).unwrap()
        else {
            panic!()
        };

        // Chat B: ReadOnly, model-b, file attachment; then window 2 closes so chat B is in no window.
        sessions.apply(Command::SelectTier { key: key_b.clone(), tier: PermissionTier::ReadOnly }).unwrap();
        sessions
            .apply(Command::SetDraftModel { key: key_b.clone(), model: Some(model("model-b")), variant: None })
            .unwrap();
        sessions.apply(Command::EditDraft { key: key_b.clone(), text: String::from("fix b") }).unwrap();
        sessions
            .apply(Command::AttachToDraft {
                key: key_b.clone(),
                attachment: AttachmentRef {
                    mime: String::from("image/png"),
                    url: String::from("data:image/png;base64,aGk="),
                    filename: Some(String::from("shot.png")),
                },
                content: None,
            })
            .unwrap();
        let SubmitOutcome::Admitted { message_id: msg_b, .. } =
            sessions.submit_prompt(&key_b, dir_b.clone(), PromptOrigin::Composer, &AdmitAll, &ids).unwrap()
        else {
            panic!()
        };
        sessions.apply(Command::WindowClosed { window: WindowId::new(2) }).unwrap();

        let item_a = InboxItemId::new(msg_a.as_str()).unwrap();
        let item_b = InboxItemId::new(msg_b.as_str()).unwrap();
        sessions.apply_live_event(
            ses_a.clone(),
            live(
                1,
                1,
                TimelineEvent::Inbox(InboxEvent::Enqueued {
                    item: QueuedPrompt {
                        id: item_a.clone(),
                        text: String::from("fix a"),
                        delivery: PromptDelivery::Queue,
                    },
                }),
            ),
        );
        sessions.apply_live_event(
            ses_b.clone(),
            live(
                1,
                1,
                TimelineEvent::Inbox(InboxEvent::Enqueued {
                    item: QueuedPrompt {
                        id: item_b.clone(),
                        text: String::from("fix b"),
                        delivery: PromptDelivery::Queue,
                    },
                }),
            ),
        );

        // Step 1: FenceRetiring emits Withdraw for BOTH chats (including windowless chat B).
        sessions.apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::FenceRetiring { generation: gen1 })).unwrap();
        assert_eq!(
            sessions.take_queued_move_steps(),
            vec![
                QueuedMoveStep::Withdraw { generation: gen1, session: ses_a.clone(), item: item_a.clone() },
                QueuedMoveStep::Withdraw { generation: gen1, session: ses_b.clone(), item: item_b.clone() },
            ]
        );

        // Step 2: WithdrawAnswered emits Probe (even if InboxEvent::Cancelled arrived meanwhile).
        sessions.apply_live_event(
            ses_a.clone(),
            live(1, 2, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item_a.clone() })),
        );
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::WithdrawAnswered {
                generation: gen1,
                session: ses_a.clone(),
                item: item_a.clone(),
                result: Ok(()),
            }))
            .unwrap();
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::WithdrawAnswered {
                generation: gen1,
                session: ses_b.clone(),
                item: item_b.clone(),
                result: Err(ControlFailure::Unconfirmed),
            }))
            .unwrap();
        assert_eq!(
            sessions.take_queued_move_steps(),
            vec![
                QueuedMoveStep::Probe {
                    generation: gen1,
                    session: ses_a.clone(),
                    message_id: msg_a.clone(),
                    item: item_a.clone(),
                },
                QueuedMoveStep::Probe {
                    generation: gen1,
                    session: ses_b.clone(),
                    message_id: msg_b.clone(),
                    item: item_b.clone(),
                },
            ]
        );

        // Step 3: ProbeSettled(Absent) emits SendToNextEngine with every original field intact.
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::ProbeSettled {
                generation: gen1,
                session: ses_a.clone(),
                item: item_a,
                outcome: ReconcileOutcome::Absent,
            }))
            .unwrap();
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::ProbeSettled {
                generation: gen1,
                session: ses_b.clone(),
                item: item_b,
                outcome: ReconcileOutcome::Absent,
            }))
            .unwrap();
        let steps = sessions.take_queued_move_steps();
        assert_eq!(steps.len(), 2);
        let [QueuedMoveStep::SendToNextEngine(prep_a), QueuedMoveStep::SendToNextEngine(prep_b)] = steps.as_slice()
        else {
            panic!("{steps:?}")
        };
        let sub_a = prep_a.submission();
        assert_eq!(sub_a.message_id, msg_a);
        assert_eq!(sub_a.session_id, Some(ses_a));
        assert_eq!(sub_a.directory, dir_a);
        assert_eq!(sub_a.text, "fix a");
        assert_eq!(sub_a.model, Some(model("model-a")));
        assert_eq!(sub_a.variant, Some(ReasoningVariantId::new("high").unwrap()));
        assert_eq!(sub_a.tier, Some(PermissionTier::Ask));
        assert_eq!(sub_a.agent.as_deref(), Some(ASK_AGENT));
        assert!(
            matches!(sub_a.parts.as_slice(), [PromptPartSnapshotV1::File { filename: Some(f), .. }] if f == "spec.md")
        );

        let sub_b = prep_b.submission();
        assert_eq!(sub_b.message_id, msg_b);
        assert_eq!(sub_b.session_id, Some(ses_b));
        assert_eq!(sub_b.directory, dir_b);
        assert_eq!(sub_b.text, "fix b");
        assert_eq!(sub_b.model, Some(model("model-b")));
        assert_eq!(sub_b.tier, Some(PermissionTier::ReadOnly));
        assert_eq!(sub_b.agent.as_deref(), Some(READONLY_AGENT));
        assert!(
            matches!(sub_b.parts.as_slice(), [PromptPartSnapshotV1::File { filename: Some(f), .. }] if f == "shot.png")
        );
    }

    #[test]
    fn never_sends_twice_when_probe_says_accepted_or_still_unknown_and_marks_unkept_items() {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let gen1 = EngineGeneration::new(1);
        let ses = SessionId::new("ses_1").unwrap();
        let chat_key = key(1, "ws_1", "ses_1");

        // Kept message 1: probe finds Accepted (delivered before withdraw) -> NEVER sent again.
        sessions.apply(Command::EditDraft { key: chat_key.clone(), text: String::from("m1") }).unwrap();
        let SubmitOutcome::Admitted { message_id: m1, .. } =
            sessions.submit_prompt(&chat_key, dir("/work/a"), PromptOrigin::Composer, &AdmitAll, &ids).unwrap()
        else {
            panic!()
        };
        // Kept message 2: probe returns StillUnknown -> NOT sent blindly; re-probed on next FenceRetiring.
        sessions.apply(Command::EditDraft { key: chat_key.clone(), text: String::from("m2") }).unwrap();
        let SubmitOutcome::Admitted { message_id: m2, .. } =
            sessions.submit_prompt(&chat_key, dir("/work/a"), PromptOrigin::Composer, &AdmitAll, &ids).unwrap()
        else {
            panic!()
        };
        let i1 = InboxItemId::new(m1.as_str()).unwrap();
        let i2 = InboxItemId::new(m2.as_str()).unwrap();
        let i_ext = InboxItemId::new("msg_other_client").unwrap();
        for (seq, (id, text)) in [(1, (&i1, "m1")), (2, (&i2, "m2")), (3, (&i_ext, "external"))] {
            sessions.apply_live_event(
                ses.clone(),
                live(
                    1,
                    seq,
                    TimelineEvent::Inbox(InboxEvent::Enqueued {
                        item: QueuedPrompt { id: id.clone(), text: text.to_owned(), delivery: PromptDelivery::Queue },
                    }),
                ),
            );
        }

        sessions.apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::FenceRetiring { generation: gen1 })).unwrap();
        assert_eq!(sessions.take_queued_move_steps().len(), 2, "external item is not withdrawn");
        assert!(sessions.snapshot().stays_in_old_fence(&ses, &i_ext), "page says external item stays in old fence");
        assert!(!sessions.snapshot().stays_in_old_fence(&ses, &i1));

        for item in [&i1, &i2] {
            sessions
                .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::WithdrawAnswered {
                    generation: gen1,
                    session: ses.clone(),
                    item: item.clone(),
                    result: Ok(()),
                }))
                .unwrap();
        }
        assert_eq!(sessions.take_queued_move_steps().len(), 2);

        // m1 Accepted -> dropped, never resent; m2 StillUnknown -> kept Unknown, never resent.
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::ProbeSettled {
                generation: gen1,
                session: ses.clone(),
                item: i1,
                outcome: ReconcileOutcome::Accepted,
            }))
            .unwrap();
        sessions
            .apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::ProbeSettled {
                generation: gen1,
                session: ses.clone(),
                item: i2.clone(),
                outcome: ReconcileOutcome::StillUnknown,
            }))
            .unwrap();
        assert!(sessions.take_queued_move_steps().is_empty(), "neither Accepted nor StillUnknown may send");

        // Next FenceRetiring re-probes m2 by id (never withdraws again, never sends blindly).
        sessions.apply(Command::AdvanceQueuedHandover(QueuedMoveEvent::FenceRetiring { generation: gen1 })).unwrap();
        assert_eq!(
            sessions.take_queued_move_steps(),
            vec![QueuedMoveStep::Probe { generation: gen1, session: ses.clone(), message_id: m2, item: i2 }]
        );

        // When external item is delivered (or engine generation moves on), stays_in_old_fence clears.
        sessions.apply_live_event(
            ses.clone(),
            live(
                1,
                4,
                TimelineEvent::MessageStarted {
                    message_id: MessageId::new("msg_other_client").unwrap(),
                    role: MessageRole::User,
                    turn_id: None,
                },
            ),
        );
        assert!(!sessions.snapshot().stays_in_old_fence(&ses, &i_ext));
    }
}
