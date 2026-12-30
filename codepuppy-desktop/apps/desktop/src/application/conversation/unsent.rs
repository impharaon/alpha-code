//! What was typed in the chats and not sent, as [`crate::application::kept`] has it on this computer.

use std::sync::mpsc::{self, Receiver};

use codepuppy_storage::{Found, Kept, UnsentTextsFileStore};

use super::*;

impl ConversationScope {
    pub(in crate::application) fn start(store: UnsentTextsFileStore, is_staged: bool) -> Self {
        let mut scope = Self {
            session: SessionService::new(),
            kept: Kept::new(store),
            trusted: None,
            controls: Vec::new(),
            host_sends: BTreeMap::new(),
            offers: BTreeMap::new(),
            usages: ChatUsages::default(),
            files: ShownFiles::default(),
            readers: FileReaders::default(),
            pictures: codepuppy_preview::PictureShelf::default(),
            unsent: BTreeMap::new(),
            unsent_by_session: BTreeMap::new(),
            stops: VecDeque::new(),
            became: Vec::new(),
        };
        if let Some(look) = scope.kept.look().filter(|_| !is_staged) {
            scope.unsent_found(look.run());
        }
        scope
    }

    /// Takes in what a look `found`. Returns whether there was something to take in.
    fn unsent_found(&mut self, found: Found<UnsentTexts>) -> bool {
        let read = self.kept.found(found);
        let has_some = !read.is_empty();
        for texts in read {
            self.session.apply(codepuppy_session::Command::UnsentRead { texts }).ok();
        }
        self.session.apply(codepuppy_session::Command::UnsentLooked { is_all: self.kept.has_read_all() }).ok();
        has_some
    }

    pub(in crate::application) fn unsent_is_due(&mut self) {
        self.kept.is_due();
    }
}

impl Own<'_, ConversationScope> {
    /// `window` is in its chat from now on: what was kept for it is in its composer.
    pub(in crate::application) fn show_unsent(&mut self, window: WindowId) {
        if let Some(key) = self.draft_key(window) {
            self.session.apply(codepuppy_session::Command::ChatShown { key }).ok();
        }
    }
}

impl HostCore {
    pub(in crate::application) fn read_unsent(&mut self) -> Result<(), TaskSubmitError> {
        let Some(look) = self.conversation.kept.look() else { return Ok(()) };
        let read = Job::on(LaneName::Host, move || -> Settle<ConversationScope> {
            let found = look.run();
            Box::new(move |own, _, ef| {
                own.unsent_found(found).then(|| ef.raise(ConversationEffect::UnsentRead));
                None
            })
        });
        let read = read.within(&[]).lost_untold().draws_what_it_says().by_itself();
        self.queue(read.if_lost(|own, _, _| own.kept.not_looked()))?;
        self.conversation.kept.looks(self.kernel.clock.monotonic());
        Ok(())
    }

    pub(super) fn unsent_texts_read(&mut self) {
        let mut own = self.own::<ConversationScope>();
        own.windows().into_iter().for_each(|window| own.show_unsent(window));
        self.follow_waiting_sends();
        self.kernel.redraw();
    }

    pub(in crate::application) fn store_unsent(&mut self) -> bool {
        if self.conversation.kept.is_to_look(self.kernel.clock.monotonic()) {
            // One the lane does not take now is offered with the next poll.
            self.read_unsent().ok();
        }
        self.commit_unsent_on_host(None).is_ok_and(|(_, queued)| queued)
    }

    /// Single writer for `UnsentTextsFileStore` on `LaneName::Host`.
    pub(super) fn commit_unsent_on_host(
        &mut self,
        step: Option<(MessageId, Option<EngineGeneration>, u64)>,
    ) -> Result<(Option<Receiver<bool>>, bool), ()> {
        let now = self.kernel.clock.monotonic();
        self.conversation.session.keep_drafts();
        let ConversationScope { session, kept, .. } = &self.conversation;
        let texts = &session.snapshot().unsent;
        if step.is_some() && kept.has_stored(texts) || step.is_none() && !kept.is_to_write(now, |s| s == texts) {
            return Ok((None, false));
        }
        let write = kept.write(texts.clone()).ok_or(())?;
        let (tx, rx) = mpsc::sync_channel(1);
        let (tx_l, s_ok, s_l) = (tx.clone(), step.clone(), step.clone());
        let job = Job::on(LaneName::Host, move || -> Settle<ConversationScope> {
            let ok = write.run();
            let _ = tx.send(ok);
            Box::new(move |own, _, ef| {
                own.kept.ended(now, ok.then_some(write));
                s_ok.into_iter().for_each(|(id, t, ms)| own.session.settle_outgoing_save(&id, t, ok, ms));
                let ConversationScope { session, kept, .. } = &mut **own;
                ok.then(|| session.unsent_is_kept(kept.stored()));
                (ok || step.is_some()).then(|| ef.look_again(ConversationEffect::PumpOutgoing));
                None
            })
        })
        .within(&[])
        .lost_untold()
        .draws_what_it_says()
        .by_itself()
        .if_lost(move |own, _, _| {
            let _ = tx_l.send(false);
            own.kept.not_begun();
            s_l.into_iter().for_each(|(id, t, ms)| own.session.settle_outgoing_save(&id, t, false, ms));
        });
        self.queue(job).map_err(|_| ())?;
        self.conversation.kept.begins();
        Ok((Some(rx), true))
    }
}
