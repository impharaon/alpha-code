//! What the application does for itself and not for a page: it puts a newer release in its place. Each function
//! has a file here with the port it needs of the system and a state that says where it is. A page draws that
//! state and sends the press; it decides nothing.

use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::app_update::AppUpdatePort;
use codepuppy_platform::system::command_line::CommandLinePort;
use codepuppy_platform::system::files::SystemFilesPort;
use codepuppy_platform::system::relaunch::RelaunchPort;
use codepuppy_storage::usage::StoragePlaces;
use codepuppy_workspace::Welcome;

use self::command_line::CommandLine;
use super::pages::Place;
use super::receipts::{Job, Settle};
use super::use_cases::WindowPart;
use super::*;
use crate::bindings::components::command_line_view;
use crate::shell::{Placed, SystemAsk};

pub mod alerts;
pub(crate) mod broken;
pub mod chats;
pub mod command_line;
pub mod diagnosis;
mod news;
mod papers;
mod sleep;
mod storage;
pub mod updates;
mod welcome;

use self::alerts::Alerts;
use self::chats::Chats;
use self::diagnosis::{Diagnosis, Logs};
use self::news::News;
use self::storage::Storage;
use self::updates::Updates;

/// The release that runs, and what the functions of the system need from outside. Without a port its function
/// is not there, and says so.
#[derive(Clone)]
pub struct SystemPorts {
    /// The version of this program.
    pub version: String,
    /// What was new in it and in the releases before it. Without one nobody asks which release ran before.
    pub changelog: &'static str,
    /// Whoever opens it for the first time is led through the first steps.
    pub welcomes: bool,
    /// Replaces the application by a newer release; `None` in a development build, which is not replaced.
    pub updates: Option<Arc<dyn AppUpdatePort>>,
    pub logs: Option<Logs>,
    pub chats: Option<Chats>,
    pub relaunch: Option<Arc<dyn RelaunchPort>>,
    /// The licences of what is in the application, where it carries them.
    pub licences: Option<PathBuf>,
    /// The command in a terminal, on a system that has one.
    pub command_line: Option<Arc<dyn CommandLinePort>>,
    /// Where the application keeps what takes room.
    pub storage: Option<StoragePlaces>,
    /// The tools that come with it. Without them every tool but the engine's own is shown as someone else's.
    pub own_tools: TrustedBindingSet,
}

impl Default for SystemPorts {
    fn default() -> Self {
        let version = env!("CARGO_PKG_VERSION").to_owned();
        Self {
            version,
            changelog: "",
            welcomes: false,
            updates: None,
            logs: None,
            chats: None,
            relaunch: None,
            licences: None,
            command_line: None,
            storage: None,
            own_tools: TrustedBindingSet::default(),
        }
    }
}

/// What the host keeps of it.
pub(super) struct SystemScope {
    updates: Updates,
    alerts: Alerts,
    news: News,
    welcome: Welcome,
    diagnosis: Diagnosis,
    storage: Storage,
    chats: Option<Chats>,
    relaunch: Option<Arc<dyn RelaunchPort>>,
    licences: Option<PathBuf>,
    command_line: CommandLine,
    /// Opens and shows files.
    files: Option<Arc<dyn SystemFilesPort>>,
    /// The application has been asked to quit (for an update hand-over or relaunch), independent of any window.
    wants_to_quit: bool,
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

    pub(super) const fn storage(&self) -> &Storage {
        &self.storage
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
    /// So is what this application is.
    reads_about: bool,
    /// The pages that failed, by their place and the page the window showed.
    broken: Vec<(Place, Surface)>,
    /// Nothing else on the screen is in front of it.
    is_in_front: bool,
    /// The chats it showed or began, also those it left again.
    chats: BTreeSet<SessionId>,
    /// The current application-wide quit request was already handed to this window.
    quit_asked: bool,
}

impl SystemWindow {
    /// Whether it says what the check comes to.
    pub(crate) const fn listens(&self) -> bool {
        self.listens
    }

    pub(crate) const fn reads_news(&self) -> bool {
        self.reads_news
    }

    pub(crate) const fn reads_about(&self) -> bool {
        self.reads_about
    }
}

impl WindowPart for SystemWindow {
    fn forget(&mut self) -> Self {
        // No clear changes what is in front or whether this window already took a pending quit.
        let kept = Self { is_in_front: self.is_in_front, quit_asked: self.quit_asked, ..Self::default() };
        std::mem::replace(self, kept)
    }

    fn take_back(&mut self, mut left: Self, _: bool) {
        left.chats.append(&mut self.chats);
        *self = Self { is_in_front: self.is_in_front, quit_asked: self.quit_asked, ..left };
    }
}

impl Own<'_, SystemScope> {
    /// Marks a fresh application-wide quit request so any open or later window hands it to the shell once.
    pub(in crate::application) fn request_quit(&mut self) {
        self.wants_to_quit = true;
        for window in self.windows() {
            if let Some(part) = self.window(window) {
                part.quit_asked = false;
            }
        }
    }

