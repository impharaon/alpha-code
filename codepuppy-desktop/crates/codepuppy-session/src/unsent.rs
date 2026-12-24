//! The texts that were typed and not sent: one for each chat, and one for the new chat whatever its
//! folder. They outlive the application and are there again where a chat is shown for the first time in a
//! window. Only words: a mention or a file is chosen again.
//!
//! A text is kept until it is on its way to the engine and again when the engine did not take it, so what
//! was sent never comes back. The last window that typed in a chat has the say.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::SessionId;
use serde::{Deserialize, Serialize};

use crate::{DraftKey, Snapshot, SubmissionState};

/// `v` of the document this build reads and writes.
const VERSION: u32 = 1;

/// The unsent text of each chat; `None` is the new chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnsentTexts(BTreeMap<Option<SessionId>, String>);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_chat: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    chats: BTreeMap<SessionId, String>,
}

impl UnsentTexts {
    /// What the document `bytes` keeps. One that cannot be read keeps nothing.
    pub fn decode(bytes: &[u8]) -> Self {
        let read = serde_json::from_slice(bytes).ok().filter(|document: &Document| document.v == VERSION);
        let Document { new_chat, chats, .. } = read.unwrap_or_default();
        let texts = chats.into_iter().map(|(session, text)| (Some(session), text));
        Self(texts.chain(new_chat.map(|text| (None, text))).filter(|(_, text)| !text.is_empty()).collect())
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
        self.0.get(&chat.cloned()).map(String::as_str)
    }

    fn keep(&mut self, chat: Option<SessionId>, text: &str) {
        if text.is_empty() {
            self.0.remove(&chat);
        } else {
            self.0.insert(chat, text.to_owned());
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

impl Snapshot {
    /// Keeps what is typed and not on its way in the draft of `key` as the unsent text of its chat.
    pub(crate) fn keep_unsent(&mut self, key: &DraftKey) {
        let text = self.drafts.get(key).map_or("", |draft| draft.text.as_str());
        let is_sending = self
            .latest_submission(key)
            .is_some_and(|sent| sent.state == SubmissionState::Sending && sent.confirmed.text == text);
        self.unsent.keep(key.session.clone(), if is_sending { "" } else { text });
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
    pub(crate) fn unsent_for(&self, key: &DraftKey, shown: &mut ShownChats) -> Option<String> {
        if !shown.is_read || !shown.shown.insert(key.clone()) {
            return None;
        }
        let is_typed = |of: &DraftKey| self.drafts.get(of).is_some_and(|draft| !draft.text.is_empty());
        let is_elsewhere = key.session.is_none() && self.drafts.keys().any(|of| of.session.is_none() && is_typed(of));
        if is_typed(key) || is_elsewhere {
            return None;
        }
        self.unsent.of(key.session.as_ref()).map(str::to_owned)
    }
}
