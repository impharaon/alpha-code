//! What was typed in the chats and not sent, as [`crate::application::kept`] has it on this computer.

use std::sync::mpsc::{self, Receiver};

use codepuppy_storage::UnsentTextsFileStore;

use super::*;
use crate::application::kept::Kept;

pub(super) struct KeptTexts {
    store: UnsentTextsFileStore,
    texts: Kept<UnsentTexts>,
}

impl KeptTexts {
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
            host_sends: BTreeMap::new(),
            offers: BTreeMap::new(),
            usages: ChatUsages::default(),
            unsent: BTreeMap::new(),
            unsent_by_session: BTreeMap::new(),
            became: Vec::new(),
        };
        if !is_staged {
            scope.unsent_known(scope.kept.store.read());
        }
        scope
    }

    pub(super) fn unsent_known(&mut self, texts: UnsentTexts) {
        self.kept.texts.known(texts.clone());
        self.session.apply(codepuppy_session::Command::UnsentRead { texts }).ok();
    }

    pub(in crate::application) fn unsent_is_due(&mut self) {
        self.kept.texts.is_due();
    }
}

impl HostCore {
    pub(in crate::application) fn read_unsent(&mut self) -> Result<(), TaskSubmitError> {
        let store = self.conversation.kept.store.clone();
        let read = Job::on(LaneName::Host, move || -> Settle<ConversationScope> {
            let texts = store.read();
            Box::new(move |_, _, ef| {
                ef.raise(ConversationEffect::UnsentRead(texts));
                None
            })
        })
        .within(&[])
        .lost_untold();
        self.queue(read.if_lost(|_, _, ef| ef.raise(ConversationEffect::UnsentRead(UnsentTexts::default()))))
    }

    pub(super) fn unsent_texts_read(&mut self, texts: UnsentTexts) {
        self.conversation.unsent_known(texts);
        self.windows.ids().into_iter().for_each(|w| self.show_unsent(w));
        self.follow_waiting_sends();
        self.kernel.redraw();
    }

    pub(in crate::application) fn show_unsent(&mut self, window: WindowId) {
        if let Some(key) = self.draft_key(window) {
            self.conversation.session.apply(codepuppy_session::Command::ChatShown { key }).ok();
        }
    }

    pub(in crate::application) fn store_unsent(&mut self) -> bool {
        self.commit_unsent_on_host(None).is_ok_and(|(_, queued)| queued)
    }

    /// Single writer for `UnsentTextsFileStore` on `LaneName::Host`.
    pub(super) fn commit_unsent_on_host(
        &mut self,
        step: Option<(MessageId, Option<EngineGeneration>, u64)>,
    ) -> Result<(Option<Receiver<bool>>, bool), ()> {
        let now = self.kernel.clock.monotonic();
        self.conversation.session.keep_drafts().then(|| self.kernel.redraw());
        let texts = &self.conversation.session.snapshot().unsent;
        if step.is_some() && self.conversation.kept.texts.has_stored(texts)
            || step.is_none() && !self.conversation.kept.texts.is_to_write(now, |s| s == texts)
        {
            return Ok((None, false));
        }
        let (store, texts) = (self.conversation.kept.store.clone(), texts.clone());
        let (tx, rx) = mpsc::sync_channel(1);
        let (tx_l, s_ok, s_l) = (tx.clone(), step.clone(), step.clone());
        let job = Job::on(LaneName::Host, move || -> Settle<ConversationScope> {
            let ok = store.commit(&texts).is_ok();
            let _ = tx.send(ok);
            Box::new(move |own, _, ef| {
                own.kept.texts.ended(now, ok.then_some(texts));
                s_ok.into_iter().for_each(|(id, t, ms)| own.session.settle_outgoing_save(&id, t, ok, ms));
                ok.then(|| own.session.wake_outgoing_backoff());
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
            own.kept.texts.not_begun();
            s_l.into_iter().for_each(|(id, t, ms)| own.session.settle_outgoing_save(&id, t, false, ms));
        });
        self.queue(job).map_err(|_| ())?;
        self.conversation.kept.texts.begins();
        Ok((Some(rx), true))
    }
}
