//! What the plugins of a chat hear of the user: that nobody has the chat before them any more (`SessionEnd`), and that
//! something in it waits for them (`Notification`). The extension in the engine runs what a plugin has for that, and
//! sees no window.
//!
//! A chat is over for its plugins once its window went on to another one or has none. A window that is closed leaves
//! nothing: what goes on there goes on without it, until the application ends. Nor is a chat over that is still at work.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{SessionId, WindowId};

use crate::{SessionService, Snapshot};

/// Why a chat is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatLeft {
    /// Its window shows another one.
    ForAnother,
    /// Its window shows none, or it is about to be deleted.
    ForNone,
    /// The account it was in is signed out.
    SignedOut,
}

/// What of the user a chat waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatWaits {
    /// They have to allow this.
    Permission(String),
    /// A connector asked them this.
    Answer(String),
    /// It is done with what they said last.
    NextMessage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatNews {
    Left(ChatLeft),
    /// `occurrence` names what waits: the same is told once.
    Waits {
        for_what: ChatWaits,
        occurrence: String,
    },
}

/// What the plugins of `session` hear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsOfChat {
    pub session: SessionId,
    /// What the chat is called.
    pub title: Option<String>,
    pub news: ChatNews,
}

/// The chats somebody has before them, and those somebody left that are at work yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attended {
    seen: BTreeMap<WindowId, SessionId>,
    left: BTreeMap<SessionId, ChatLeft>,
}

impl Snapshot {
    /// Whether anything is under way in `session`: a turn of it or of who works for it, what it was told to run, or a
    /// message to it.
    fn is_busy(&self, session: &SessionId) -> bool {
        let goes_to_it = |sent: &crate::OutgoingRecord| sent.submission.session_id.as_ref() == Some(session);
        self.is_at_work(session) || self.call_in(session).is_some() || self.outgoing.values().any(goes_to_it)
    }

    fn news_of(&self, session: SessionId, news: ChatNews) -> NewsOfChat {
        NewsOfChat { title: self.chat_name(&session), session, news }
    }
}

impl SessionService {
    /// Every window has the chat `now` names for it. Returns the chats that are over since this was said last.
    pub fn windows_have(&mut self, now: &BTreeMap<WindowId, Option<SessionId>>) -> Vec<NewsOfChat> {
        let attended = &mut self.attended;
        for (window, before) in std::mem::take(&mut attended.seen) {
            match now.get(&window) {
                Some(Some(after)) if *after != before => attended.left.insert(before, ChatLeft::ForAnother),
                Some(None) => attended.left.insert(before, ChatLeft::ForNone),
                _ => None,
            };
        }
        let has_one = now.iter().filter_map(|(window, session)| Some((*window, session.clone()?)));
        attended.seen = has_one.collect();
        let snapshot = &self.snapshot;
        let is_over = |session: &SessionId| !snapshot.is_busy(session);
        attended.left.retain(|session, _| !attended.seen.values().any(|seen| seen == session));
        let over: Vec<_> = attended.left.keys().filter(|session| is_over(session)).cloned().collect();
        let left = over.into_iter().filter_map(|session| attended.left.remove_entry(&session));
        left.map(|(session, why)| snapshot.news_of(session, ChatNews::Left(why))).collect()
    }

    /// Everybody leaves every chat with the account, also one that is at work: its engine ends.
    pub fn account_leaves(&mut self) -> Vec<NewsOfChat> {
        let Attended { seen, left } = std::mem::take(&mut self.attended);
        let mut over: Vec<_> = seen.into_values().chain(left.into_keys()).collect();
        over.sort();
        over.dedup();
        over.into_iter().map(|session| self.snapshot.news_of(session, ChatNews::Left(ChatLeft::SignedOut))).collect()
    }

    /// `session` is deleted: whoever does that tells its plugins before.
    pub(crate) fn nobody_attends(&mut self, session: &SessionId) {
        self.attended.left.remove(session);
        self.attended.seen.retain(|_, seen| seen != session);
    }

    /// `session` waits `for_what`, which is called `occurrence`.
    pub fn waits(&self, session: SessionId, for_what: ChatWaits, occurrence: &str) -> NewsOfChat {
        self.snapshot.news_of(session, ChatNews::Waits { for_what, occurrence: occurrence.to_owned() })
    }
}
