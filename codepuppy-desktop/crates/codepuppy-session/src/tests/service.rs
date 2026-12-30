//! Drafts per window, single send, read-only reconciliation (AC-08, AC-19, G3).

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, MessageId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptDelivery};

use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::prompt::PromptOrigin;
use crate::recovery::PromptRecoveryAction;
use crate::service::{PromptReceipt, SessionService, SubmitOutcome};
use crate::{AttachmentRef, Command, DomainError, Draft, DraftKey, OutgoingStep, ReconcileOutcome, SubmissionState};

const TEXT: &str = "请把附件里的表格整理成周报 📊";

fn attachment() -> AttachmentRef {
    AttachmentRef {
        mime: String::from("text/csv"),
        url: String::from("file:///Users/a/project/数据.csv"),
        filename: Some(String::from("数据.csv")),
    }
}

/// A draft with text, one attachment and a model selection.
fn write_draft(sessions: &mut SessionService, draft_key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: draft_key.clone(), text: text.to_owned() }).unwrap();
    sessions.apply(Command::SetDraftAttachments { key: draft_key.clone(), attachments: vec![attachment()] }).unwrap();
    sessions
        .apply(Command::SetDraftModel {
            key: draft_key.clone(),
            model: Some(EngineModelRef {
                provider_id: ProviderId::new("deepseek-byok").unwrap(),
                model_id: ModelId::new("deepseek-v4-flash").unwrap(),
            }),
            variant: Some(ReasoningVariantId::new("高").unwrap()),
        })
        .unwrap();
}

fn submit(
    sessions: &mut SessionService,
    draft_key: &DraftKey,
    engine: &ScriptedEngine,
    ids: &SequentialIdMint,
) -> SubmitOutcome {
    sessions.submit_prompt(draft_key, dir(), PromptOrigin::Composer, engine, ids).unwrap()
}

fn message_of(outcome: &SubmitOutcome) -> MessageId {
    match outcome {
        SubmitOutcome::Admitted { message_id, .. }
        | SubmitOutcome::Rejected { message_id, .. }
        | SubmitOutcome::Unconfirmed { message_id, .. } => message_id.clone(),
    }
}

/// Red where what was looked up counts for more than the answer of the engine, or none at all counts as a refusal: the turn
/// would be given up while the engine works on it.
#[test]
fn what_a_send_came_to_goes_by_the_answer_and_without_one_by_what_was_looked_up() {
    let found = |admission, probed| PromptReceipt { probed, ..PromptReceipt::from(admission) }.found();
    let looked_up = [None, Some(ReconcileOutcome::Accepted), Some(ReconcileOutcome::Absent)];
    assert_eq!(looked_up.map(|probed| found(PromptAdmission::Admitted, probed)), [ReconcileOutcome::Accepted; 3]);
    let refused = || definite(DefiniteSendError::Conflict);
    assert_eq!(looked_up.map(|probed| found(refused(), probed)), [ReconcileOutcome::Absent; 3]);
    let silent = || ambiguous(AmbiguousCause::DurabilityUnconfirmed);
    assert_eq!(
        looked_up.map(|probed| found(silent(), probed)),
        [ReconcileOutcome::StillUnknown, ReconcileOutcome::Accepted, ReconcileOutcome::Absent]
    );
}

#[test]
fn drafts_are_isolated_per_window_workspace_and_session() {
    let mut sessions = SessionService::new();
    let a = key(1, Some("ses_1"));
    let b = key(2, Some("ses_1"));
    let a_new = key(1, None);
    write_draft(&mut sessions, &a, "窗口 A 的草稿");
    write_draft(&mut sessions, &b, "窗口 B 的草稿");
    sessions.apply(Command::EditDraft { key: a_new.clone(), text: String::from("新会话") }).unwrap();
    let drafts = &sessions.snapshot().drafts;
    assert_eq!(drafts[&a].text, "窗口 A 的草稿");
    assert_eq!(drafts[&b].text, "窗口 B 的草稿");
    assert_eq!(drafts[&a_new].text, "新会话");
    // Window B edits and discards never touch window A.
    sessions.apply(Command::EditDraft { key: b.clone(), text: String::from("改写") }).unwrap();
    sessions.apply(Command::WindowClosed { window: b.window }).unwrap();
    assert_eq!(sessions.snapshot().drafts[&a].text, "窗口 A 的草稿");
    assert!(!sessions.snapshot().drafts.contains_key(&b));
}

