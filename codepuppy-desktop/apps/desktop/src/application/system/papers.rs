//! What there is to read about the application: what it is, the licences of what is in it and how to remove it.

use codepuppy_platform::system::files::Handed;

use super::super::receipts::{Job, Settle};
use super::*;

/// How the application is removed, with what it leaves on the computer. The page is the one of the released client.
const UNINSTALL_URL: &str = "https://github.com/impharaon/alpha-code/blob/alpha/docs/runbooks/uninstall.md";

impl Own<'_, SystemScope> {
    /// `window` says what this application is, or not any more.
    pub(in crate::application) fn show_about(&mut self, window: WindowId, is_open: bool) -> Result<(), HostError> {
        self.window(window).ok_or(HostError::UnknownWindow)?.reads_about = is_open;
        self.redraw(window);
        Ok(())
    }
}

impl HostCore {
    /// Opens the licences of what is in the application, as they lie in it.
    pub(in crate::application) fn open_licences(&mut self, window: WindowId) -> Result<(), HostError> {
        const MISSING: HostError = HostError::OperationRefused(Message::LicencesMissing);
        let there = self.system.licences.clone().zip(self.system.files.clone());
        let (licences, files) = there.ok_or(MISSING)?;
        let open = move || -> Settle<SystemScope> {
            let opened = files.open(Handed::Own(&licences), None);
            Box::new(move |_, _, _| opened.err().map(|_| MISSING))
        };
        Ok(self.submit(Job::on(LaneName::Files, open).asked_in(window).within(&[]))?)
    }

    pub(in crate::application) fn open_uninstall_help(&mut self, window: WindowId) {
        self.windows.ask_system(window, SystemAsk::OpenLink(UNINSTALL_URL.to_owned()));
    }
}
