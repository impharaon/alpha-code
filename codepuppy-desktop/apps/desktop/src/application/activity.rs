//! What goes on where the user does not look, for the title bar: the tasks of the account in the cloud and the parts of
//! the application that are fetched. Both are kept by those who do the work; here they are looked at together.

use codepuppy_cloud::activity::listed;

use super::*;
use crate::bindings::activity::{Activity, ActivityPress, ActivityStop};

impl HostCore {
    /// Looks at what goes on, and has the windows drawn again when that changed. Returns whether it did.
    pub(super) fn follow_activity(&mut self) -> bool {
        let tasks = listed(self.runs_of_mine(), self.kernel.clock.now_utc()).into_iter().map(|(run, standing)| {
            let is_asked = run.job.as_ref().is_some_and(|job| self.cloud.is_stop_asked(job));
            Activity::task(&run, standing, is_asked)
        });
        let components = self.runtimes.statuses();
        let mut goes_on: Vec<_> = components.iter().filter_map(Activity::component).chain(tasks).collect();
        // Those that are over stay behind all that go on.
        goes_on.sort_by_key(Activity::is_over);
        let is_news = self.shell.says_goes_on(goes_on);
        if is_news {
            self.kernel.redraw();
        }
        is_news
    }

    /// What each of what goes on is called by the folder it is for.
    pub(super) fn activity_folders(&self) -> Vec<Option<String>> {
        let folders: Vec<_> = self.shell.goes_on().iter().filter_map(|one| one.folder.clone()).collect();
        let mut names = self.conversation.snapshot().folder_names(&folders).into_iter();
        self.shell.goes_on().iter().map(|one| one.folder.as_ref().and_then(|_| names.next())).collect()
    }
}

impl DesktopHost {
    /// Goes to the chat that began the one the user pressed on in the title bar of `window`, or ends it.
    pub(super) fn activity_intent(&self, window: WindowId, press: ActivityPress) -> Result<(), HostError> {
        let (ActivityPress::Open(index) | ActivityPress::Stop(index)) = press;
        let one = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            state.pressed(|drawn| drawn.activity.get(index)).cloned()
        };
        let Some(one) = one else { return Ok(()) };
        match (press, one.chat, one.stop) {
            (ActivityPress::Open(_), Some((folder, session)), _) => {
                let known = self.core.borrow().conversation.snapshot().chat_folder(&session).cloned();
                // The button is on every page, and a chat of the folder the window is in changes none by itself.
                self.set_surface(window, Surface::Conversation);
                self.go_to_chat_in(window, Some(known.unwrap_or(folder)), Some(session))
            }
            (ActivityPress::Stop(_), _, Some(ActivityStop::Task(job))) => {
                self.core.borrow_mut().stop_job(Some(window), job)
            }
            (ActivityPress::Stop(_), _, Some(ActivityStop::Component(part))) => {
                self.stop_runtime(part);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
