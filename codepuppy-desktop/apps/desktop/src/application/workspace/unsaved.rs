//! What was typed in files and not saved, as [`crate::application::kept`] has it on this computer.

use codepuppy_storage::Found;
use codepuppy_workspace::UnsavedFiles;

use super::*;

impl WorkspaceScope {
    pub(in crate::application) fn unsaved_is_due(&mut self) {
        self.kept.is_due();
        self.folder_writes.is_due();
    }

    /// The data root may have been emptied or not: what was typed is written again, if there is anything.
    pub(in crate::application) fn unsaved_is_uncertain(&mut self) {
        if !self.service.unsaved_are(&UnsavedFiles::default()) {
            self.kept.is_uncertain();
        }
    }

    /// Recovers pending data-root file commits once at startup, then reads unsaved texts.
    pub(in crate::application) fn start_with_unsaved(&mut self, protected: &Protected) {
        self.disk.recover_startup(&closes(protected));
        if let Some(look) = self.kept.look() {
            self.unsaved_found(look.run());
        }
    }

    /// Takes in what a look `found`. Returns whether there was something to take in.
    fn unsaved_found(&mut self, found: Found<UnsavedFiles>) -> bool {
        let read = self.kept.found(found);
        let has_some = !read.is_empty();
        read.into_iter().for_each(|files| self.service.unsaved_read(files));
        has_some
    }
}

impl HostCore {
    /// Reads on the host lane what earlier runs kept.
    pub(in crate::application) fn read_unsaved(&mut self) -> Result<(), TaskSubmitError> {
        let (disk, protected) = (self.workspace.disk.clone(), Arc::clone(self.approvals.protected()));
        self.look_for_unsaved(move || drop(disk.recover_startup(&closes(&protected))))
    }

    /// Looks, once `first` is done. Every window goes on with what was typed in the file it shows.
    fn look_for_unsaved(&mut self, first: impl FnOnce() + Send + 'static) -> Result<(), TaskSubmitError> {
        let Some(look) = self.workspace.kept.look() else { return Ok(()) };
        let read = move || -> Settle<WorkspaceScope> {
            first();
            let found = look.run();
            Box::new(move |own, _, _| {
                if own.unsaved_found(found) {
                    own.windows().into_iter().for_each(|window| own.follow_preview(window));
                }
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold().by_itself();
        self.queue(read.if_lost(|own, _, _| own.kept.not_looked()))?;
        self.workspace.kept.looks(self.kernel.clock.monotonic());
        Ok(())
    }

    /// [`Self::store_kept`] for the files.
    pub(in crate::application) fn store_unsaved(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        if self.workspace.kept.is_to_look(now) {
            self.look_for_unsaved(|| ()).ok();
        }
        let WorkspaceScope { service, kept, .. } = &self.workspace;
        let is_to_write = kept.is_to_write(now, |stored| service.unsaved_are(stored));
        let Some(write) = is_to_write.then(|| kept.write(service.unsaved())).flatten() else { return false };
        let write = move || -> Settle<WorkspaceScope> {
            let is_written = write.run();
            Box::new(move |own, _, _| {
                own.kept.ended(now, is_written.then_some(write));
                None
            })
        };
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold().draws_what_it_says().by_itself();
        // One the lane has no room for is offered with the next poll.
        if self.queue(write.if_lost(|own, _, _| own.kept.not_begun())).is_err() {
            return false;
        }
        self.workspace.kept.begins();
        true
    }
}
