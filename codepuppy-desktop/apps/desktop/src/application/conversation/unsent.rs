//! What was typed in the chats and not sent, as [`crate::application::kept`] has it on this computer.

use codepuppy_storage::UnsentTextsFileStore;

use super::*;
use crate::application::kept::Kept;

pub(super) struct KeptTexts {
    store: UnsentTextsFileStore,
    texts: Kept<UnsentTexts>,
}

impl KeptTexts {
    /// The data root may have been emptied or not: what is known is written again.
    pub(super) fn is_uncertain(&mut self) {
        self.texts.is_uncertain();
    }
}

impl ConversationScope {
    pub(in crate::application) fn start(store: UnsentTextsFileStore, is_staged: bool) -> Self {
        let kept = KeptTexts { store, texts: Kept::default() };
        let mut scope = Self {
            session: SessionService::new(),
            kept,
            trusted: None,
            controls: Vec::new(),
            waiting: Vec::new(),
            offers: BTreeMap::new(),
            usages: ChatUsages::default(),
            unsent: BTreeMap::new(),
            became: Vec::new(),
        };
        if !is_staged {
            let texts = scope.kept.store.read();
            scope.unsent_known(texts);
        }
        scope
    }

    /// `texts` are what this computer keeps now.
    pub(super) fn unsent_known(&mut self, texts: UnsentTexts) {
        self.kept.texts.known(texts.clone());
        // Hearing of them cannot fail.
        self.session.apply(codepuppy_session::Command::UnsentRead { texts }).ok();
    }

    pub(in crate::application) fn unsent_is_due(&mut self) {
        self.kept.texts.is_due();
    }
}

impl HostCore {
    /// Reads on the host lane what earlier runs kept.
    pub(in crate::application) fn read_unsent(&mut self) -> Result<(), TaskSubmitError> {
        let store = self.conversation.kept.store.clone();
        let read = move || -> Settle<ConversationScope> {
            let texts = store.read();
            Box::new(move |_, _, effects| {
                effects.raise(ConversationEffect::UnsentRead(texts));
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold();
        self.queue(read.if_lost(|_, _, effects| effects.raise(ConversationEffect::UnsentRead(UnsentTexts::default()))))
    }

    /// Every window goes on with what was typed in its chat before.
    pub(super) fn unsent_texts_read(&mut self, texts: UnsentTexts) {
        self.conversation.unsent_known(texts);
        for window in self.windows.ids() {
            self.show_unsent(window);
        }
        self.kernel.redraw();
    }

    /// `window` shows its chat: what was typed there and not sent is there again, the first time.
    pub(in crate::application) fn show_unsent(&mut self, window: WindowId) {
        if let Some(key) = self.draft_key(window) {
            // Showing a chat cannot fail.
            self.conversation.session.apply(codepuppy_session::Command::ChatShown { key }).ok();
        }
    }

    /// [`Self::store_kept`] for the texts.
    pub(in crate::application) fn store_unsent(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        let ConversationScope { session, kept, .. } = &mut self.conversation;
        let texts = &session.snapshot().unsent;
        if !kept.texts.is_to_write(now, |stored| stored == texts) {
            return false;
        }
        let (store, texts) = (kept.store.clone(), texts.clone());
        let write = move || -> Settle<ConversationScope> {
            let is_written = store.commit(&texts).is_ok();
            Box::new(move |own, _, _| {
                own.kept.texts.ended(now, is_written.then_some(texts));
                None
            })
        };
        // No window shows that it is kept.
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold().draws_what_it_says().by_itself();
        // One the lane has no room for is offered with the next poll.
        if self.queue(write.if_lost(|own, _, _| own.kept.texts.not_begun())).is_err() {
            return false;
        }
        self.conversation.kept.texts.begins();
        true
    }
}
