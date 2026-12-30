//! What begins a turn without a message of its own, among the presses of its chat, and what was pressed of the
//! extensions, before whatever is sent after it.

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptDelivery;

use super::*;
use crate::outgoing::RetryWait;
use crate::{Command, EngineControl, OutgoingStep, SendNow, SendWaits, SessionService};

fn summary(chat: &str) -> EngineControl {
    EngineControl::Compact { session: session(chat), directory: dir(), tier: None }
}

fn now(chat: &str) -> EngineControl {
    let (key, item) = (key(1, Some(chat)), InboxItemId::new("msg_queued").unwrap());
    let (session, directory) = (session(chat), dir());
    EngineControl::SendNow(SendNow { key, session, directory, item, tier: None, is_chosen: false, is_kept: false })
}

/// Whatever goes out now, by its chat and whether it is a summary.
fn going(sessions: &mut SessionService) -> Vec<(String, bool)> {
    std::iter::from_fn(|| sessions.next_turn())
        .map(|(_, control)| (control.place_in().unwrap().to_string(), matches!(control, EngineControl::Compact { .. })))
        .collect()
}

fn message(sessions: &mut SessionService, ids: &SequentialIdMint, chat: &str) -> MessageId {
    let slot = key(1, Some(chat));
    sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("hello") }).unwrap();
    let how = PromptDelivery::Queue;
    sessions.prepare_outgoing_submission(&slot, (None, None, true), dir(), how, ids, &[]).unwrap()
}

/// In one chat a summary waits for the message before it, and the message behind it for the summary. What was pressed
/// in another chat, and a message that waits for the user, hold up neither.
#[test]
fn what_begins_a_turn_keeps_its_place_in_its_chat_and_waits_for_no_other() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let first = message(&mut sessions, &ids, "ses_1");
    let revert = EngineControl::Unrevert { session: session("ses_1") };
    assert!(!sessions.turn_asked(None, &revert), "nothing is before it that it could overtake");
    assert!([summary("ses_1"), summary("ses_2"), revert.clone()].iter().all(|it| sessions.turn_asked(None, it)));
    let last = message(&mut sessions, &ids, "ses_1");
    let follows = |sessions: &SessionService| {
        [&first, &last].map(|id| sessions.snapshot().follows_a_turn(&sessions.snapshot().outgoing[id]))
    };
    assert_eq!(going(&mut sessions), [(String::from("ses_2"), true)]);
    assert_eq!(follows(&sessions), [false, true]);

    sessions.snapshot.outgoing.get_mut(&first).unwrap().retry_at_ms = Some(RetryWait::UntilUser);
    assert_eq!(going(&mut sessions), [(String::from("ses_1"), true)], "and what is behind it waits");
    sessions.turn_answered(&summary("ses_1"), Ok(()));
    assert_eq!((going(&mut sessions), follows(&sessions)), (vec![(String::from("ses_1"), false)], [false, true]));
    sessions.turn_answered(&revert, Ok(()));
    assert_eq!((going(&mut sessions), follows(&sessions)), (Vec::new(), [false, false]));
}

/// A message goes to an engine that has what was pressed of the extensions before it, so it waits for that, in whichever
/// chat it is, and says so. One that was sent before does not. A press that ended while the chats were put aside for a
/// clear that did not come off holds nobody up after it.
#[test]
fn a_message_waits_for_what_was_pressed_of_the_extensions_before_it_and_for_nothing_since() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let first = message(&mut sessions, &ids, "ses_1");
    sessions.change_begins(7);
    let second = message(&mut sessions, &ids, "ses_2");
    sessions.change_begins(8);
    let last = message(&mut sessions, &ids, "ses_3");
    let waits = |sessions: &SessionService| {
        let snapshot = sessions.snapshot();
        [(&first, "ses_1"), (&second, "ses_2"), (&last, "ses_3")].map(|(id, chat)| {
            (
                snapshot.has_to_follow(&snapshot.outgoing[id], true),
                snapshot.waits_in(&key(1, Some(chat)), true).unwrap(),
            )
        })
    };
    let (goes, stays) = ((false, SendWaits::Engine), (true, SendWaits::Extensions));
    assert_eq!(waits(&sessions), [goes, stays, stays]);
    sessions.change_ended(7);
    assert_eq!(waits(&sessions), [goes, goes, stays]);

    let mut since = SessionService::new();
    since.goes_on_since_clear(&mut sessions, false);
    since.change_ended(8);
    sessions.go_on_after(since);
    let next = message(&mut sessions, &ids, "ses_4");
    assert!(!sessions.snapshot().has_to_follow(&sessions.snapshot().outgoing[&next], true));
}

/// An engine runs and the disk does not take the message, so it waits for the disk, however often that is tried, and says
/// so until something is written there.
#[test]
fn a_message_the_disk_does_not_take_says_that_it_waits_for_that() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let id = message(&mut sessions, &ids, "ses_1");
    let engine = Some(EngineGeneration::new(1));
    let waits = |sessions: &SessionService| sessions.snapshot().waits_in(&key(1, Some("ses_1")), true);
    let save = OutgoingStep::Save { id: id.clone(), for_engine: engine };
    let mut seen = vec![waits(&sessions)];
    for is_written in [false, false, true, false] {
        sessions.begin_outgoing_step(&save);
        seen.push(waits(&sessions));
        sessions.settle_outgoing_save(&id, engine, is_written, 0);
        seen.push(waits(&sessions));
    }
    sessions.unsent_is_kept(None);
    seen.push(waits(&sessions));
    let (engine, disk) = (Some(SendWaits::Engine), Some(SendWaits::Disk));
    assert_eq!(seen, [engine, engine, disk, disk, disk, disk, engine, engine, disk, engine]);
}

#[test]
fn a_message_that_is_sent_now_goes_before_those_that_wait() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    message(&mut sessions, &ids, "ses_1");
    assert!(sessions.turn_asked(None, &now("ses_1")));
    assert_eq!(going(&mut sessions), [(String::from("ses_1"), false)]);
}
