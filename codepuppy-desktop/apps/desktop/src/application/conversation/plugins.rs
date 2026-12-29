//! What the plugins of a chat hear of the user: that no window has it any more, and that something in it waits for them.
//! The session domain says which chats that is about, the engine that runs has the plugins.

use codepuppy_session::{ChatWaits, NewsOfChat};

use super::*;

impl HostCore {
    /// Tells of the chats no window has any more.
    pub(in crate::application) fn tell_plugins(&mut self) {
        let has = |window: WindowId| (window, self.chat_session(window));
        let now = self.windows.ids().into_iter().map(has).collect();
        let over = self.conversation.session.windows_have(&now);
        self.plugins_hear(&over);
    }

    /// The account is another one, and the engine of the one before is about to end.
    pub(in crate::application) fn chats_leave_with_account(&mut self) {
        let over = self.conversation.session.account_leaves();
        self.plugins_hear(&over);
    }

    /// `session` waits `for_what` of the user, which is called `occurrence`. That is told also where the user wants to
    /// be told of nothing, or looks at it.
    pub(in crate::application) fn chat_waits(&self, session: &SessionId, for_what: ChatWaits, occurrence: &str) {
        self.plugins_hear(&[self.conversation.session.waits(session.clone(), for_what, occurrence)]);
    }

    /// An engine that is gone ended every chat for its plugins.
    fn plugins_hear(&self, news: &[NewsOfChat]) {
        if let Some(engine) = self.server.engine().filter(|_| !news.is_empty()) {
            engine.plugins_hear(news);
        }
    }
}
