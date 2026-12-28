//! What was typed in files and not saved, as [`crate::application::kept`] has it on this computer.

use codepuppy_storage::UnsavedFilesStore;
use codepuppy_workspace::UnsavedFiles;

use super::*;
use crate::application::kept::Kept;

pub(super) struct KeptFiles {
    store: UnsavedFilesStore,
    files: Kept<UnsavedFiles>,
    /// The folder opened last and the projects ([`HostCore::store_folders`]). What is not there yet they say
    /// themselves.
    pub(super) folders: Kept<()>,
}

impl KeptFiles {
    pub(super) fn start(store: UnsavedFilesStore) -> Self {
        let mut folders = Kept::default();
        folders.known(());
        Self { store, files: Kept::default(), folders }
    }
}

impl WorkspaceScope {
    pub(in crate::application) fn unsaved_is_due(&mut self) {
        self.kept.files.is_due();
        self.kept.folders.is_due();
    }

    /// The data root may have been emptied or not: what was typed is written again, if there is anything.
    pub(in crate::application) fn unsaved_is_uncertain(&mut self) {
        if !self.service.unsaved_are(&UnsavedFiles::default()) {
            self.kept.files.is_uncertain();
        }
    }

    /// Recovers pending data-root file commits once at startup, then reads unsaved texts.
    pub(in crate::application) fn start_with_unsaved(&mut self, protected: &Protected) {
        self.disk.recover_startup(&closes(protected));
        let files = self.kept.store.read();
        self.unsaved_known(files);
    }

    /// Earlier runs left `files` on this computer.
    fn unsaved_known(&mut self, files: UnsavedFiles) {
        self.service.unsaved_read(files.clone());
        self.kept.files.known(files);
    }
}

impl HostCore {
    /// Reads on the host lane what earlier runs kept. Every window goes on with what was typed in the file it shows.
    pub(in crate::application) fn read_unsaved(&mut self) -> Result<(), TaskSubmitError> {
        let store = self.workspace.kept.store.clone();
        let disk = self.workspace.disk.clone();
        let protected = Arc::clone(self.approvals.protected());
        let read = move || -> Settle<WorkspaceScope> {
            disk.recover_startup(&closes(&protected));
            let files = store.read();
            Box::new(move |own, _, _| {
                own.unsaved_known(files);
                own.windows().into_iter().for_each(|window| own.follow_preview(window));
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold();
        self.queue(read.if_lost(|own, _, _| own.unsaved_known(UnsavedFiles::default())))
    }

    /// [`Self::store_kept`] for the files.
    pub(in crate::application) fn store_unsaved(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        let WorkspaceScope { service, kept, .. } = &mut self.workspace;
        if !kept.files.is_to_write(now, |stored| service.unsaved_are(stored)) {
            return false;
        }
        let (store, files) = (kept.store.clone(), service.unsaved());
        let write = move || -> Settle<WorkspaceScope> {
            let is_written = store.commit(&files).is_ok();
            Box::new(move |own, _, _| {
                own.kept.files.ended(now, is_written.then_some(files));
                None
            })
        };
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold().draws_what_it_says().by_itself();
        // One the lane has no room for is offered with the next poll.
        if self.queue(write.if_lost(|own, _, _| own.kept.files.not_begun())).is_err() {
            return false;
        }
        self.workspace.kept.files.begins();
        true
    }
}
