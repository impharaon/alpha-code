//! The chats this host knows, for a window to go back to one: every chat it sent to or opened, and those
//! the engine keeps of earlier, each with the folder it is in. A chat has the name the engine keeps, which is
//! what the user called it, and until it has one it is named by what the user said first in it.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::Snapshot;
use crate::projects::ChatListing;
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
    /// It has its name from here, for a message that is to begin it.
    is_to_begin: bool,
}

/// A chat that has its name from here and that no engine has named yet, as the disk keeps it: no other list has it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Unproven {
    pub(crate) directory: CanonicalDirectory,
    /// What was to be said first there, as far as that has words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sent: Option<String>,
}

impl KnownChat {
    /// Whether this host sent to it or opened it.
    pub(crate) const fn was_used(&self) -> bool {
        self.used.is_some()
    }

    /// Whether anything is known of it that a list could show.
    pub(crate) const fn is_shown(&self) -> bool {
        self.listed.is_some() || self.sent.is_some() || self.is_to_begin
    }

    /// What the disk is to have of it until an engine names it.
    fn unproven(&self) -> Option<Unproven> {
        let is_from_here = self.is_to_begin && !self.is_listed();
        is_from_here.then(|| Unproven { directory: self.directory.clone(), sent: self.sent.clone() })
    }

    /// Whether the engine named it.
    pub(crate) const fn is_listed(&self) -> bool {
        self.listed.is_some()
    }

    /// The project of the engine it belongs to.
    pub(crate) fn project(&self) -> Option<&str> {
        self.listed.as_ref()?.project.as_deref()
    }

    /// When something last happened there, by what the engine says.
    pub(crate) fn updated(&self) -> Option<UtcTimestamp> {
        let updated = i64::try_from(self.listed.as_ref()?.updated_ms).unwrap_or(i64::MAX);
        Some(UtcTimestamp::from_epoch_millis(updated))
    }

    /// Its place among others: one of just now that the engine has not listed yet is the last.
    pub(crate) fn last(&self) -> (u64, Option<u64>) {
        (self.listed.as_ref().map_or(u64::MAX, |listed| listed.updated_ms), self.used)
    }
}

/// Whether the engine made `title` up for a chat that has no name.
fn is_made_up(title: &str) -> bool {
    title == "Untitled" || title.starts_with("New session - ")
}

