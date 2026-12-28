//! Who works for whom: what a subagent does and asks belongs to the chat at the end of its line.

use super::timeline::live;
use super::{dir, session};
use crate::dock::{DockEffect, DockRefusal};
use crate::service::SessionService;
use crate::timeline::{ExecutionStatus, TimelineEvent};
use crate::{Command, DomainError, Helper, SessionEffect};

fn found(sessions: &mut SessionService, id: &str, works_for: &str, title: Option<&str>) {
    let title = title.map(str::to_owned);
    let helper = Helper { session: session(id), works_for: session(works_for), title };
    sessions.apply(Command::HelperFound(helper)).unwrap();
}

/// `ses_1` with a subagent, one of that, and `ses_2` with one of its own.
fn chats() -> SessionService {
    let mut sessions = SessionService::new();
    for chat in ["ses_1", "ses_2"] {
        sessions.apply(Command::ChatOpened { session: session(chat), directory: dir() }).unwrap();
    }
    found(&mut sessions, "ses_a", "ses_1", Some("Looks for the cause"));
    found(&mut sessions, "ses_b", "ses_a", Some("Reads the log"));
    found(&mut sessions, "ses_c", "ses_2", None);
    sessions
}

fn starts(sessions: &mut SessionService, id: &str, at: u64) {
    sessions.apply_live_event(session(id), live(1, at, TimelineEvent::ExecutionStarted { turn_id: None }));
}

fn ends(sessions: &mut SessionService, id: &str, at: u64) {
    sessions.apply_live_event(session(id), live(1, at, TimelineEvent::ExecutionIdle));
}

fn at_work(sessions: &SessionService, chat: &str) -> Vec<String> {
    let chat = session(chat);
    let all = sessions.snapshot().helpers_at_work(&chat);
    all.map(|helper| helper.session.as_str().to_owned()).collect()
}

#[test]
fn a_subagent_belongs_to_the_chat_at_the_end_of_its_line() {
    let mut sessions = chats();
    let chat_of = |sessions: &SessionService, id: &str| sessions.snapshot().chat_of(&session(id)).as_str().to_owned();
    for (id, chat) in
        [("ses_1", "ses_1"), ("ses_a", "ses_1"), ("ses_b", "ses_1"), ("ses_c", "ses_2"), ("ses_x", "ses_x")]
    {
        assert_eq!(chat_of(&sessions, id), chat, "{id}");
    }
    let is_in = |id: &str, chat: &str| sessions.snapshot().is_in_chat(&session(id), &session(chat));
    assert!(is_in("ses_b", "ses_1") && is_in("ses_b", "ses_a") && is_in("ses_b", "ses_b"));
    assert!(!is_in("ses_1", "ses_a") && !is_in("ses_b", "ses_2") && !is_in("ses_c", "ses_1"));

    // It is called what the engine says last, and one that says nothing takes no name away.
    let title = |sessions: &SessionService| sessions.snapshot().helper(&session("ses_a")).unwrap().title.clone();
    found(&mut sessions, "ses_a", "ses_1", None);
    assert_eq!(title(&sessions).as_deref(), Some("Looks for the cause"));
    sessions.apply(Command::ChatRenamed { session: session("ses_a"), name: String::from("The cause") }).unwrap();
    assert_eq!(title(&sessions).as_deref(), Some("The cause"));
    sessions.apply(Command::ChatGone { session: session("ses_a"), is_deleted: true }).unwrap();
    assert_eq!((title_of_gone(&sessions), chat_of(&sessions, "ses_b").as_str()), (None, "ses_a"));

    // What the engine says wrong ends nowhere, but it ends.
    found(&mut sessions, "ses_2", "ses_c", None);
    assert!(sessions.snapshot().is_in_chat(&session("ses_c"), &session("ses_2")));
}

/// The engine lets subagents work for each other as deep as its configuration says. Every one of them is of its chat, and
/// the last one keeps it at work.
#[test]
fn a_subagent_belongs_to_its_chat_however_long_the_line_is() {
    const LAST: usize = 40;
    let mut sessions = SessionService::new();
    sessions.apply(Command::ChatOpened { session: session("ses_0"), directory: dir() }).unwrap();
    (1..=LAST).for_each(|at| found(&mut sessions, &format!("ses_{at}"), &format!("ses_{}", at - 1), None));
    let last = format!("ses_{LAST}");
    starts(&mut sessions, &last, 1);
    let chat = sessions.snapshot().chat_of(&session(&last)).as_str().to_owned();
    assert_eq!((chat.as_str(), at_work(&sessions, "ses_0")), ("ses_0", vec![last]));
}

fn title_of_gone(sessions: &SessionService) -> Option<Helper> {
    sessions.snapshot().helper(&session("ses_a")).cloned()
}

/// The turn of the chat is over before the work of its subagents is.
#[test]
fn a_chat_is_at_work_as_long_as_a_subagent_of_it_is() {
    let mut sessions = chats();
    let is_running = |sessions: &SessionService, chat: &str| sessions.snapshot().is_at_work(&session(chat));
    starts(&mut sessions, "ses_1", 1);
    starts(&mut sessions, "ses_a", 2);
    ends(&mut sessions, "ses_1", 3);
    starts(&mut sessions, "ses_b", 4);
    assert_eq!(
        (at_work(&sessions, "ses_1"), at_work(&sessions, "ses_2")),
        (vec!["ses_a".into(), "ses_b".into()], vec![])
    );
    assert_eq!(at_work(&sessions, "ses_a"), ["ses_b"], "what it does itself is not done by a subagent");
    assert!(is_running(&sessions, "ses_1") && !is_running(&sessions, "ses_2"));
    ends(&mut sessions, "ses_a", 5);
    assert!(is_running(&sessions, "ses_1"));
    ends(&mut sessions, "ses_b", 6);
    assert!(!is_running(&sessions, "ses_1"));
}

/// One press ends the turn of the chat and all that works for it, also when that turn is over already.
#[test]
fn a_stop_ends_the_subagents_with_the_turn_that_sent_them_out() {
    let mut sessions = chats();
    let stop =
        |sessions: &mut SessionService| sessions.apply(Command::RequestStop { session: session("ses_1") }).map(|_| ());
    let whole = [SessionEffect::Dock(DockEffect::Interrupt { session: session("ses_1"), turn_id: None })];
    let status = |sessions: &SessionService, id: &str| {
        sessions.snapshot().timeline(&session(id)).map(|timeline| timeline.status().clone())
    };
    starts(&mut sessions, "ses_c", 1);
    for (is_over, at) in [(false, 10), (true, 20)] {
        for id in ["ses_1", "ses_a", "ses_b"] {
            starts(&mut sessions, id, at);
        }
        if is_over {
            ends(&mut sessions, "ses_1", at + 1);
        }
        stop(&mut sessions).unwrap();
        stop(&mut sessions).unwrap();
        assert_eq!(sessions.take_effects(), whole, "it is asked for once");
        for helper in ["ses_a", "ses_b"] {
            assert_eq!(status(&sessions, helper), Some(ExecutionStatus::Stopping), "{helper}");
        }
        assert!(
            matches!(status(&sessions, "ses_c"), Some(ExecutionStatus::Running { .. })),
            "it works for another chat"
        );
        for id in ["ses_1", "ses_a", "ses_b"] {
            ends(&mut sessions, id, at + 2);
        }
    }
    assert_eq!(stop(&mut sessions), Err(DomainError::Dock(DockRefusal::NotRunning)));
}
