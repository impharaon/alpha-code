//! The chats of one data root, as a start of the application and the functions of its menu look after them.

use std::sync::Arc;

use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_platform::{EndState, RootOwnership, SystemClock};
use codepuppy_storage::chats::{ChatsDatabase, ChatsStanding, EngineMigrations};
use codepuppy_storage::{WriteHardening, resolve_data_layout};

use super::managed_engine::{EngineInstall, end_engines_left_behind};
use super::{CompositionError, PlatformWriteHardening, owned, resolve_engine_storage};

/// The database of the chats below `layout`.
pub(crate) fn database_of(
    layout: &ResolvedDataLayout,
    roots: &EngineStorageRoots,
) -> Result<ChatsDatabase, CompositionError> {
    let storage = resolve_engine_storage(layout, roots, None)?;
    let hardening: Arc<dyn WriteHardening> = Arc::new(PlatformWriteHardening);
    Ok(ChatsDatabase::new(storage.database, layout.path(LayoutKey::Backups).to_path_buf(), hardening))
}

/// The chats a start of the application finds, before anything opens them.
pub struct ChatsOfThisStart {
    database: ChatsDatabase,
    /// Which migrations the installed engine knows.
    known: EngineMigrations,
    /// This process as the one of the data root.
    ownership: RootOwnership,
    clock: Arc<dyn ClockPort>,
}

impl ChatsOfThisStart {
    /// Those of the data root `ownership` is of.
    pub fn new(
        layout: &DataRootLayout,
        roots: &EngineStorageRoots,
        ownership: &RootOwnership,
    ) -> Result<Self, CompositionError> {
        owned(layout, ownership)?;
        let layout = resolve_data_layout(layout)?;
        Ok(Self {
            database: database_of(&layout, roots)?,
            known: EngineInstall::of_this_application(&layout).migrations(),
            ownership: ownership.clone(),
            clock: Arc::new(SystemClock::new()),
        })
    }

    pub fn standing(&self) -> ChatsStanding {
        self.database.standing(&self.known)
    }

    /// Whether [`Self::restore`] is offered: there is a copy, or nobody can tell for now.
    pub fn has_backup(&self) -> bool {
        self.database.newest_backup() != Ok(None)
    }

    /// Whether the newest copy is in the place of the chats now. No engine has them open: one a process that
    /// died left behind ends first.
    pub(crate) fn restore(&self) -> bool {
        end_engines_left_behind(&self.ownership) == EndState::Ended
            && self.database.restore_newest(self.clock.now_utc()).is_ok()
    }

    /// Whether there is a copy of the chats as they are now.
    pub(crate) fn back_up(&self) -> bool {
        self.database.back_up(self.clock.now_utc()).is_ok()
    }
}