/// A chat as the engine keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedChat {
    pub session: SessionId,
    /// The name the engine keeps; `None` when it has none.
    pub title: Option<String>,
    /// When something last happened there, in milliseconds since 1970.
    pub updated_ms: u64,
    pub directory: CanonicalDirectory,
    /// The project of the engine it belongs to.
    pub project: Option<String>,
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
                if title.is_none() && !chat.is_shown() {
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

    /// The name of the chat `session`, or what the subagent that works in it was sent out to do; `None` for one
    /// that has none or that this host does not know.
    pub fn chat_name(&self, session: &SessionId) -> Option<String> {
        match self.helper(session) {
            Some(helper) => helper.title.clone(),
            None => self.name_of(session, self.chats.get(session)?),
        }
    }

    fn name_of(&self, session: &SessionId, chat: &KnownChat) -> Option<String> {
        let named = chat.listed.as_ref().and_then(|listed| listed.title.as_deref()).filter(|name| !is_made_up(name));
        named.and_then(title).or_else(|| self.first_said(session)).or_else(|| chat.sent.clone())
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
        self.used_just_now(session, directory, text, false);
    }

    /// The chat `session` in `directory` has its name from here: the message that says `first` is to begin it.
    pub(crate) fn chat_is_to_begin(&mut self, session: SessionId, directory: CanonicalDirectory, first: &str) {
        self.used_just_now(session, directory, Some(first), true);
    }

    fn used_just_now(
        &mut self,
        session: SessionId,
        directory: CanonicalDirectory,
        text: Option<&str>,
        is_from_here: bool,
    ) {
        let used = self.chats.values().filter_map(|chat| chat.used).max().map_or(0, |last| last.saturating_add(1));
        let before = self.chats.remove(&session);
        let is_to_begin = is_from_here || before.as_ref().is_some_and(|chat| chat.is_to_begin);
        let (before, listed) = before.map_or((None, None), |chat| (chat.sent, chat.listed));
        let sent = before.or_else(|| text.and_then(title));
        self.chats.insert(session, KnownChat { directory, sent, used: Some(used), listed, is_to_begin });
        self.chats_changed();
    }

    /// The chats are others than before: so is their order, and what the disk is to have of those no engine has named.
    fn chats_changed(&mut self) {
        self.projects.arrange(&self.chats);
        let unproven = self.chats.iter().filter_map(|(session, chat)| Some((session.clone(), chat.unproven()?)));
        self.unsent.unproven = unproven.collect();
    }

    /// The first message of the new chat `session` did not go out, and no other of it did.
    pub(crate) fn chat_not_begun(&mut self, session: &SessionId) {
        if !self.submissions.values().any(|sent| sent.submission.session_id.as_ref() == Some(session)) {
            self.chat_unused(session);
        }
    }

    /// Nothing was said in `session`, which no engine has. The list is without it.
    pub(crate) fn chat_unused(&mut self, session: &SessionId) {
        if self.chats.get(session).is_some_and(|chat| !chat.is_listed()) {
            self.chats.remove(session);
            self.last_agents.remove(session);
            self.last_models.remove(session);
            self.chats_changed();
        }
    }

    /// The chats of `since` that were used are, in that order, the ones used last.
    pub(crate) fn chats_used_since(&mut self, since: BTreeMap<SessionId, KnownChat>) {
        let mut used: Vec<_> = since.into_iter().filter(|(_, chat)| chat.was_used()).collect();
        used.sort_by_key(|(_, chat)| chat.used);
        for (session, chat) in used {
            self.used_just_now(session, chat.directory, chat.sent.as_deref(), chat.is_to_begin);
        }
    }

    /// Whether the chat `session` was here and is not any more: it was deleted or put away.
    pub fn is_gone(&self, session: &SessionId) -> bool {
        self.gone.contains(session)
    }

    /// `listing` is everything the engine keeps. A chat it had and does not have any more is gone; one it never
    /// named stays when it was used here: the engine may have taken it since it was asked.
    pub(crate) fn chats_listed(&mut self, listing: ChatListing) {
        let ChatListing { projects, chats, default_folder } = listing;
        let mut before = std::mem::take(&mut self.chats);
        for chat in chats {
            let (session, directory) = (chat.session.clone(), chat.directory.clone());
            self.gone.remove(&session);
            let (sent, used) = before.remove(&session).map_or((None, None), |known| (known.sent, known.used));
            self.chats.insert(session, KnownChat { directory, sent, used, listed: Some(chat), is_to_begin: false });
        }
        for (session, chat) in before {
            if chat.listed.is_some() {
                self.gone.insert(session);
            } else if chat.was_used() {
                self.chats.insert(session, chat);
            }
        }
        self.projects.listed(projects, default_folder);
        self.chats_changed();
    }

    /// The chat `session` is called `name` from now on.
    pub(crate) fn chat_renamed(&mut self, session: &SessionId, name: String) {
        if let Some(listed) = self.chats.get_mut(session).and_then(|chat| chat.listed.as_mut()) {
            listed.title = Some(name);
        }
    }

    /// The engine does not have the chat `session` any more, or the user put it away.
    pub(crate) fn chat_gone(&mut self, session: &SessionId) {
        self.gone.insert(session.clone());
        self.helpers.remove(session);
        self.commands.retain(|_, of| &of.chat != session);
        self.tiers_asked.retain(|asked| &asked.session != session);
        self.turns.retain(|asked| asked.control.place_in() != Some(session));
        if self.chats.remove(session).is_some() {
            self.chats_changed();
        }
    }
}
