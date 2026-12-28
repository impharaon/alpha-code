//! What begins a turn without a message of its own, among the presses of its chat.

use codepuppy_contracts::entities::InboxItemId;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptDelivery;

use super::*;
use crate::outgoing::RetryWait;
use crate::{Command, EngineControl, SendNow, SessionService};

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
    sessions.turn_answered(&summary("ses_1"));
    assert_eq!((going(&mut sessions), follows(&sessions)), (vec![(String::from("ses_1"), false)], [false, true]));
    sessions.turn_answered(&revert);
    assert_eq!((going(&mut sessions), follows(&sessions)), (Vec::new(), [false, false]));
}

#[test]
fn a_message_that_is_sent_now_goes_before_those_that_wait() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    message(&mut sessions, &ids, "ses_1");
    assert!(sessions.turn_asked(None, &now("ses_1")));
    assert_eq!(going(&mut sessions), [(String::from("ses_1"), false)]);
}
