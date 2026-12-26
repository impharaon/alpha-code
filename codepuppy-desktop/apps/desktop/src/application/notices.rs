//! What tells the user of something while they look elsewhere, and the clicks on it.
//!
//! A click on a notice is a later launch of the application with the link to what the notice was about: it
//! lands in a window, which comes forward, and waits for one while there is none (the click may be what
//! started the application).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::layout::DataRootLayout;
use codepuppy_platform::packaging::application_identifier;
use codepuppy_platform::system::notifications::{
    Notice, NotificationPage, NotificationPermission, NotificationPort, NotificationTarget, SystemNotifications,
};
use codepuppy_workspace::{link_to_chat, link_to_run};

use crate::bootstrap::{LaterLaunch, WINDOW_TITLE};

/// What shows notices, and the clicks on them.
#[derive(Clone)]
pub struct Notices {
    pub port: Arc<dyn NotificationPort>,
    pub clicks: Arc<NoticeClicks>,
}

impl Notices {
    /// Those of the system, for the installed application of `layout`. Made on the main thread, before a
    /// window runs. Nobody is asked for anything yet.
    pub(crate) fn installed(layout: &DataRootLayout) -> Option<Self> {
        let clicks = Arc::new(NoticeClicks::default());
        let clicked = Arc::clone(&clicks);
        let identifier = application_identifier(layout.channel);
        let port = SystemNotifications::new(identifier, WINDOW_TITLE, move |target| clicked.on(&target)).ok()?;
        Some(Self { port: Arc::new(port), clicks })
    }

    /// Shows `notice`. The first one asks the user whether there may be any, which nothing else does; it is
    /// shown once they said so. Used on a lane.
    pub(crate) fn post(&self, notice: Notice) {
        // Whoever turned them off in the settings of the system has them off.
        if self.port.permission() == Ok(NotificationPermission::NotAsked) {
            let port = Arc::clone(&self.port);
            let answered = move |permission| {
                if permission != NotificationPermission::Denied {
                    port.post(&notice).ok();
                }
            };
            self.port.ask(Box::new(answered)).ok();
        } else {
            self.port.post(&notice).ok();
        }
    }
}

/// Where a click on what is about `page` leads. What is read of the chats and the engine is on the settings.
const fn link_to(page: NotificationPage) -> &'static str {
    match page {
        NotificationPage::Models => "codepuppy://settings?section=models",
        NotificationPage::Customization => "codepuppy://extensions",
        NotificationPage::Automations => "codepuppy://automations",
        NotificationPage::Account => "codepuppy://settings?section=account",
        NotificationPage::Settings => "codepuppy://settings?section=diagnostics",
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the clicks ask for that nobody took yet.
#[derive(Default)]
pub struct NoticeClicks(Mutex<Clicked>);

#[derive(Default)]
struct Clicked {
    launches: Vec<LaterLaunch>,
    wake: Option<Wake>,
}

impl NoticeClicks {
    fn lock(&self) -> MutexGuard<'_, Clicked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user clicked the notice about `target`. Any thread.
    pub fn on(&self, target: &NotificationTarget) {
        let link = match target {
            NotificationTarget::Run { automation, run } => link_to_run(automation, run),
            NotificationTarget::Chat { session, folder } => link_to_chat(session, folder.as_ref()),
            NotificationTarget::Page(page) => link_to(*page).to_owned(),
        };
        let mut clicked = self.lock();
        clicked.launches.push(LaterLaunch { links: vec![link], is_click: true, ..LaterLaunch::default() });
        let wake = clicked.wake.clone();
        drop(clicked);
        if let Some(wake) = wake {
            wake();
        }
    }

    /// `wake` runs with every click from now on.
    pub(crate) fn on_click(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.lock().wake = Some(Arc::new(wake));
    }

    pub(crate) fn take(&self) -> Vec<LaterLaunch> {
        std::mem::take(&mut self.lock().launches)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use codepuppy_contracts::system::SystemFailure;
    use codepuppy_platform::system::notifications::Posted;

    use super::*;

    type Answer = Box<dyn FnOnce(NotificationPermission) + Send>;

    /// A notification center that shows nothing on a screen.
    pub(in crate::application) struct Center {
        permission: Mutex<NotificationPermission>,
        shown: Mutex<Vec<Notice>>,
        /// Who waits for the answer of the user.
        asked: Mutex<Vec<Answer>>,
        clicks: Arc<NoticeClicks>,
    }

    impl Center {
        pub(in crate::application) fn with(permission: NotificationPermission) -> Arc<Self> {
            let (permission, clicks) = (Mutex::new(permission), Arc::default());
            Arc::new(Self { permission, shown: Mutex::default(), asked: Mutex::default(), clicks })
        }

        pub(in crate::application) fn notices(self: &Arc<Self>) -> Notices {
            Notices { port: self.clone(), clicks: self.clicks.clone() }
        }

        pub(in crate::application) fn shown(&self) -> Vec<Notice> {
            self.shown.lock().unwrap().clone()
        }

        pub(in crate::application) fn asked(&self) -> usize {
            self.asked.lock().unwrap().len()
        }

        /// The user answers what they were asked.
        pub(in crate::application) fn answer(&self, permission: NotificationPermission) {
            *self.permission.lock().unwrap() = permission;
            let asked = std::mem::take(&mut *self.asked.lock().unwrap());
            asked.into_iter().for_each(|answer| answer(permission));
        }

        /// The user clicks `notice`.
        pub(in crate::application) fn click(&self, notice: &Notice) {
            self.clicks.on(&notice.target);
        }
    }

    impl NotificationPort for Center {
        fn permission(&self) -> Result<NotificationPermission, SystemFailure> {
            Ok(*self.permission.lock().unwrap())
        }

        fn ask(&self, answered: Answer) -> Result<(), SystemFailure> {
            self.asked.lock().unwrap().push(answered);
            Ok(())
        }

        fn post(&self, notice: &Notice) -> Result<Posted, SystemFailure> {
            match self.permission()? {
                NotificationPermission::Denied => return Err(SystemFailure::NotPermitted),
                NotificationPermission::NotAsked => panic!("without a sound: nobody asked for one"),
                NotificationPermission::Allowed | NotificationPermission::Quiet => {}
            }
            self.shown.lock().unwrap().push(notice.clone());
            Ok(Posted::Shown)
        }

        fn remove(&self, _: &[&str]) -> Result<(), SystemFailure> {
            Ok(())
        }

        fn open_settings(&self) -> Result<(), SystemFailure> {
            panic!("nobody asked for the settings")
        }
    }
}