#[test]
fn emptied_draft_is_removed_and_cannot_be_submitted() {
    let mut sessions = SessionService::new();
    let a = key(1, Some("ses_1"));
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::from("x") }).unwrap();
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::new() }).unwrap();
    assert!(sessions.snapshot().drafts.is_empty());
    let engine = ScriptedEngine::new([], ReconcileOutcome::Absent);
    let result = sessions.submit_prompt(&a, dir(), PromptOrigin::Composer, &engine, &SequentialIdMint::default());
    assert_eq!(result, Err(DomainError::NoDraft));
    assert!(engine.sent_ids().is_empty());
}

#[test]
fn admitted_clears_only_the_submitting_window_and_records_the_message_once() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    let b = key(2, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    write_draft(&mut sessions, &b, TEXT); // identical content in another window
    let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent);
    let outcome = submit(&mut sessions, &a, &engine, &ids);
    let message = message_of(&outcome);
    assert_eq!(outcome, SubmitOutcome::Admitted { session_id: Some(session("ses_1")), message_id: message.clone() });
    let snapshot = sessions.snapshot();
    assert!(!snapshot.drafts.contains_key(&a));
    assert_eq!(snapshot.drafts[&b].text, TEXT, "window B keeps its draft");
    assert_eq!(snapshot.admitted[&session("ses_1")], vec![message]);
    assert!(snapshot.submissions.is_empty() && snapshot.latest.is_empty());
    // The submission carried the whole draft and queued.
    let sent = engine.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text, TEXT);
    assert_eq!(sent[0].parts, Draft { attachments: vec![attachment()], ..Draft::default() }.parts());
    assert_eq!(sent[0].delivery, PromptDelivery::Queue);
    assert_eq!(engine.probe_count(), 0);
}

#[test]
fn dock_insert_is_sent_as_steer() {
    let mut sessions = SessionService::new();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([], ReconcileOutcome::Absent);
    sessions
        .submit_prompt(&a, dir(), PromptOrigin::DockImmediateInsert, &engine, &SequentialIdMint::default())
        .unwrap();
    assert_eq!(engine.sent.lock().unwrap()[0].delivery, PromptDelivery::Steer);
}

/// A refusal is said once: by the composer that is about the message, else where the user is. A later message on its way
/// changes nothing of that, though the refused one is what the composer goes out as again.
#[test]
fn a_refusal_is_told_also_when_a_later_message_was_sent() {
    let (a, on) = (key(1, Some("ses_1")), EngineGeneration::new(1));
    for (is_followed, is_closed) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let goes = |sessions: &mut SessionService, text: &str| {
            write_draft(sessions, &a, text);
            let sent = sessions.prepare_prompt_submission(&a, dir(), PromptOrigin::Composer, &ids).unwrap();
            let id = sent.submission().message_id.clone();
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
            sessions.begin_prompt_submission(sent);
            id
        };
        let first = goes(&mut sessions, "one");
        if is_followed {
            goes(&mut sessions, "two");
        }
        if is_closed {
            sessions.apply(Command::WindowClosed { window: a.window }).unwrap();
        }
        let refused = definite(DefiniteSendError::InvalidRequest).into();
        let told = sessions.end_outgoing_send(&first, Some(on), refused, true).refused_prompt;
        let is_told = is_followed || is_closed;
        let expected = is_told.then(|| (a.clone(), DefiniteSendError::InvalidRequest));
        assert_eq!(told, expected, "followed: {is_followed}, closed: {is_closed}");
        if !is_closed {
            assert_eq!(sessions.snapshot().drafts[&a].text, "one");
        }
    }
}

#[test]
fn definite_refusals_keep_the_draft_and_map_to_the_table() {
    let cases = [
        (DefiniteSendError::Conflict, PromptRecoveryAction::KeepDraftShowConflict),
        (DefiniteSendError::InvalidRequest, PromptRecoveryAction::KeepDraftCorrectInput),
        (DefiniteSendError::SessionNotFound, PromptRecoveryAction::ReturnToSessionRecovery),
        (DefiniteSendError::SelectionFailed, PromptRecoveryAction::KeepDraftCheckSelection),
    ];
    for (error, recovery) in cases {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let a = key(1, Some("ses_1"));
        write_draft(&mut sessions, &a, TEXT);
        let engine = ScriptedEngine::new([definite(error)], ReconcileOutcome::Accepted);
        let outcome = submit(&mut sessions, &a, &engine, &ids);
        let message = message_of(&outcome);
        assert_eq!(outcome, SubmitOutcome::Rejected { message_id: message.clone(), error, recovery, is_shown: true });
        let snapshot = sessions.snapshot();
        assert_eq!(snapshot.drafts[&a].text, TEXT, "{error:?}");
        assert_eq!(snapshot.submissions[&message].state, SubmissionState::Rejected { error });
        assert_eq!(snapshot.submissions[&message].recovery(), recovery);
        assert!(snapshot.admitted.is_empty());
        assert_eq!(engine.probe_count(), 0, "a definite refusal needs no reconciliation");
    }
}

