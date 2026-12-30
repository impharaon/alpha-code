//! Active turn dock: queue-to-steer promotion while busy, idempotent stop, settlement on idle.

use codepuppy_contracts::entities::{InboxItemId, TurnId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};

use super::timeline::{live, mid};
use super::{ScriptedEngine, dir, key, session};
use crate::dock::{CancelQueuedRequest, DockEffect, DockRefusal, InboxEvent, QueuedPrompt, SendNow};
use crate::prompt::PromptOrigin;
use crate::service::SessionService;
use crate::timeline::{ExecutionStatus, LiveOutcome, MessageRole, TimelineEvent};
use crate::{Command, ControlFailure, DomainError, ReconcileOutcome, SessionEffect};

fn item(id: &str) -> InboxItemId {
    InboxItemId::new(id).unwrap()
}

fn turn() -> TurnId {
    TurnId::new("turn_9").unwrap()
}

fn status(sessions: &SessionService) -> ExecutionStatus {
    sessions.snapshot().timeline(&session("ses_1")).unwrap().status().clone()
}

/// `ses_1` with one queued follow-up, idle.
fn queued_session() -> SessionService {
    let mut sessions = SessionService::new();
    let enqueued = InboxEvent::Enqueued {
        item: QueuedPrompt {
            id: item("in_1"),
            text: String::from("再补一张图"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        },
    };
    sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::Inbox(enqueued)));
    sessions
}

fn asks(id: &str) -> Command {
    Command::SendNow { key: key(1, Some("ses_1")), directory: dir(), item: item(id) }
}

/// What the window asks the engine for by one press on `in_1`.
fn asked(sessions: &mut SessionService) -> Option<SendNow> {
    sessions.apply(asks("in_1")).unwrap();
    match &sessions.take_effects()[..] {
        [] => None,
        [SessionEffect::Dock(DockEffect::SendNow(request))] => Some(request.clone()),
        other => panic!("{other:?}"),
    }
}

fn answer(sessions: &mut SessionService, request: SendNow, result: Result<(), ControlFailure>) {
    sessions.apply(Command::SendNowAnswered { request, result }).unwrap();
}

/// The first message in the queue of a new chat waits for nothing. It does for a turn, and behind what was said before.
#[test]
fn a_chat_begins_with_the_first_message_in_its_queue_while_nothing_runs_or_was_said() {
    let begins_with = |sessions: &SessionService| {
        let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
        timeline.begins_with().map(|first| first.id.clone())
    };
    let mut sessions = queued_session();
    assert_eq!(begins_with(&sessions), Some(item("in_1")));
    sessions.apply_live_event(session("ses_1"), live(1, 2, TimelineEvent::ExecutionStarted { turn_id: Some(turn()) }));
    assert_eq!(begins_with(&sessions), None);

    let mut sessions = queued_session();
    let said = TimelineEvent::MessageStarted { message_id: mid("msg_1"), role: MessageRole::User, turn_id: None };
    sessions.apply_live_event(session("ses_1"), live(1, 2, said));
    assert_eq!((status(&sessions), begins_with(&sessions)), (ExecutionStatus::Idle, None));
}

/// While a turn runs, once a stop left it waiting, and also when it steers already and waits for the next step.
#[test]
fn a_waiting_message_can_be_sent_at_once_whatever_the_chat_does() {
    let steers = InboxEvent::DeliveryChanged { id: item("in_1"), delivery: PromptDelivery::Steer };
    let mut sessions = queued_session();
    for (seq, event) in [
        TimelineEvent::ExecutionStarted { turn_id: Some(turn()) },
        TimelineEvent::ExecutionInterrupted,
        TimelineEvent::Inbox(steers),
    ]
    .into_iter()
    .enumerate()
    {
        sessions.apply_live_event(session("ses_1"), live(1, seq as u64 + 2, event));
        let request = asked(&mut sessions).unwrap();
        let (key, session) = (key(1, Some("ses_1")), session("ses_1"));
        let (directory, item) = (dir(), item("in_1"));
        let expected = SendNow { key, session, directory, item, tier: None, is_chosen: false, is_kept: false };
        assert_eq!(request, expected);
        answer(&mut sessions, request, Ok(()));
    }
    assert_eq!(sessions.apply(asks("in_x")), Err(DomainError::Dock(DockRefusal::UnknownItem)));
    let elsewhere = Command::SendNow { key: key(1, Some("ses_2")), directory: dir(), item: item("in_1") };
    assert_eq!(sessions.apply(elsewhere), Err(DomainError::UnknownSession));
}

/// The queue is read again after a failure. A message that is still in it can be sent like before.
#[test]
fn a_message_is_asked_for_once_until_the_engine_has_answered() {
    let mut sessions = queued_session();
    sessions.apply_live_event(session("ses_1"), live(1, 2, TimelineEvent::ExecutionStarted { turn_id: Some(turn()) }));
    let request = asked(&mut sessions).unwrap();
    assert_eq!(asked(&mut sessions), None, "the first press is on its way");
    answer(&mut sessions, request, Err(ControlFailure::Unconfirmed));
    assert!(asked(&mut sessions).is_some(), "it failed, and the message still waits");
}