    /// Clears any earlier application-wide quit request when a new relaunch or update hand-over starts or fails.
    pub(in crate::application) fn clear_quit(&mut self) {
        self.wants_to_quit = false;
    }

    /// Whether `window` should hand the active application-wide quit request to the shell on this poll.
    pub(in crate::application) fn take_quit_for(&mut self, window: WindowId) -> bool {
        if !self.wants_to_quit {
            return false;
        }
        let Some(part) = self.window(window) else { return false };
        !std::mem::replace(&mut part.quit_asked, true)
    }
}

/// What ended on a lane and goes on at the host.
pub(super) enum SystemEffect {
    /// What waits for the end of the application goes on then: a release that is ready, or a new start.
    Quit,
    /// The user of the window wants the newest release put in place, which is not on the disk.
    InstallNewest(WindowId),
    /// The window asks the user something with a dialog of the system.
    Ask(WindowId, SystemAsk),
    /// The window says that this went well.
    Done(WindowId, Message),
    /// The chats were copied to this file.
    BackedUp(PathBuf),
    /// The installation of the command in a terminal ended, which the window asked for.
    CommandLineInstalled(WindowId),
}

impl SystemScope {
    /// `files` shows what a function wrote in its folder.
    pub(super) fn start(
        ports: SystemPorts,
        files: Option<Arc<dyn SystemFilesPort>>,
        app_state: AppStateFileStore,
    ) -> Self {
        let SystemPorts {
            version,
            changelog,
            welcomes,
            updates,
            logs,
            chats,
            relaunch,
            licences,
            command_line,
            storage,
            own_tools: _,
        } = ports;
        Self {
            updates: Updates::new(updates),
            alerts: Alerts::default(),
            news: News::new(version, changelog, app_state),
            welcome: if welcomes { Welcome::Unread } else { Welcome::Over },
            diagnosis: Diagnosis::new(logs),
            storage: Storage::new(storage),
            chats,
            relaunch,
            licences,
            command_line: CommandLine::new(command_line),
            files,
            wants_to_quit: false,
        }
    }
}

impl HostCore {
    pub(super) fn system_effect(&mut self, effect: SystemEffect) -> Result<(), HostError> {
        match effect {
            SystemEffect::Quit => self.quit(),
            SystemEffect::InstallNewest(window) => self.install_newest(window),
            SystemEffect::Ask(window, ask) => self.windows.ask_system(window, ask),
            SystemEffect::Done(window, what) => self.say_done(window, what),
            SystemEffect::BackedUp(copy) => self.chats_backed_up(&copy),
            SystemEffect::CommandLineInstalled(window) => {
                let entry = self.system.command_line().cloned();
                self.say_of_component(window, |say| command_line_view(entry.as_ref(), say));
            }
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
            Placed::Chats => self.chats_placed(window, place),
        }
    }

    /// The application quits and opens again. What it works on ends with it, as with any other end.
    pub(super) fn relaunch(&mut self, window: WindowId) -> Result<(), HostError> {
        const NOT_OPENED: HostError = HostError::OperationRefused(Message::RelaunchFailed);
        self.own::<SystemScope>().clear_quit();
        let again = self.system.relaunch.clone().ok_or(NOT_OPENED)?;
        let arrange = move || -> Settle<SystemScope> {
            let arranged = again.once_ended();
            Box::new(move |own, _, effects| match arranged {
                Ok(()) => {
                    effects.settle(SystemEffect::Quit);
                    None
                }
                Err(_) => {
                    own.clear_quit();
                    Some(NOT_OPENED)
                }
            })
        };
        Ok(self.submit(Job::on(LaneName::Files, arrange).asked_in(window).within(&[]))?)
    }

    /// Has the application quit, as its menu does. The request belongs to the application rather than a single
    /// window so closing another window or having none left never drops it, while each open window hands it to the
    /// shell at most once per request.
    fn quit(&mut self) {
        self.own::<SystemScope>().request_quit();
        self.kernel.waker.wake();
    }
}

/// The time `iso` says in the name of a file.
fn stamp(iso: &str) -> String {
    iso.split('.').next().unwrap_or(iso).replace(['-', ':'], "")
}

impl DesktopHost {
    /// The user said in `window` where `wanted` goes, as [`crate::shell::SystemAsk::Place`] asked them.
    pub(crate) fn placed(&self, window: WindowId, wanted: Placed, place: Result<Option<PathBuf>, SystemFailure>) {
        let placed = self.core.borrow_mut().placed(window, wanted, place);
        self.record_intent_result(window, placed);
    }
}
