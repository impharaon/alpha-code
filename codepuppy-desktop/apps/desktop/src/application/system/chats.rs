//! The chats as one file: a copy in the folder of the backups, one where the user says, and that folder itself.

use std::path::{Path, PathBuf};

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort, save_by};
use codepuppy_storage::chats::{ChatsDatabase, ChatsError};

use super::super::receipts::{Job, Settle};
use super::*;
use crate::shell::{Placed, SystemAsk};

/// The database of the chats, and where a copy of it goes unless the user says otherwise.
#[derive(Clone)]
pub struct Chats {
    pub database: ChatsDatabase,
    pub downloads: PathBuf,
}

const NOTHING: HostError = HostError::OperationRefused(Message::ChatsNothingToCopy);

/// Why there is no copy. `unfinished` is said of one that did not pass its check.
fn no_copy(why: ChatsError, unfinished: Message) -> HostError {
    HostError::OperationRefused(match why {
        ChatsError::Nothing => Message::ChatsNothingToCopy,
        ChatsError::NotWhole => unfinished,
        ChatsError::Taken => Message::WorkspaceFileCopyTaken,
        ChatsError::Storage(failure) => status_binding::storage_error(failure),
    })
}

fn opened(files: Option<&Arc<dyn SystemFilesPort>>, folder: &Path) -> Result<(), SystemFailure> {
    files.ok_or(SystemFailure::Unsupported)?.open(Handed::Own(folder), None)
}

impl HostCore {
    /// Does `work` with the database of the chats, which no clear removes meanwhile.
    fn with_chats(
        &mut self,
        window: WindowId,
        work: impl FnOnce(&ChatsDatabase) -> Settle<SystemScope> + Send + 'static,
    ) -> Result<(), HostError> {
        let Some(Chats { database, .. }) = self.system.chats.clone() else { return Err(NOTHING) };
        let writes = Arc::clone(&self.kernel.writes);
        let work = move || {
            let _writing = writes.enter(|_| {});
            work(&database)
        };
        Ok(self.submit(Job::on(LaneName::Files, work).asked_in(window).within(&[]))?)
    }

    /// Copies the chats into the folder of the backups, and says in `window` that there is one.
    pub(in crate::application) fn back_up_chats(&mut self, window: WindowId) -> Result<(), HostError> {
        let now = self.kernel.clock.now_utc();
        self.with_chats(window, move |database| {
            let copied = database.back_up(now);
            Box::new(move |_, _, effects| match copied {
                Ok(copy) => {
                    effects.settle(SystemEffect::Done(window, Message::ChatsBackedUp));
                    effects.settle(SystemEffect::BackedUp(copy));
                    None
                }
                Err(why) => Some(no_copy(why, Message::ChatsNotBackedUp)),
            })
        })
    }

    /// Has the system ask in `window` where a copy of the chats goes, when there are any.
    pub(in crate::application) fn export_chats(&mut self, window: WindowId) -> Result<(), HostError> {
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        let directory = self.system.chats.as_ref().ok_or(NOTHING)?.downloads.clone();
        let ask = SystemAsk::Place {
            wanted: Placed::Chats,
            title: codepuppy_ui::I18nCatalog::new(locale)
                .text(Message::CommandChatsExport)
                .trim_end_matches('…')
                .to_owned(),
            directory,
            name: format!("opencode-export-{}.db", stamp(&format_iso_utc(self.kernel.clock.now_utc()))),
        };
        self.with_chats(window, move |database| {
            let is_there = database.exists();
            Box::new(move |_, _, effects| {
                if !is_there {
                    return Some(NOTHING);
                }
                effects.raise(SystemEffect::Ask(window, ask));
                None
            })
        })
    }

    /// The user said in `window` where the copy goes; `None` when they closed the dialog. It is shown in its
    /// folder then.
    pub(super) fn chats_placed(
        &mut self,
        window: WindowId,
        place: Result<Option<PathBuf>, SystemFailure>,
    ) -> Result<(), HostError> {
        let refused = |_| HostError::OperationRefused(Message::ChatsNotExported);
        let Some(to) = place.map_err(refused)?.map(CopyPlace::chosen_now) else { return Ok(()) };
        let (files, store) = (self.system.files.clone(), self.cloud.file_store());
        self.with_chats(window, move |database| {
            let exported = save_by(&to, Some(store.as_ref()), |beside| database.copy_into(beside));
            if let (Ok(()), Some(files)) = (&exported, files) {
                files.reveal(Handed::Own(to.path())).ok();
            }
            Box::new(move |_, _, _| exported.err().map(|why| no_copy(why, Message::ChatsNotExported)))
        })
    }

    /// Opens the folder of the backups, which is there from then on.
    pub(in crate::application) fn open_backups(&mut self, window: WindowId) -> Result<(), HostError> {
        let files = self.system.files.clone();
        self.with_chats(window, move |database| {
            let folder = database.backups_folder().map_err(|why| no_copy(why, Message::ChatsNotBackedUp));
            let shown = folder.and_then(|folder| {
                opened(files.as_ref(), folder).map_err(|_| HostError::OperationRefused(Message::AppOperationFailed))
            });
            Box::new(move |_, _, _| shown.err())
        })
    }
}
