//! The chats this host knows, for a window to go back to one: every chat it sent to or opened, with the
//! folder it is in. A chat is named by what the user said first in it.

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};

use crate::Snapshot;
use crate::timeline::{MessageRole, PartContent};

/// The longest name of a chat, in characters.
const TITLE_CHARS: usize = 80;

/// One chat this host sent to or opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownChat {
    pub directory: CanonicalDirectory,
    /// The first words this host sent there: its name until the engine reports what was said.
    sent: Option<String>,
    /// Grows with every chat that is used: the highest was used last.
    used: u64,
}

/// A chat to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatEntry {
    pub session: SessionId,
    pub title: String,
}

/// The first line of `text` that says anything, cut to the length of a name.
fn title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut characters = line.chars();
    let title: String = characters.by_ref().take(TITLE_CHARS).collect();
    Some(if characters.next().is_some() { title + "…" } else { title })
}

impl Snapshot {
    /// The chats in `directory` whose name has every word of `query`, the one used last first. A chat of
    /// which nothing is known yet has no name and is not listed.
    pub fn chats_in(&self, directory: &CanonicalDirectory, query: &str) -> Vec<ChatEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut chats: Vec<(u64, ChatEntry)> = self
            .chats
            .iter()
            .filter(|(_, chat)| &chat.directory == directory)
            .filter_map(|(session, chat)| {
                let title = self.chat_title(session).or_else(|| chat.sent.clone())?;
                let name = title.to_lowercase();
                let entry = ChatEntry { session: session.clone(), title };
                words.iter().all(|word| name.contains(word.as_str())).then_some((chat.used, entry))
            })
            .collect();
        chats.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
        chats.into_iter().map(|(_, entry)| entry).collect()
    }

    /// What the user said first in `session`, or the first file sent there without a word.
    fn chat_title(&self, session: &SessionId) -> Option<String> {
        let messages = self.timeline(session).map_or(&[][..], |timeline| timeline.messages());
        let said = messages.iter().filter(|message| message.role == MessageRole::User).flat_map(|user| &user.parts);
        let of_part = |content: &PartContent| match content {
            PartContent::Text(text) => title(&text.text),
            PartContent::Attachment(file) => file.filename.as_deref().and_then(title),
            _ => None,
        };
        said.map(|part| &part.content).find_map(of_part)
    }

    /// The chat `session` in `directory` was used just now, by sending `text` if there is any.
    pub(crate) fn chat_used(&mut self, session: SessionId, directory: CanonicalDirectory, text: Option<&str>) {
        let used = self.chats.values().map(|chat| chat.used).max().map_or(0, |last| last.saturating_add(1));
        let before = self.chats.remove(&session).and_then(|chat| chat.sent);
        let sent = before.or_else(|| text.and_then(title));
        self.chats.insert(session, KnownChat { directory, sent, used });
    }
}
