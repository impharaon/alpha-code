//! What a press asks for about a start that stopped, of a connector the user wrote into the configuration themselves: once
//! more, in another folder, or what the assistant finds. What it stopped at and which of these helps is the domain's.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::start::{StartId, WayOn};

use super::*;
use crate::bindings::connector_start;
use crate::windows::Opening;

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
            Some(WayOn::OtherFolder) => self.windows.ask_system(window, SystemAsk::ConnectorFolder(of.clone())),
            Some(WayOn::Assistant) => {
                let words = codepuppy_ui::I18nCatalog::new(self.kernel.locale);
                let (text, files) = connector_start::question(&of.connector, known, &words);
                let state = self.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                // While it is on its way there it is not asked once more.
                if !state.opening.iter().any(|next| matches!(next, Opening::Question { .. })) {
                    state.opening.push_back(Opening::Question { folder, text, files });
                    self.open_waiting(window);
                }
            }
        }
        Ok(())
    }

    /// Has the connector of the start `of` work in `folder` from now on, and starts it where the engine does not by that.
    fn move_connector(&mut self, window: WindowId, of: StartId, folder: &Path) -> Result<(), HostError> {
        let folder = folder_at(folder.to_string_lossy())?;
        let service = self.settings.capabilities().ok_or(CustomizationError::NotConnected("configuration"))?;
        let change = move || -> Settle<ExtensionsScope> {
            let moved = service.move_connector(&of.connector, folder.as_str());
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
    /// The dialog [`SystemAsk::ConnectorFolder`] opened in `window` about the start `of` was closed: with a folder,
    /// without one, or it never came.
    pub(crate) fn connector_folder_chosen(
        &self,
        window: WindowId,
        of: StartId,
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
