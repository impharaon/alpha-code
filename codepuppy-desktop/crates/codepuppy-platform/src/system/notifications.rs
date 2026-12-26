//! Notifications of the system: whether the user permits them, one that is shown or taken back, and what a
//! click leads to.
//!
//! As in the released client nothing asks for the permission by itself but the first notification, and a
//! click brings the application forward. There that is all a click does; here it also says what the
//! notification was about.
//!
//! The system shows them for an application only: a program that lies in no bundle has none.

use std::sync::mpsc;
use std::time::Duration;

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CanonicalDirectory, SessionId};

use super::SystemFailure;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod center;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[path = "notifications/no_center.rs"]
mod center;

/// How long the system may take to say what it permits. It asks nobody for that.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

/// Notifications of this application. Used on a lane.
pub trait NotificationPort: Send + Sync {
    /// What the user permits. Asks nobody.
    fn permission(&self) -> Result<NotificationPermission, SystemFailure>;
    /// Asks the user, once: afterwards only the settings of the system change it. `answered` may hear it
    /// much later, or never.
    fn ask(&self, answered: Box<dyn FnOnce(NotificationPermission) + Send>) -> Result<(), SystemFailure>;
    /// Shows `notice` in the place of the one that has its id. `NotPermitted`: the user turned them off.
    fn post(&self, notice: &Notice) -> Result<Posted, SystemFailure>;
    /// Takes back what is still there of `ids`.
    fn remove(&self, ids: &[&str]) -> Result<(), SystemFailure>;
    /// Opens the page of the system where the user turns them on again.
    fn open_settings(&self) -> Result<(), SystemFailure>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotificationPermission {
    Allowed,
    /// They are listed without a banner or a sound.
    Quiet,
    NotAsked,
    Denied,
}

/// What became of a notification the system took.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Posted {
    /// It is shown, or listed without a banner where the user wants that.
    Shown,
    /// The user was never asked. The system asks now and shows it once that is permitted, or never.
    WaitsForPermission,
}

/// One notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// One of the same id takes its place.
    pub id: String,
    pub title: String,
    pub body: String,
    /// Those of one group are shown together.
    pub group: Option<String>,
    /// With the sound of the system for notifications.
    pub sound: bool,
    pub target: NotificationTarget,
}

/// What a notification is about, and what a click on it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationTarget {
    /// `folder` is where the chat is, when that is known: whoever is started by the click has read nothing yet.
    Chat {
        session: SessionId,
        folder: Option<CanonicalDirectory>,
    },
    Run {
        automation: AutomationId,
        run: AutomationRunId,
    },
    Page(NotificationPage),
}

/// The pages of the window a notification is about, none of which is a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotificationPage {
    Models,
    Customization,
    Automations,
    Account,
    Settings,
}

impl NotificationPage {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Models, "models"),
        (Self::Customization, "customization"),
        (Self::Automations, "automations"),
        (Self::Account, "account"),
        (Self::Settings, "settings"),
    ];

    fn name(self) -> &'static str {
        Self::ALL.into_iter().find(|(page, _)| *page == self).map_or("", |(_, name)| name)
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|(_, known)| *known == name).map(|(page, _)| page)
    }
}

const KIND: &str = "kind";
const NAME: &str = "name";
const WITHIN: &str = "within";

impl NotificationTarget {
    /// As the system keeps it beside the notification: a click may start the application long after it.
    fn written(&self) -> Vec<(&'static str, &str)> {
        match self {
            Self::Chat { session, folder } => {
                let within = folder.iter().map(|folder| (WITHIN, folder.as_str()));
                [(KIND, "chat"), (NAME, session.as_str())].into_iter().chain(within).collect()
            }
            Self::Run { automation, run } => {
                vec![(KIND, "run"), (NAME, run.as_str()), (WITHIN, automation.as_str())]
            }
            Self::Page(page) => vec![(KIND, "page"), (NAME, page.name())],
        }
    }

    /// What was [`written`](Self::written); `None` for anything else.
    fn read<'a>(value: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let name = value(NAME)?;
        Some(match value(KIND)? {
            "chat" => {
                let folder = value(WITHIN).and_then(|folder| CanonicalDirectory::new(folder).ok());
                Self::Chat { session: SessionId::new(name).ok()?, folder }
            }
            "run" => {
                Self::Run { automation: AutomationId::new(value(WITHIN)?).ok()?, run: AutomationRunId::new(name).ok()? }
            }
            "page" => Self::Page(NotificationPage::named(name)?),
            _ => return None,
        })
    }
}

/// What becomes of one that `post` hands to the system, which says whether it took it.
fn posted(permission: NotificationPermission, post: impl FnOnce() -> bool) -> Result<Posted, SystemFailure> {
    let posted = match permission {
        NotificationPermission::Denied => return Err(SystemFailure::NotPermitted),
        NotificationPermission::NotAsked => Posted::WaitsForPermission,
        NotificationPermission::Allowed | NotificationPermission::Quiet => Posted::Shown,
    };
    if post() { Ok(posted) } else { Err(SystemFailure::Unknown) }
}

/// The notification center of the system.
#[derive(Debug)]
pub struct SystemNotifications(());

impl SystemNotifications {
    /// `identifier` and `name` are those of the application's package. `chosen` hears what every click is
    /// about, on a thread of the system, also the click that started this process: made on the main thread,
    /// before the window runs.
    pub fn new(
        identifier: &str,
        name: &str,
        chosen: impl Fn(NotificationTarget) + Send + Sync + 'static,
    ) -> Result<Self, SystemFailure> {
        center::connect(identifier, name, chosen)?;
        Ok(Self(()))
    }
}

impl NotificationPort for SystemNotifications {
    fn permission(&self) -> Result<NotificationPermission, SystemFailure> {
        let (say, said) = mpsc::channel();
        center::permission(Box::new(move |permission| {
            // Nobody waits any more after an answer that late.
            say.send(permission).ok();
        }));
        said.recv_timeout(ANSWERS_WITHIN).map_err(|_| SystemFailure::Unknown)?
    }

    fn ask(&self, answered: Box<dyn FnOnce(NotificationPermission) + Send>) -> Result<(), SystemFailure> {
        // Fails where there is nobody to ask.
        self.permission()?;
        center::ask(answered);
        Ok(())
    }

    fn post(&self, notice: &Notice) -> Result<Posted, SystemFailure> {
        posted(self.permission()?, || center::post(notice))
    }

    fn remove(&self, ids: &[&str]) -> Result<(), SystemFailure> {
        self.permission()?;
        center::remove(ids);
        Ok(())
    }

    fn open_settings(&self) -> Result<(), SystemFailure> {
        center::open_settings()
    }
}

#[cfg(test)]
mod tests;
