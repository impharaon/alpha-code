//! What the application does for itself and not for a page: it puts a newer release in its place. Each function
//! has a file here with the port it needs of the system and a state that says where it is. A page draws that
//! state and sends the press; it decides nothing.

use std::sync::Arc;

use codepuppy_platform::system::app_update::AppUpdatePort;

use super::pages::Place;
use super::use_cases::WindowPart;
use super::*;

pub(crate) mod broken;
mod news;
pub mod updates;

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
}

impl Default for SystemPorts {
    fn default() -> Self {
        Self { version: env!("CARGO_PKG_VERSION").to_owned(), changelog: "", updates: None }
    }
}

/// What the host keeps of it.
pub(super) struct SystemScope {
    updates: Updates,
    news: News,
}

impl SystemScope {
    pub(super) const fn updates(&self) -> &Updates {
        &self.updates
    }

    pub(super) const fn news(&self) -> &News {
        &self.news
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
    pub(super) fn start(ports: SystemPorts, app_state: AppStateFileStore) -> Self {
        let SystemPorts { version, changelog, updates } = ports;
        Self { updates: Updates::new(updates), news: News::new(version, changelog, app_state) }
    }
}

impl HostCore {
    pub(super) fn system_effect(&mut self, effect: SystemEffect) -> Result<(), HostError> {
        match effect {
            SystemEffect::Quit => self.quit(),
        }
        Ok(())
    }

    /// Has the application quit, as its menu does.
    fn quit(&mut self) {
        if let Some(window) = self.windows.ids().last() {
            self.windows.ask_system(*window, crate::shell::SystemAsk::Quit);
        }
    }
}
