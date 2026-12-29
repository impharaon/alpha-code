//! What the user has the application ask the assistant for them. Its message is made once the folder it goes to was looked
//! up, and the press takes along what any press on send does: the sign-in it is of, and so who pays, and the model. It
//! becomes what a message becomes that was pressed then and waited since: under another sign-in it is in the composer of
//! its chat to be sent, and it goes out on no other model.

use codepuppy_contracts::entities::{AccountEpoch, MessageId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};

use crate::left_by_another::AccountSeen;
use crate::{AttachmentRef, Draft, DraftKey, SessionService};

/// The model a message goes out on with its variant, and whether that is decided.
pub type ModelChoice = (Option<EngineModelRef>, Option<ReasoningVariantId>, bool);

/// A question the user pressed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    text: String,
    files: Vec<AttachmentRef>,
    /// The sign-in it was pressed under; `None` while nobody knew of one.
    under: Option<AccountEpoch>,
    /// `None` where no model could answer as it was pressed.
    runs_on: Option<ModelChoice>,
}

impl Question {
    pub(crate) fn draft(&self) -> Draft {
        let (model, variant, _) = self.runs_on.clone().unwrap_or_default();
        Draft { text: self.text.clone(), attachments: self.files.clone(), model, variant, ..Draft::default() }
    }
}

impl SessionService {
    /// The user presses for `text` with `files` now, where a new chat goes on `model` with that variant. `may_run` says
    /// whether that can answer; `None` while nobody knows.
    pub fn press_to_ask(
        &self,
        (text, files): (String, Vec<AttachmentRef>),
        (model, variant): (Option<EngineModelRef>, Option<ReasoningVariantId>),
        may_run: Option<bool>,
    ) -> Question {
        let runs_on = (may_run != Some(false)).then(|| (model, variant, may_run.is_some()));
        Question { text, files, under: self.sign_in(), runs_on }
    }

    /// Whether `again` was pressed for while `before` waits, which asks the same and is still to go out.
    pub fn is_asked_already(&self, before: &Question, again: &Question) -> bool {
        (&before.text, &before.files) == (&again.text, &again.files) && self.is_of_this_sign_in(before)
    }

    /// Whether what is asked from the composer of `key` was a message with its press already. Whatever is in its way by
    /// now, it is in its own chat then.
    pub fn is_sent_by_its_press(&self, key: &DraftKey) -> bool {
        self.asked_from(key).is_some_and(|asks| asks.runs_on.is_some() || !self.is_of_this_sign_in(asks))
    }

    /// What it goes out on.
    pub(crate) fn pressed_with(&self, key: &DraftKey) -> Option<ModelChoice> {
        self.asked_from(key)?.runs_on.clone()
    }

    /// The message `id` was made of what is asked from the composer of `key`, if anything is.
    pub(crate) fn is_made_of_question(&mut self, key: &DraftKey, id: &MessageId) {
        let is_over = self.asked_from(key).is_some_and(|asks| !self.is_of_this_sign_in(asks));
        if let Some(lifted) = self.lifted.as_mut().filter(|_| is_over) {
            lifted.comes_back = Some(id.clone());
        }
    }

    /// The sign-in is over that the message `id` was pressed under, and nothing of it went out.
    pub(crate) fn was_of_another_sign_in(&mut self, id: &MessageId) {
        self.returned_queued.extend(self.snapshot.outgoing.get(id).map(|rec| rec.key.clone()));
        self.finish_outgoing_return_to_draft(id);
    }

    fn asked_from(&self, key: &DraftKey) -> Option<&Question> {
        self.lifted.as_ref().filter(|lifted| lifted.key == *key)?.asks.as_ref()
    }

    const fn sign_in(&self) -> Option<AccountEpoch> {
        match &self.account_seen {
            AccountSeen::Known(here) => Some(here.epoch),
            AccountSeen::NotYet | AccountSeen::Unread => None,
        }
    }

    /// What was pressed before anybody knew who is signed in is of whoever that turned out to be.
    fn is_of_this_sign_in(&self, asks: &Question) -> bool {
        asks.under.or(self.first_sign_in) == self.sign_in()
    }
}