#[test]
fn ambiguous_outcome_confirmed_by_read_only_probe_is_admitted_without_resend() {
    for cause in [AmbiguousCause::Transport, AmbiguousCause::Timeout, AmbiguousCause::ServerError] {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let a = key(1, Some("ses_1"));
        write_draft(&mut sessions, &a, TEXT);
        let engine = ScriptedEngine::new([ambiguous(cause)], ReconcileOutcome::Accepted);
        let outcome = submit(&mut sessions, &a, &engine, &ids);
        let message = message_of(&outcome);
        assert!(matches!(outcome, SubmitOutcome::Admitted { .. }), "{cause:?}");
        assert_eq!(engine.sent_ids(), vec![message.clone()], "sent exactly once");
        assert_eq!(engine.probed.lock().unwrap().as_slice(), [(session("ses_1"), message.clone())]);
        assert!(!sessions.snapshot().drafts.contains_key(&a));
        assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![message]);
    }
}

#[test]
fn ambiguous_unconfirmed_keeps_draft_and_message_id_and_never_resends() {
    for probe in [ReconcileOutcome::Absent, ReconcileOutcome::StillUnknown] {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let a = key(1, Some("ses_1"));
        write_draft(&mut sessions, &a, TEXT);
        let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], probe);
        let outcome = submit(&mut sessions, &a, &engine, &ids);
        let message = message_of(&outcome);
        assert_eq!(
            outcome,
            SubmitOutcome::Unconfirmed {
                message_id: message.clone(),
                cause: AmbiguousCause::Timeout,
                recovery: PromptRecoveryAction::ReconcileByMessageId,
            }
        );
        assert_eq!(engine.sent_ids().len(), 1, "never resent automatically");
        let snapshot = sessions.snapshot();
        assert_eq!(snapshot.drafts[&a].text, TEXT);
        assert_eq!(snapshot.latest[&a], message);
        assert_eq!(
            snapshot.unsettled().map(|record| record.submission.message_id.clone()).collect::<Vec<_>>(),
            [message]
        );
        assert!(snapshot.admitted.is_empty());
    }
}

#[test]
fn user_retry_after_unconfirmed_reuses_the_message_id_and_appears_once() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Transport)], ReconcileOutcome::StillUnknown);
    let first = message_of(&submit(&mut sessions, &a, &engine, &ids));
    // The user presses send again on the unchanged draft: same message id, engine dedupes.
    engine.answer_next(PromptAdmission::Admitted);
    let retry = submit(&mut sessions, &a, &engine, &ids);
    assert_eq!(message_of(&retry), first);
    assert_eq!(engine.sent_ids(), vec![first.clone(), first.clone()]);
    assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![first]);
    assert!(sessions.snapshot().submissions.is_empty());
    assert!(!sessions.snapshot().drafts.contains_key(&a));
}

#[test]
fn ac08_late_admission_keeps_the_new_unadmitted_draft() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Transport)], ReconcileOutcome::StillUnknown);
    let message = message_of(&submit(&mut sessions, &a, &engine, &ids));
    // While the stream is down the user keeps typing a new draft.
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::from("下一条：再加一张图表") }).unwrap();
    // The stream recovers and reports the admission, twice (replay).
    let settled = Command::AdmissionSettled { message_id: message.clone(), admission: PromptAdmission::Admitted };
    sessions.apply(settled.clone()).unwrap();
    sessions.apply(settled).unwrap();
    let snapshot = sessions.snapshot();
    assert_eq!(snapshot.admitted[&session("ses_1")], vec![message], "the same input appears once");
    assert_eq!(snapshot.drafts[&a].text, "下一条：再加一张图表", "the new draft is kept");
    assert!(snapshot.submissions.is_empty());
    assert_eq!(engine.sent_ids().len(), 1);
}

