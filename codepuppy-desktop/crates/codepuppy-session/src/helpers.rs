//! Who works for whom. A subagent works in a session of its own, which the engine keeps under the one that sent it
//! out (`parentID`), and goes on after the turn that did so. What it asks the user, that it is at work and the stop
//! that ends it belong to the chat it works for, however many subagents stand between the two.

use codepuppy_contracts::entities::SessionId;

use crate::dock::{DockEffect, DockRefusal, request_stop};
use crate::timeline::SessionTimeline;
use crate::{DomainError, Snapshot};

/// A session that works for another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helper {
    pub session: SessionId,
    /// The one that sent it out: a chat, or a subagent itself.
    pub works_for: SessionId,
    /// What it was sent out to do, in the words of who did.
    pub title: Option<String>,
}

impl Snapshot {
    /// `session` and behind it the ones it works for, up to the one that works for none.
    fn line<'a>(&'a self, session: &'a SessionId) -> impl Iterator<Item = &'a SessionId> {
        let next = |session: &&'a SessionId| self.helpers.get(*session).map(|helper| &helper.works_for);
        // One that leads back to itself has no more in it than there are.
        std::iter::successors(Some(session), next).take(self.helpers.len() + 1)
    }

    /// The chat that `session` belongs to: itself, unless it works for another one.
    pub fn chat_of<'a>(&'a self, session: &'a SessionId) -> &'a SessionId {
        self.line(session).last().unwrap_or(session)
    }

    /// Whether what `session` does is done in `chat`: it is that chat, or works for it.
    pub fn is_in_chat(&self, session: &SessionId, chat: &SessionId) -> bool {
        self.line(session).any(|one| one == chat)
    }

    /// What is known of the subagent that works in `session`; `None` for a chat.
    pub fn helper(&self, session: &SessionId) -> Option<&Helper> {
        self.helpers.get(session)
    }

    /// Whether it is known whom `session` works for, if anybody.
    pub fn is_placed(&self, session: &SessionId) -> bool {
        self.helpers.contains_key(session) || self.chats.contains_key(session)
    }

    /// Whether a turn of `session` runs, also one that was asked to stop.
    fn is_in_turn(&self, session: &SessionId) -> bool {
        self.timeline(session).is_some_and(SessionTimeline::is_at_work)
    }

    /// The subagents that work for `chat` now, those of its subagents among them.
    pub fn helpers_at_work<'a>(&'a self, chat: &'a SessionId) -> impl Iterator<Item = &'a Helper> {
        let works = move |helper: &&Helper| {
            &helper.session != chat && self.is_in_turn(&helper.session) && self.is_in_chat(&helper.session, chat)
        };
        self.helpers.values().filter(works)
    }

    /// Whether something is done for `chat` now, by itself or by a subagent.
    pub fn is_at_work(&self, chat: &SessionId) -> bool {
        self.is_in_turn(chat) || self.helpers_at_work(chat).next().is_some()
    }

    /// Whether something is done for `chat` that nobody asked to stop yet.
    pub fn can_be_stopped(&self, chat: &SessionId) -> bool {
        let runs = |session: &SessionId| self.timeline(session).is_some_and(SessionTimeline::is_running);
        runs(chat) || self.helpers_at_work(chat).any(|helper| runs(&helper.session))
    }

    pub(crate) fn helper_found(&mut self, helper: Helper) {
        let named = self.helpers.remove(&helper.session).and_then(|known| known.title);
        let title = helper.title.or(named);
        self.helpers.insert(helper.session.clone(), Helper { title, ..helper });
    }

    pub(crate) fn helper_renamed(&mut self, session: &SessionId, name: &str) {
        if let Some(helper) = self.helpers.get_mut(session) {
            helper.title = Some(name.to_owned());
        }
    }

    /// Stops the turn of `chat` and the subagents that work for it, each once.
    pub(crate) fn request_stop(&mut self, chat: &SessionId) -> Result<Option<DockEffect>, DomainError> {
        let at_work: Vec<_> = self.helpers_at_work(chat).map(|helper| helper.session.clone()).collect();
        let timeline = self.timelines.get_mut(chat).ok_or(DomainError::UnknownSession)?;
        let own = request_stop(chat, timeline.status_mut());
        if own == Err(DockRefusal::NotRunning) && at_work.is_empty() {
            return Err(DomainError::Dock(DockRefusal::NotRunning));
        }
        let mut is_asked = false;
        for helper in &at_work {
            let status = self.timelines.get_mut(helper).map(|timeline| timeline.status_mut());
            is_asked |= status.is_some_and(|status| matches!(request_stop(helper, status), Ok(Some(_))));
        }
        if let Ok(Some(DockEffect::Interrupt { turn_id: Some(turn), .. })) = &own {
            self.user_stops(chat, turn.clone());
        }
        let whole = is_asked.then(|| DockEffect::Interrupt { session: chat.clone(), turn_id: None });
        Ok(own.ok().flatten().or(whole))
    }
}
