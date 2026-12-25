//! What was typed and not sent, on this computer: read once after the first frame, and written behind the
//! typing on the host lane, never by a frame. At most one write is on its way and the next takes all that was
//! typed since, so fast typing writes no more often than the disk takes it. What the disk did not take is
//! written again after a moment.

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_storage::UnsentTextsFileStore;

use super::*;

/// How long nothing is written after a write that went wrong.
const WRITE_AGAIN_NANOS: u64 = 5_000_000_000;

pub(super) struct KeptTexts {
    store: UnsentTextsFileStore,
    /// What was read there or is written there for certain; `None` while nobody knows what is there.
    stored: Option<UnsentTexts>,
    /// Nothing is written before it is known what earlier runs kept.
    is_read: bool,
    is_writing: bool,
    /// When the write that went wrong last was asked for.
    failed: Option<MonotonicInstant>,
}

impl KeptTexts {
    /// The data root may have been emptied or not: what is known is written again.
    pub(super) fn is_uncertain(&mut self) {
        self.stored = None;
    }
}

impl ConversationScope {
    pub(in crate::application) fn start(store: UnsentTextsFileStore, is_staged: bool) -> Self {
        let kept = KeptTexts { store, stored: None, is_read: false, is_writing: false, failed: None };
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
        (self.kept.is_read, self.kept.stored) = (true, Some(texts.clone()));
        // Hearing of them cannot fail.
        self.session.apply(codepuppy_session::Command::UnsentRead { texts }).ok();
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

    /// The next write waits for nothing: there may be no later one.
    pub(in crate::application) fn unsent_is_due(&mut self) {
        self.conversation.kept.failed = None;
    }

    /// Has what changed since the last write written, unless one is on its way or a clear empties the data
    /// root. Returns whether it handed one to the lane. A text that cannot be written stays due, and is only not
    /// there after a restart, which nobody is told.
    pub(in crate::application) fn store_unsent(&mut self) -> bool {
        let (is_clearing, now) = (self.data_clear.is_running(), self.kernel.clock.monotonic());
        let ConversationScope { session, kept, .. } = &mut self.conversation;
        let texts = &session.snapshot().unsent;
        let rests = kept.failed.is_some_and(|failed| now.saturating_elapsed_since(failed) < WRITE_AGAIN_NANOS);
        if is_clearing || rests || !kept.is_read || kept.is_writing || kept.stored.as_ref() == Some(texts) {
            return false;
        }
        let (store, texts) = (kept.store.clone(), texts.clone());
        let write = move || -> Settle<ConversationScope> {
            let is_written = store.commit(&texts).is_ok();
            Box::new(move |own, _, _| {
                own.kept.is_writing = false;
                own.kept.failed = (!is_written).then_some(now);
                own.kept.stored = is_written.then_some(texts);
                None
            })
        };
        // No window shows that it is kept.
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold().draws_what_it_says();
        // One the lane has no room for is offered with the next poll.
        if self.queue(write.if_lost(|own, _, _| own.kept.is_writing = false)).is_err() {
            return false;
        }
        self.conversation.kept.is_writing = true;
        true
    }
}