/// A message of this application that was sent now can still be taken from the queue by somebody else: then it is nowhere.
#[test]
fn a_message_sent_at_once_and_deleted_elsewhere_is_gone() {
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: Some(turn()) }));
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("waits") }).unwrap();
    let (engine, ids) =
        (ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Accepted), SequentialIdMint::default());
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let id = item(sessions.snapshot().outgoing.keys().next().unwrap().as_str());
    let waits = QueuedPrompt {
        id: id.clone(),
        text: String::from("waits"),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    };
    sessions.apply_live_event(session("ses_1"), live(1, 2, TimelineEvent::Inbox(InboxEvent::Enqueued { item: waits })));
    sessions.apply(asks(id.as_str())).unwrap();
    let effects = sessions.take_effects();
    let [SessionEffect::Dock(DockEffect::SendNow(request))] = effects.as_slice() else { panic!("{effects:?}") };
    assert!(request.is_kept);
    answer(&mut sessions, request.clone(), Ok(()));
    sessions.apply_live_event(session("ses_1"), live(1, 3, TimelineEvent::Inbox(InboxEvent::Cancelled { id })));
    let snapshot = sessions.snapshot();
    assert_eq!((snapshot.outgoing.len(), snapshot.on_its_way(&chat).len()), (0, 0));
}

/// The press submits what the window shows, like that of the send button. Until the engine has taken it the tier
/// is only chosen, and what another window chose is not submitted here. The tier is named each time: an engine that
/// took the place of another one knows of none.
#[test]
fn a_message_sent_at_once_runs_in_the_tier_that_shows() {
    let mut sessions = queued_session();
    let (chat, other) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    for (key, tier) in [(&chat, PermissionTier::ReadOnly), (&other, PermissionTier::FullUnsandboxed)] {
        sessions.apply(Command::SelectTier { key: key.clone(), tier }).unwrap();
    }
    let request = asked(&mut sessions).unwrap();
    assert_eq!((request.tier, request.is_chosen), (Some(PermissionTier::ReadOnly), true));
    answer(&mut sessions, request, Err(ControlFailure::Refused));
    assert!(sessions.snapshot().chosen_tiers.contains_key(&chat));
    let request = asked(&mut sessions).unwrap();
    assert_eq!((request.tier, request.is_chosen), (Some(PermissionTier::ReadOnly), true), "it is still not submitted");
    answer(&mut sessions, request, Ok(()));
    assert!(!sessions.snapshot().chosen_tiers.contains_key(&chat));
    let shown = |key| sessions.snapshot().tier(key);
    assert_eq!((shown(&chat), shown(&other)), (Some(PermissionTier::ReadOnly), Some(PermissionTier::FullUnsandboxed)));
    let request = asked(&mut sessions).unwrap();
    assert_eq!((request.tier, request.is_chosen), (Some(PermissionTier::ReadOnly), false), "the chat has it by now");
}

#[test]
fn stop_is_idempotent_and_late_frames_of_the_stopped_turn_do_not_restart_it() {
    let mut sessions = queued_session();
    let stop = Command::RequestStop { session: session("ses_1") };
    assert_eq!(sessions.apply(stop.clone()), Err(DomainError::Dock(DockRefusal::NotRunning)));
    sessions.apply_live_event(session("ses_1"), live(1, 5, TimelineEvent::ExecutionStarted { turn_id: Some(turn()) }));
    sessions.apply(stop.clone()).unwrap();
    sessions.apply(stop.clone()).unwrap();
    assert_eq!(
        sessions.take_effects(),
        [SessionEffect::Dock(DockEffect::Interrupt { session: session("ses_1"), turn_id: Some(turn()) })]
    );
    assert_eq!(status(&sessions), ExecutionStatus::Stopping);

    assert_eq!(
        sessions.apply_live_event(session("ses_1"), live(1, 7, TimelineEvent::ExecutionInterrupted)),
        LiveOutcome::Applied
    );
    assert_eq!(status(&sessions), ExecutionStatus::Idle);
    let late = TimelineEvent::ExecutionStarted { turn_id: Some(turn()) };
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 6, late)), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(status(&sessions), ExecutionStatus::Idle);
    // The next turn still runs, until its engine ends.
    let next = TimelineEvent::ExecutionStarted { turn_id: Some(TurnId::new("turn_10").unwrap()) };
    sessions.apply_live_event(session("ses_1"), live(1, 8, next));
    assert!(matches!(status(&sessions), ExecutionStatus::Running { .. }));
    sessions.apply_live_event(session("ses_1"), live(1, 9, TimelineEvent::ExecutionCutOff));
    assert_eq!(status(&sessions), ExecutionStatus::CutOff);
    assert_eq!(sessions.apply(stop), Err(DomainError::Dock(DockRefusal::NotRunning)));
}

#[test]
fn a_queued_item_is_withdrawn_through_the_session_domain() {
    let mut sessions = queued_session();
    // Idle or running, a queued item can be withdrawn; the queue only changes on the engine's report.
    let request = sessions.request_cancel_queued(&session("ses_1"), &item("in_1")).unwrap();
    assert_eq!(request, CancelQueuedRequest { session: session("ses_1"), item: item("in_1") });
    assert_eq!(sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue().len(), 1);
    assert!(sessions.take_effects().is_empty(), "the request is returned, not queued as an effect");
    assert_eq!(
        sessions.request_cancel_queued(&session("ses_1"), &item("in_x")),
        Err(DomainError::Dock(DockRefusal::UnknownItem))
    );
    assert_eq!(sessions.request_cancel_queued(&session("ses_2"), &item("in_1")), Err(DomainError::UnknownSession));

    sessions.apply_live_event(
        session("ses_1"),
        live(1, 2, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item("in_1") })),
    );
    assert!(sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue().is_empty());
    assert_eq!(
        sessions.request_cancel_queued(&session("ses_1"), &item("in_1")),
        Err(DomainError::Dock(DockRefusal::UnknownItem)),
        "a withdrawn item cannot be withdrawn again"
    );
}
