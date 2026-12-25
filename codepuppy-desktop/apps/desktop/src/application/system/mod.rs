//! What the application does for itself and not for a page: it puts a newer release in its place. Each function
//! has a file here with the port it needs of the system and a state that says where it is. A page draws that
//! state and sends the press; it decides nothing.

use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::app_update::AppUpdatePort;
use codepuppy_platform::system::files::SystemFilesPort;

use super::pages::Place;
use super::use_cases::WindowPart;
use super::*;
use crate::shell::Placed;

pub(crate) mod broken;
pub mod diagnosis;
mod news;
pub mod updates;

use self::diagnosis::{Diagnosis, Logs};
use self::news::News;
use self::updates::Updates;

/// The release that runs, and what the functions of the system need from outside. Without a port its function
/// is not there, and says so.
#[derive(Clone)]
pub struct SystemPorts {
    /// The version of this program.
    pub version: String,
    /// What was new in it and in the releases before it. Without one nobody asks which release ran before.
    pub changelog: &'static str,
    /// Replaces the application by a newer release; `None` in a development build, which is not replaced.
    pub updates: Option<Arc<dyn AppUpdatePort>>,
    pub logs: Option<Logs>,
}

impl Default for SystemPorts {
    fn default() -> Self {
        Self { version: env!("CARGO_PKG_VERSION").to_owned(), changelog: "", updates: None, logs: None }
    }
}

/// What the host keeps of it.
pub(super) struct SystemScope {
    updates: Updates,
    news: News,
    diagnosis: Diagnosis,
}

impl SystemScope {
    pub(super) const fn updates(&self) -> &Updates {
        &self.updates
    }

    pub(super) const fn news(&self) -> &News {
        &self.news
    }

    pub(super) const fn diagnosis(&self) -> &Diagnosis {
        &self.diagnosis
    }
}

/// What a window keeps of it.
#[derive(Default)]
pub(crate) struct SystemWindow {
    /// The user asked here for a check that has not begun yet.
    asked: bool,
    /// What the check comes to is said here: the user asked for it.
    listens: bool,
    /// What is new in this release is open to read.
    reads_news: bool,
    /// The pages that failed, by their place and the page the window showed.
    broken: Vec<(Place, Surface)>,
}

impl SystemWindow {
    /// Whether it says what the check comes to.
    pub(crate) const fn listens(&self) -> bool {
        self.listens
    }

    pub(crate) const fn reads_news(&self) -> bool {
        self.reads_news
    }
}

impl WindowPart for SystemWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        *self = left;
    }
}

/// What ended on a lane and goes on at the host.
pub(super) enum SystemEffect {
    /// The release that is ready is put in place as soon as the application has quit.
    Quit,
}

impl SystemScope {
    /// `files` shows what a function wrote in its folder.
    pub(super) fn start(
        ports: SystemPorts,
        files: Option<Arc<dyn SystemFilesPort>>,
        app_state: AppStateFileStore,
    ) -> Self {
        let SystemPorts { version, changelog, updates, logs } = ports;
        Self {
            updates: Updates::new(updates),
            news: News::new(version, changelog, app_state),
            diagnosis: Diagnosis::new(logs, files),
        }
    }
}

impl HostCore {
    pub(super) fn system_effect(&mut self, effect: SystemEffect) -> Result<(), HostError> {
        match effect {
            SystemEffect::Quit => self.quit(),
        }
        Ok(())
    }

    /// The user said in `window` where `wanted` goes; `None` when they closed the dialog without a place.
    fn placed(
        &mut self,
        window: WindowId,
        wanted: Placed,
        place: Result<Option<PathBuf>, SystemFailure>,
    ) -> Result<(), HostError> {
        match wanted {
            Placed::Logs => self.logs_placed(window, place),
        }
    }

    /// Has the application quit, as its menu does.
    fn quit(&mut self) {
        if let Some(window) = self.windows.ids().last() {
            self.windows.ask_system(*window, crate::shell::SystemAsk::Quit);
        }
    }
}

impl DesktopHost {
    /// The user said in `window` where `wanted` goes, as [`crate::shell::SystemAsk::Place`] asked them.
    pub(crate) fn placed(&self, window: WindowId, wanted: Placed, place: Result<Option<PathBuf>, SystemFailure>) {
        let placed = self.core.borrow_mut().placed(window, wanted, place);
        self.record_intent_result(window, placed);
    }
}
