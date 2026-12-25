//! Active turn dock: queue-to-steer promotion while busy, idempotent stop, settlement on idle.

use codepuppy_contracts::entities::{InboxItemId, TurnId};
use codepuppy_contracts::session::PromptDelivery;

use super::session;
use super::timeline::live;
use crate::dock::{CancelQueuedRequest, DockEffect, DockRefusal, InboxEvent, QueuedPrompt};
use crate::service::SessionService;
use crate::timeline::{ExecutionStatus, LiveOutcome, TimelineEvent};
use crate::{Command, DomainError, SessionEffect};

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
        item: QueuedPrompt { id: item("in_1"), text: String::from("再补一张图"), delivery: PromptDelivery::Queue },
    };
    sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::Inbox(enqueued)));
    sessions
}

#[test]
fn steering_needs_a_running_turn_and_is_requested_once() {
    let mut sessions = queued_session();
    let steer = Command::RequestSteer { session: session("ses_1"), item: item("in_1") };
    assert_eq!(sessions.apply(steer.clone()), Err(DomainError::Dock(DockRefusal::NotRunning)));
    sessions.apply_live_event(session("ses_1"), live(1, 2, TimelineEvent::ExecutionStarted { turn_id: Some(turn()) }));
    sessions.apply(steer.clone()).unwrap();
    sessions.apply(steer.clone()).unwrap();
    assert_eq!(
        sessions.take_effects(),
        [SessionEffect::Dock(DockEffect::SetDelivery {
            session: session("ses_1"),
            item: item("in_1"),
            delivery: PromptDelivery::Steer,
        })],
        "a second press while the first is in flight sends nothing"
    );
    let changed = InboxEvent::DeliveryChanged { id: item("in_1"), delivery: PromptDelivery::Steer };
    sessions.apply_live_event(session("ses_1"), live(1, 3, TimelineEvent::Inbox(changed)));
    let dock = sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().clone();
    assert_eq!(dock.queue()[0].delivery, PromptDelivery::Steer);
    assert!(!dock.steer_requested(&item("in_1")));
    assert_eq!(sessions.apply(steer), Err(DomainError::Dock(DockRefusal::AlreadySteering)));
    let unknown = Command::RequestSteer { session: session("ses_1"), item: item("in_x") };
    assert_eq!(sessions.apply(unknown), Err(DomainError::Dock(DockRefusal::UnknownItem)));
    let elsewhere = Command::RequestSteer { session: session("ses_2"), item: item("in_1") };
    assert_eq!(sessions.apply(elsewhere), Err(DomainError::UnknownSession));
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
fn idle_settles_requests_for_items_that_left() {
    let mut sessions = queued_session();
    sessions.apply_live_event(session("ses_1"), live(1, 2, TimelineEvent::ExecutionStarted { turn_id: None }));
    sessions.apply(Command::RequestSteer { session: session("ses_1"), item: item("in_1") }).unwrap();
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 3, TimelineEvent::Inbox(InboxEvent::Delivered { id: item("in_1") })),
    );
    sessions.apply_live_event(session("ses_1"), live(1, 4, TimelineEvent::ExecutionIdle));
    let dock = sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().clone();
    assert!(dock.queue().is_empty());
    assert!(!dock.steer_requested(&item("in_1")));
    assert_eq!(status(&sessions), ExecutionStatus::Idle);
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
