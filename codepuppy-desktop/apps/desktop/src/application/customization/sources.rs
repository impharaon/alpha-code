//! Extensions from outside the catalogue: what a press on the page asks of a source, on which lane, and how it goes on
//! with what comes of it. What a source is, what it may hold and what the page shows of it is the domain's.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::sources::desk::Came;
use codepuppy_extensions::sources::{Found, Plugin, SourcePorts, SourceRefusal};

use super::*;
use crate::bindings::sources::{lacks, notice};

impl Own<'_, ExtensionsScope> {
    /// `window` typed `text` as the address of a source.
    pub(in crate::application) fn type_source(&mut self, window: WindowId, text: &str) {
        if let Some(page) = self.window(window) {
            page.presses.sources.typed(text);
        }
    }

    /// What was `asked` of a source for `press` is there: it is installed as anything else is, or the page shows it.
    fn came(&mut self, press: Press, asked: Asked, found: Result<Found, SourceRefusal>, effects: &mut Effects) -> Step {
        let Some(page) = self.window(press.window) else { return Step::Ends(None) };
        let Plugin { made, missing } = match page.presses.sources.found(asked, found) {
            Came::Plugin(plugin) => *plugin,
            Came::Refused(why) => return Step::Ends(Some(notice(&why))),
            Came::Shown | Came::Late => return Step::Ends(None),
        };
        let Ok(mut installing) = imported(&made.plugin, InstallScope::Global) else {
            return Step::Ends(Some(notice(&SourceRefusal::Unreadable)));
        };
        if !missing.is_empty() {
            installing.said = lacks(&missing);
            page.told.tell(Some(installing.said.clone()));
        }
        page.presses.begin(press.number, Awaited::Package(installing.item.id.clone()));
        let open = self.windows().into_iter().collect();
        effects.go_on(self.install_job(press, installing, move |host| {
            host.request_found((press.window, press.account), &open, made, LedgerScope::Global)
        }));
        Step::GoesOn
    }
}

impl HostCore {
    /// Asks a source for `window`, which waits for what was `asked`. It may take minutes and holds nothing else up.
    fn ask_source(
        &mut self,
        window: WindowId,
        asked: Asked,
        ask: impl FnOnce(&dyn SourcePorts) -> Result<Found, SourceRefusal> + Send + 'static,
    ) -> Result<(), HostError> {
        let begun = self.press_in(window).and_then(|press| {
            let host = Arc::clone(&self.extensions.host);
            let read = move || {
                let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
                Ok(ask(&sources))
            };
            let read = press.outside(self.kernel.lanes.source(), read, move |own, found, effects| {
                own.came(press, asked, found, effects)
            });
            self.begin_press(press, Awaited::Source(asked), read)
        });
        if begun.is_err()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            page.presses.sources.give_up(asked);
        }
        begun
    }

    /// Adds what is at the address `window` typed.
    pub(super) fn add_from_address(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut own = self.own::<ExtensionsScope>();
        let Some((asked, address)) = own.window(window).and_then(|page| page.presses.sources.ask_for_address()) else {
            return Ok(());
        };
        self.ask_source(window, asked, move |ports| Found::at_address(&address, ports))
    }

    /// Adds the one at `at` of the list `window` shows.
    pub(super) fn add_from_market(&mut self, window: WindowId, at: usize) -> Result<(), HostError> {
        let mut own = self.own::<ExtensionsScope>();
        let Some((asked, market)) = own.window(window).and_then(|page| page.presses.sources.take(at)) else {
            return Ok(());
        };
        self.ask_source(window, asked, move |ports| market.take(at, ports))
    }
}

impl DesktopHost {
    /// The dialog [`crate::shell::SystemAsk::ExtensionFolder`] opened in `window` was closed: with a folder, without
    /// one, or it never came.
    pub(crate) fn extension_folder_chosen(&self, window: WindowId, chosen: Result<Option<PathBuf>, SystemFailure>) {
        let mut core = self.core.borrow_mut();
        let begun = match chosen {
            Ok(None) => return,
            Ok(Some(folder)) => {
                let mut own = core.own::<ExtensionsScope>();
                let Some(asked) = own.window(window).map(|page| page.presses.sources.ask_for_folder()) else { return };
                core.ask_source(window, asked, move |ports| Found::in_folder(&folder.to_string_lossy(), ports))
            }
            Err(_) => Err(HostError::OperationRefused(Message::CustomizationFolderUnread)),
        };
        if let Err(error) = begun {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
