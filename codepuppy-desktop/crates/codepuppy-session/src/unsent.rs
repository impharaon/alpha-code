//! The texts that were typed and not sent: one for each chat, and one for the new chat whatever its
//! folder. They outlive the application and are there again where a chat is shown for the first time in a
//! window, with what they mention. An attached file, which only the draft shows, is chosen again.
//!
//! A text is kept until it is on its way to the engine and again when the engine did not take it, so what
//! was sent never comes back. The last window that typed in a chat has the say: what becomes of a message
//! counts for the text it was sent from and for nothing that was typed later.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::SessionId;
use serde::{Deserialize, Serialize};

use crate::composer::{Mention, mentioned_in};
use crate::{Draft, DraftKey, Snapshot, SubmissionState};

/// `v` of the document this build reads and writes.
const VERSION: u32 = 2;

/// A text and what it mentions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UnsentText {
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mentions: Vec<Mention>,
}

impl UnsentText {
    fn of(draft: &Draft) -> Self {
        let mentions = mentioned_in(&draft.text, &draft.mentions).into_iter().map(|(_, mention)| mention.clone());
        Self { text: draft.text.clone(), mentions: mentions.collect() }
    }
}

/// The unsent text of each chat; `None` is the new chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnsentTexts(BTreeMap<Option<SessionId>, UnsentText>);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_chat: Option<UnsentText>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    chats: BTreeMap<SessionId, UnsentText>,
}

impl UnsentTexts {
    /// What the document `bytes` keeps. One that cannot be read keeps nothing.
    pub fn decode(bytes: &[u8]) -> Self {
        let read = serde_json::from_slice(bytes).ok().filter(|document: &Document| document.v == VERSION);
        let Document { new_chat, chats, .. } = read.unwrap_or_default();
        let texts = chats.into_iter().map(|(session, text)| (Some(session), text));
        Self(texts.chain(new_chat.map(|text| (None, text))).filter(|(_, unsent)| !unsent.text.is_empty()).collect())
    }

    pub fn encode(&self) -> Vec<u8> {
        let (new_chat, chats): (Vec<_>, Vec<_>) = self.0.iter().partition(|(chat, _)| chat.is_none());
        let document = Document {
            v: VERSION,
            new_chat: new_chat.first().map(|(_, text)| (*text).clone()),
            chats: chats.into_iter().filter_map(|(chat, text)| Some((chat.clone()?, text.clone()))).collect(),
        };
        // Strings and their names always have a form in JSON.
        serde_json::to_vec(&document).unwrap_or_default()
    }

    pub fn of(&self, chat: Option<&SessionId>) -> Option<&str> {
        self.0.get(&chat.cloned()).map(|unsent| unsent.text.as_str())
    }

    pub(crate) fn forget(&mut self, chat: SessionId) {
        self.0.remove(&Some(chat));
    }

    fn keep(&mut self, chat: Option<SessionId>, draft: &Draft) {
        if draft.text.is_empty() {
            self.0.remove(&chat);
        } else {
            self.0.insert(chat, UnsentText::of(draft));
        }
    }
}

/// Which chats a window showed since the kept texts are known.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShownChats {
    /// The texts of earlier runs were read.
    is_read: bool,
    shown: BTreeSet<DraftKey>,
}

/// Which text of a chat is the newest. Every text that is typed gets a number; the draft it is in, the message
/// sent from it and what is kept of its chat go by that.
#[derive(Clone, Debug, Default)]
pub(crate) struct TypedTexts {
    last: u64,
    /// The text in each draft.
    drafts: BTreeMap<DraftKey, u64>,
    /// The text each chat was left with, also when there is nothing of it any more. One of an earlier run has no
    /// number yet and is older than all.
    chats: BTreeMap<Option<SessionId>, u64>,
}

impl TypedTexts {
    /// The user typed what is in the draft of `key`.
    pub(crate) fn typed(&mut self, key: &DraftKey) {
        self.last += 1;
        self.drafts.insert(key.clone(), self.last);
    }

    /// The draft of `key` was given what is kept of its chat.
    pub(crate) fn given(&mut self, key: DraftKey) {
        let kept = self.chats.get(&key.session).copied().unwrap_or_default();
        self.drafts.insert(key, kept);
    }

    /// The draft of `from` is that of `to` now.
    pub(crate) fn moved(&mut self, from: &DraftKey, to: &DraftKey) {
        if let Some(text) = self.of(from) {
            self.drafts.insert(to.clone(), text);
        }
    }

    pub(crate) fn discarded(&mut self, key: &DraftKey) {
        self.drafts.remove(key);
    }

    /// The number of the text in the draft of `key`, if one was ever typed there.
    pub(crate) fn of(&self, key: &DraftKey) -> Option<u64> {
        self.drafts.get(key).copied()
    }
}

impl Snapshot {
    /// Keeps what is typed and not on its way in the draft of `key` as the unsent text of its chat.
    pub(crate) fn keep_unsent(&mut self, key: &DraftKey, typed: &mut TypedTexts) {
        let draft = self.drafts.get(key).cloned().unwrap_or_default();
        let is_sending = self
            .latest_submission(key)
            .is_some_and(|sent| sent.state == SubmissionState::Sending && sent.confirmed.text == draft.text);
        let kept = if is_sending { Draft::default() } else { draft };
        self.keep_text(&key.session, typed.of(key), &kept, typed);
    }

    /// The text `number` of `chat` is that of `draft` now, unless a newer one is kept there. A chat that is gone gets none.
    pub(crate) fn keep_text(
        &mut self,
        chat: &Option<SessionId>,
        number: Option<u64>,
        draft: &Draft,
        typed: &mut TypedTexts,
    ) {
        let Some(number) = number.filter(|number| typed.chats.get(chat).is_none_or(|kept| kept <= number)) else {
            return;
        };
        typed.chats.insert(chat.clone(), number);
        if draft.text.is_empty() || !chat.as_ref().is_some_and(|session| self.is_gone(session)) {
            self.unsent.keep(chat.clone(), draft);
        }
    }

    /// `texts` were kept by an earlier run. What was typed in a chat since goes first.
    pub(crate) fn unsent_read(&mut self, texts: UnsentTexts, shown: &mut ShownChats) {
        shown.is_read = true;
        for (chat, text) in texts.0 {
            self.unsent.0.entry(chat).or_insert(text);
        }
    }

    /// The unsent text for the draft of `key`, whose window shows its chat now: only the first time, and
    /// only while nothing is typed there. The one of the new chat goes to one new chat at a time.
    pub(crate) fn unsent_for(&self, key: &DraftKey, shown: &mut ShownChats) -> Option<UnsentText> {
        if !shown.is_read || !shown.shown.insert(key.clone()) {
            return None;
        }
        let is_typed = |of: &DraftKey| self.drafts.get(of).is_some_and(|draft| !draft.text.is_empty());
        let is_elsewhere = key.session.is_none() && self.drafts.keys().any(|of| of.session.is_none() && is_typed(of));
        if is_typed(key) || is_elsewhere {
            return None;
        }
        self.unsent.0.get(&key.session).cloned()
    }
}
