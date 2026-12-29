//! What a press asks for about a start that stopped, of a connector the user wrote into the configuration themselves: once
//! more, in another folder, or what the assistant finds. What it stopped at and which of these helps is the domain's.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::start::{StartId, WayOn};

use super::*;
use crate::bindings::connector_start;

/// `path` as the engine is to be told of it.
fn folder_at(path: impl Into<String>) -> Result<CanonicalDirectory, HostError> {
    CanonicalDirectory::new(path).map_err(|_| HostError::OperationRefused(Message::WorkspaceOpenProjectFailed))
}

impl ExtensionsScope {
    /// Has the engine start `connector` in `folder` once more for `window`, where no other start took the place of
    /// `before` by then. Its row says how that goes.
    fn start_again(
        &self,
        window: WindowId,
        connector: String,
        folder: CanonicalDirectory,
        before: Option<StartId>,
    ) -> Job<Self> {
        let host = Arc::clone(&self.host);
        let start = move || -> Settle<Self> {
            let is_asked = ExtensionsHost::start_again(&host, &connector, &folder, before.as_ref());
            Box::new(move |_, _, _| {
                (!is_asked).then_some(HostError::OperationRefused(Message::CustomizationConnectorFailed))
            })
        };
        Job::on(self.outside_lane(LaneName::Cloud), start).asked_in(window).within(&[])
    }
}

impl HostCore {
    /// Does in `window` what helps against what the start `of` stopped at.
    pub(in crate::application) fn help_start(&mut self, window: WindowId, of: &StartId) -> Result<(), HostError> {
        let stopped = self.extensions.view.written.get(&of.connector).and_then(|state| state.stopped(of));
        let Some((obstacle, known)) = stopped else { return Ok(()) };
        let folder = folder_at(of.folder.clone())?;
        match obstacle.way_on() {
            None => {}
            Some(WayOn::Again) => {
                let start = self.extensions.start_again(window, of.connector.clone(), folder, Some(of.clone()));
                self.submit(start)?;
            }
            Some(WayOn::OtherFolder) => {
                let from = self.settings.written().entries().works_in(&of.connector).map(str::to_owned);
                self.windows.ask_system(window, SystemAsk::ConnectorFolder(of.clone(), from));
            }
            Some(WayOn::Assistant) => {
                let words = codepuppy_ui::I18nCatalog::new(self.kernel.locale);
                let words = connector_start::question(&of.connector, known, &words);
                self.ask_about(window, folder, words)?;
            }
        }
        Ok(())
    }

    /// Has the connector of the start `of`, which worked in `from`, work in `folder` from now on, and starts it where the
    /// engine does not by that.
    fn move_connector(
        &mut self,
        window: WindowId,
        (of, from): (StartId, Option<String>),
        folder: &Path,
    ) -> Result<(), HostError> {
        let folder = folder_at(folder.to_string_lossy())?;
        let service = self.settings.capabilities().ok_or(CustomizationError::NotConnected("configuration"))?;
        let change = move || -> Settle<ExtensionsScope> {
            let moved = service.move_connector(&of.connector, from.as_deref(), folder.as_str());
            let found = service.read_document();
            Box::new(move |own, _, effects| {
                effects.settle(SettingsEffect::CapabilityRead(found));
                let starts_in = match moved {
                    Ok(moved) => moved.starts_in(folder_at(of.folder), Ok(folder))?,
                    Err(error) => return Some(error.into()),
                };
                let start = starts_in.map(|folder| own.start_again(window, of.connector, folder, None));
                start.map(|start| effects.go_on(start)).err()
            })
        };
        let change = Job::on(LaneName::Host, change).asked_in(window).within(&[]);
        Ok(self.submit(change.if_lost(|_, _, effects| effects.look_again(SettingsEffect::ReadCapability)))?)
    }
}

impl DesktopHost {
    /// The dialog [`SystemAsk::ConnectorFolder`] opened in `window` about the start `of`, with where that connector worked
    /// then, was closed: with a folder, without one, or it never came.
    pub(crate) fn connector_folder_chosen(
        &self,
        window: WindowId,
        of: (StartId, Option<String>),
        chosen: Result<Option<PathBuf>, SystemFailure>,
    ) {
        let mut core = self.core.borrow_mut();
        let begun = match chosen {
            Ok(None) => return,
            Ok(Some(folder)) => core.move_connector(window, of, &folder),
            Err(_) => Err(HostError::OperationRefused(Message::WorkspaceOpenProjectFailed)),
        };
        if let Err(error) = begun {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
