//! When a chat is over for its plugins, and that they hear it once.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptDelivery;

use super::timeline::live;
use super::{dir, key, session};
use crate::attended::{ChatLeft, ChatNews, ChatWaits, NewsOfChat};
use crate::service::SessionService;
use crate::timeline::TimelineEvent;
use crate::{ChatListing, Command, Helper, ListedChat};

fn chats() -> SessionService {
    let mut sessions = SessionService::new();
    for chat in ["ses_1", "ses_2"] {
        sessions.apply(Command::ChatOpened { session: session(chat), directory: dir() }).unwrap();
    }
    sessions
}

/// The windows, from the first on, have these chats now. Returns what is over.
fn have(sessions: &mut SessionService, chats: &[Option<&str>]) -> Vec<(String, ChatLeft)> {
    let window = |at: usize| WindowId::new(u64::try_from(at).unwrap() + 1);
    let now = chats.iter().enumerate().map(|(at, chat)| (window(at), chat.map(session))).collect::<BTreeMap<_, _>>();
    over(sessions.windows_have(&now))
}

fn over(news: Vec<NewsOfChat>) -> Vec<(String, ChatLeft)> {
    let left = news.into_iter().map(|of| match of.news {
        ChatNews::Left(why) => (of.session.as_str().to_owned(), why),
        waits @ ChatNews::Waits { .. } => panic!("{waits:?}"),
    });
    left.collect()
}

fn left(chat: &str, why: ChatLeft) -> Vec<(String, ChatLeft)> {
    vec![(chat.to_owned(), why)]
}

#[test]
fn a_chat_is_over_once_no_window_has_it() {
    let mut sessions = chats();
    assert_eq!(have(&mut sessions, &[Some("ses_1"), Some("ses_1")]), []);
    assert_eq!(have(&mut sessions, &[Some("ses_2"), Some("ses_1")]), [], "the other window has it");
    assert_eq!(have(&mut sessions, &[Some("ses_2"), None]), left("ses_1", ChatLeft::ForNone));
    assert_eq!(have(&mut sessions, &[Some("ses_2"), None]), [], "it is told once");
    assert_eq!(have(&mut sessions, &[Some("ses_1"), None]), left("ses_2", ChatLeft::ForAnother));
    // One window takes the chat from the other.
    assert_eq!(have(&mut sessions, &[None, Some("ses_1")]), []);

    // A window that is closed leaves nothing, and one that is opened again has it as before.
    assert_eq!(have(&mut sessions, &[]), []);
    assert_eq!(have(&mut sessions, &[Some("ses_1")]), []);

    // The engine ends a deleted chat itself.
    sessions.apply(Command::ChatGone { session: session("ses_1"), is_deleted: true }).unwrap();
    assert_eq!(have(&mut sessions, &[None]), []);
}

#[test]
fn a_chat_that_is_at_work_is_over_when_that_is_done() {
    let mut sessions = chats();
    let turns = |sessions: &mut SessionService, id: &str, at: u64, event: TimelineEvent| {
        sessions.apply_live_event(session(id), live(1, at, event));
    };
    let starts = || TimelineEvent::ExecutionStarted { turn_id: None };
    have(&mut sessions, &[Some("ses_1")]);

    // Its message is on its way, then it answers, then a subagent of it goes on.
    let chat = key(1, Some("ses_1"));
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("go") }).unwrap();
    let (choice, ids) = ((None, None, true), SequentialIdMint::default());
    sessions.prepare_outgoing_submission(&chat, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), []);
    turns(&mut sessions, "ses_1", 1, starts());
    let helper = Helper { session: session("ses_a"), works_for: session("ses_1"), title: None };
    sessions.apply(Command::HelperFound(helper)).unwrap();
    turns(&mut sessions, "ses_a", 1, starts());
    sessions.snapshot.outgoing.clear();
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), []);
    turns(&mut sessions, "ses_1", 2, TimelineEvent::ExecutionIdle);
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), []);
    turns(&mut sessions, "ses_a", 2, TimelineEvent::ExecutionIdle);
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), left("ses_1", ChatLeft::ForAnother));

    // Whoever comes back in between left nothing.
    turns(&mut sessions, "ses_2", 1, starts());
    assert_eq!(have(&mut sessions, &[None]), []);
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), []);
    turns(&mut sessions, "ses_2", 2, TimelineEvent::ExecutionIdle);
    assert_eq!(have(&mut sessions, &[Some("ses_2")]), []);
}

/// With the account the engine goes, and nothing goes on in it.
#[test]
fn every_chat_is_over_with_its_account() {
    let mut sessions = chats();
    have(&mut sessions, &[Some("ses_1"), Some("ses_1")]);
    sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
    have(&mut sessions, &[Some("ses_2"), Some("ses_2")]);
    let all = ["ses_1", "ses_2"].map(|chat| (chat.to_owned(), ChatLeft::SignedOut));
    assert_eq!(over(sessions.account_leaves()), all);
    assert_eq!(over(sessions.account_leaves()), []);
}

#[test]
fn what_a_chat_waits_for_is_told_with_its_name() {
    let mut sessions = chats();
    let title = Some(String::from("The report"));
    let listed = ListedChat { session: session("ses_1"), title, updated_ms: 1, directory: dir(), project: None };
    sessions.apply(Command::ChatsListed(ChatListing { chats: vec![listed], ..ChatListing::default() })).unwrap();
    let asks = || ChatWaits::Permission(String::from("Run a command"));
    let news = sessions.waits(session("ses_1"), asks(), "per_1");
    let waits = ChatNews::Waits { for_what: asks(), occurrence: String::from("per_1") };
    assert_eq!(news, NewsOfChat { session: session("ses_1"), title: Some(String::from("The report")), news: waits });
}
