//! The chats this host knows, for a window to go back to one: every chat it sent to or opened, and those
//! the engine keeps of earlier, each with the folder it is in. A chat is named by what the user said first
//! in it, and by the name the engine gave it as long as that is not known here.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};

use crate::Snapshot;
use crate::timeline::{MessageRole, PartContent};

/// The longest name of a chat, in characters.
const TITLE_CHARS: usize = 80;

/// One chat of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownChat {
    pub directory: CanonicalDirectory,
    /// The first words this host sent there: its name until the engine reports what was said.
    sent: Option<String>,
    /// Grows with every chat this host sends to or opens: the highest was used last. `None` for one it only
    /// heard of from the engine.
    used: Option<u64>,
    /// What the engine says of it.
    listed: Option<ListedChat>,
}

impl KnownChat {
    /// Whether this host sent to it or opened it.
    pub(crate) const fn was_used(&self) -> bool {
        self.used.is_some()
    }
}

/// A chat as the engine keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedChat {
    pub session: SessionId,
    /// The name the engine gave it; `None` when it has none.
    pub title: Option<String>,
    /// When something last happened there, in milliseconds since 1970.
    pub updated_ms: u64,
}

/// A chat to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatEntry {
    pub session: SessionId,
    /// `None` for one the engine keeps without a name.
    pub title: Option<String>,
}

/// The first line of `text` that says anything, cut to the length of a name.
fn title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut characters = line.chars();
    let title: String = characters.by_ref().take(TITLE_CHARS).collect();
    Some(if characters.next().is_some() { title + "…" } else { title })
}

impl Snapshot {
    /// The chats in `directory` whose name has every word of `query`: those used here, the last one first,
    /// then those of earlier, the latest first. A chat of which nothing is known yet is not listed.
    pub fn chats_in(&self, directory: &CanonicalDirectory, query: &str) -> Vec<ChatEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut chats: Vec<_> = self
            .chats
            .iter()
            .filter(|(_, chat)| &chat.directory == directory)
            .filter_map(|(session, chat)| {
                let title = self.name_of(session, chat);
                if title.is_none() && chat.listed.is_none() {
                    return None;
                }
                let name = title.as_deref().unwrap_or_default().to_lowercase();
                let last = (chat.used, chat.listed.as_ref().map(|listed| listed.updated_ms));
                let entry = ChatEntry { session: session.clone(), title };
                words.iter().all(|word| name.contains(word.as_str())).then_some((last, entry))
            })
            .collect();
        chats.sort_by_key(|(last, _)| std::cmp::Reverse(*last));
        chats.into_iter().map(|(_, entry)| entry).collect()
    }

    /// The name of the chat `session`; `None` for one that has none or that this host does not know.
    pub fn chat_name(&self, session: &SessionId) -> Option<String> {
        self.name_of(session, self.chats.get(session)?)
    }

    fn name_of(&self, session: &SessionId, chat: &KnownChat) -> Option<String> {
        let named = || chat.listed.as_ref().and_then(|listed| title(listed.title.as_deref()?));
        self.first_said(session).or_else(|| chat.sent.clone()).or_else(named)
    }

    /// What the user said first in `session`, or the first file sent there without a word.
    fn first_said(&self, session: &SessionId) -> Option<String> {
        let messages = self.timeline(session)?.from_the_first();
        let said = messages.filter(|message| message.role == MessageRole::User).flat_map(|user| &user.parts);
        let of_part = |content: &PartContent| match content {
            PartContent::Text(text) => title(&text.text),
            PartContent::Attachment(file) => file.filename.as_deref().and_then(title),
            _ => None,
        };
        said.map(|part| &part.content).find_map(of_part)
    }

    /// The chat `session` in `directory` was used just now, by sending `text` if there is any.
    pub(crate) fn chat_used(&mut self, session: SessionId, directory: CanonicalDirectory, text: Option<&str>) {
        let used = self.chats.values().filter_map(|chat| chat.used).max().map_or(0, |last| last.saturating_add(1));
        let (before, listed) = self.chats.remove(&session).map_or((None, None), |chat| (chat.sent, chat.listed));
        let sent = before.or_else(|| text.and_then(title));
        self.chats.insert(session, KnownChat { directory, sent, used: Some(used), listed });
    }

    /// The chats of `since` that were used are, in that order, the ones used last.
    pub(crate) fn chats_used_since(&mut self, since: BTreeMap<SessionId, KnownChat>) {
        let mut used: Vec<_> = since.into_iter().filter(|(_, chat)| chat.was_used()).collect();
        used.sort_by_key(|(_, chat)| chat.used);
        for (session, chat) in used {
            self.chat_used(session, chat.directory, chat.sent.as_deref());
        }
    }

    /// `listed` are all the chats the engine keeps in `directory`. One it no longer has stays only when it
    /// was used here: the engine may have taken it since it was asked.
    pub(crate) fn chats_listed(&mut self, directory: &CanonicalDirectory, listed: Vec<ListedChat>) {
        self.chats.retain(|_, chat| &chat.directory != directory || chat.was_used());
        for chat in listed {
            let session = chat.session.clone();
            let unused = || KnownChat { directory: directory.clone(), sent: None, used: None, listed: None };
            self.chats.entry(session).or_insert_with(unused).listed = Some(chat);
        }
    }
}