#[test]
fn reconcile_probes_read_only_by_message_id() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::ServerError)], ReconcileOutcome::StillUnknown);
    let message = message_of(&submit(&mut sessions, &a, &engine, &ids));
    assert_eq!(sessions.reconcile(&message, &engine), Ok(ReconcileOutcome::StillUnknown));
    assert_eq!(sessions.snapshot().drafts[&a].text, TEXT);
    engine.set_probe(ReconcileOutcome::Accepted);
    assert_eq!(sessions.reconcile(&message, &engine), Ok(ReconcileOutcome::Accepted));
    assert!(!sessions.snapshot().drafts.contains_key(&a));
    assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![message.clone()]);
    // Reconciling an admitted message again is idempotent and does not probe.
    let probes = engine.probe_count();
    assert_eq!(sessions.reconcile(&message, &engine), Ok(ReconcileOutcome::Accepted));
    assert_eq!(engine.probe_count(), probes);
    assert_eq!(engine.sent_ids().len(), 1, "reconciliation never sends");
    let unknown = MessageId::new("msg_unknown").unwrap();
    assert_eq!(sessions.reconcile(&unknown, &engine), Err(DomainError::UnknownSubmission));
}

#[test]
fn new_content_after_unconfirmed_mints_a_new_id_and_keeps_the_old_one_reconcilable() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let old = message_of(&submit(&mut sessions, &a, &engine, &ids));
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::from("换一个问题") }).unwrap();
    engine.answer_next(PromptAdmission::Admitted);
    let new = message_of(&submit(&mut sessions, &a, &engine, &ids));
    assert_ne!(new, old);
    assert_eq!(sessions.snapshot().unsettled().count(), 1, "the old unconfirmed send is still tracked");
    sessions
        .apply(Command::AdmissionSettled { message_id: old.clone(), admission: PromptAdmission::Admitted })
        .unwrap();
    assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![new, old]);
}

#[test]
fn superseded_refusal_is_dropped_and_retry_after_refusal_reuses_the_id() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new(
        [definite(DefiniteSendError::SelectionFailed), definite(DefiniteSendError::Conflict)],
        ReconcileOutcome::Absent,
    );
    let first = message_of(&submit(&mut sessions, &a, &engine, &ids));
    let again = message_of(&submit(&mut sessions, &a, &engine, &ids));
    assert_eq!(again, first, "unchanged content keeps its id after a definite refusal");
    assert_eq!(
        sessions.snapshot().submissions[&first].state,
        SubmissionState::Rejected { error: DefiniteSendError::Conflict }
    );
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::from("改正后的输入") }).unwrap();
    let corrected = message_of(&submit(&mut sessions, &a, &engine, &ids));
    assert_ne!(corrected, first);
    assert!(!sessions.snapshot().submissions.contains_key(&first), "nothing left to reconcile for a refusal");
}

#[test]
fn new_session_draft_records_the_admitted_message_under_the_minted_session() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, None);
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Transport)], ReconcileOutcome::Accepted);
    let SubmitOutcome::Admitted { session_id: Some(minted), message_id, .. } = submit(&mut sessions, &a, &engine, &ids)
    else {
        panic!("expected admission");
    };
    assert_eq!(engine.sent.lock().unwrap()[0].session_id, Some(minted.clone()));
    assert_eq!(engine.probed.lock().unwrap().as_slice(), [(minted.clone(), message_id.clone())]);
    assert_eq!(sessions.snapshot().admitted[&minted], vec![message_id]);
}

/// One nobody heard of is asked for before each further attempt, also when those between were refused.
#[test]
fn a_refusal_says_nothing_of_the_attempt_before_it() {
    let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
    write_draft(&mut sessions, &chat, TEXT);
    let mut seen = Vec::new();
    for answer in [
        definite(DefiniteSendError::Conflict),
        ambiguous(AmbiguousCause::Timeout),
        definite(DefiniteSendError::Conflict),
        definite(DefiniteSendError::Conflict),
        PromptAdmission::Admitted,
    ] {
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let message = sent.submission().message_id.clone();
        seen.push((message.as_str().to_owned(), sent.is_unclear));
        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&message, answer.into()).unwrap();
    }
    let first = seen[0].0.clone();
    assert_eq!(seen, [false, false, true, true, true].map(|is_unclear| (first.clone(), is_unclear)));
}

/// An id is for one chat: what came back is the same message there and another one elsewhere.
#[test]
fn what_came_back_keeps_its_id_only_for_the_chat_it_went_to() {
    let elsewhere = CanonicalDirectory::new("/Users/a/other").unwrap();
    for is_admitted in [true, false] {
        let (mut sessions, ids, slot) = (SessionService::new(), SequentialIdMint::default(), key(1, None));
        let press = |sessions: &mut SessionService, key: &DraftKey, directory: &CanonicalDirectory| {
            let sent =
                sessions.prepare_prompt_submission(key, directory.clone(), PromptOrigin::Composer, &ids).unwrap();
            let submission = sent.submission().clone();
            sessions.begin_prompt_submission(sent);
            submission
        };
        write_draft(&mut sessions, &slot, "first");
        let first = press(&mut sessions, &slot, &dir());
        write_draft(&mut sessions, &slot, "second");
        let second = press(&mut sessions, &slot, &elsewhere);
        assert_ne!(first.session_id, second.session_id);
        sessions.settle_prompt_submission(&first.message_id, ambiguous(AmbiguousCause::Timeout).into()).unwrap();
        let answer = if is_admitted { PromptAdmission::Admitted } else { definite(DefiniteSendError::Conflict) };
        sessions.settle_prompt_submission(&second.message_id, answer.into()).unwrap();
        // The new chat of this window became the one the second message began.
        let chat = if is_admitted { DraftKey { session: second.session_id.clone(), ..slot } } else { slot };
        let again = press(&mut sessions, &chat, &dir());
        let expected = if is_admitted { second.session_id } else { first.session_id };
        assert_eq!(
            (again.text.as_str(), again.message_id == first.message_id, again.session_id),
            ("first", !is_admitted, expected)
        );
    }

    // Also in another window, where something else was to begin a chat.
    let (mut sessions, ids, slots) = (SessionService::new(), SequentialIdMint::default(), [key(1, None), key(2, None)]);
    sessions.apply(Command::UnsentRead { texts: crate::unsent::UnsentTexts::default() }).unwrap();
    let answers = [definite(DefiniteSendError::Conflict), ambiguous(AmbiguousCause::Timeout)];
    let engine = ScriptedEngine::new(answers, ReconcileOutcome::StillUnknown);
    for (slot, text) in [(&slots[1], "other"), (&slots[0], "first")] {
        write_draft(&mut sessions, slot, text);
        submit(&mut sessions, slot, &engine, &ids);
    }
    sessions.apply(Command::EditDraft { key: slots[1].clone(), text: String::new() }).unwrap();
    sessions.apply(Command::SetDraftAttachments { key: slots[1].clone(), attachments: Vec::new() }).unwrap();
    sessions.apply(Command::WindowClosed { window: slots[0].window }).unwrap();
    sessions.apply(Command::ChatShown { key: slots[1].clone() }).unwrap();
    submit(&mut sessions, &slots[1], &engine, &ids);
    let sent = engine.sent.lock().unwrap();
    let is_same = |last: usize| {
        (&sent[last].text, &sent[last].message_id, &sent[last].session_id)
            == (&sent[1].text, &sent[1].message_id, &sent[1].session_id)
    };
    assert_eq!((sent.len(), is_same(0), is_same(2)), (3, false, true), "{sent:?}");
}

#[test]
fn settlement_events_follow_the_outcome_and_unknown_ids_are_refused() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let a = key(1, Some("ses_1"));
    write_draft(&mut sessions, &a, TEXT);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let message = message_of(&submit(&mut sessions, &a, &engine, &ids));
    sessions
        .apply(Command::AdmissionSettled { message_id: message.clone(), admission: ambiguous(AmbiguousCause::Timeout) })
        .unwrap();
    assert_eq!(
        sessions.snapshot().submissions[&message].state,
        SubmissionState::Unconfirmed { cause: AmbiguousCause::Timeout }
    );
    sessions
        .apply(Command::AdmissionSettled {
            message_id: message.clone(),
            admission: definite(DefiniteSendError::Conflict),
        })
        .unwrap();
    assert_eq!(
        sessions.snapshot().submissions[&message].state,
        SubmissionState::Rejected { error: DefiniteSendError::Conflict }
    );
    assert_eq!(sessions.snapshot().drafts[&a].text, TEXT);
    let unknown = MessageId::new("msg_unknown").unwrap();
    assert_eq!(
        sessions.apply(Command::AdmissionSettled { message_id: unknown, admission: PromptAdmission::Admitted }),
        Err(DomainError::UnknownSubmission)
    );
}
