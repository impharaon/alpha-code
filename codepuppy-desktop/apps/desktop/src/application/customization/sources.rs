//! Extensions from outside the catalogue: what a press on the page asks of a source, on which lane, and how it goes on
//! with what comes of it. What a source is, what it may hold and what the page shows of it is the domain's.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::sources::desk::{Came, Wanted};
use codepuppy_extensions::sources::search::Answered;
use codepuppy_extensions::sources::{Found, Plugin, SourceRefusal};

use super::*;
use crate::bindings::sources::{lacks, notice};

impl Own<'_, ExtensionsScope> {
    /// `window` typed `text` as the address of a source.
    pub(in crate::application) fn type_source(&mut self, window: WindowId, text: &str) {
        if let Some(page) = self.window(window) {
            page.presses.sources.typed(text);
        }
    }

    /// What a source was asked for `window` came to this: the page shows it, and the rest is asked for.
    fn looked(&mut self, window: WindowId, answered: Answered, effects: &mut Effects) {
        let at = self.clock.now_utc();
        let own = self.both(window);
        let rest = own.map(|(own, page)| page.presses.sources.looked(answered, at, &own.refers)).unwrap_or_default();
        effects.raise(ExtensionsEffect::LookOutside(window, rest));
    }

    /// Nobody could ask for `query`, of what `window` looks for.
    fn not_looked(&mut self, window: WindowId, query: Query) {
        let at = self.clock.now_utc();
        if let Some((own, page)) = self.both(window) {
            page.presses.sources.lost(query, at, &own.refers);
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
    /// `window` typed `text` as what it looks for: in the list, and at the sources.
    pub(in crate::application) fn type_search(&mut self, window: WindowId, text: &str) {
        let mut own = self.own::<ExtensionsScope>();
        let Some(page) = own.window(window) else { return };
        page.leave().show(Shown::List);
        let query = page.presses.sources.search_for(text);
        self.look_outside(window, query);
    }

    /// Asks for what `window` wants to know, each thing beside the others.
    pub(super) fn look_outside(&mut self, window: WindowId, queries: impl IntoIterator<Item = Query>) {
        for query in queries {
            let (host, unasked, lost) = (Arc::clone(&self.extensions.host), query.clone(), query.clone());
            let ask = move || {
                let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
                let answered = query.answer(&sources);
                Box::new(move |own: &mut Own<'_, ExtensionsScope>, _: Standing, effects: &mut Effects| {
                    own.looked(window, answered, effects);
                    None
                }) as Settle<ExtensionsScope>
            };
            let ask = Job::on(self.kernel.lanes.source(), ask).asked_in(window).within(&[Scope::Window]).lost_untold();
            if self.submit(ask.if_lost(move |own, _, _| own.not_looked(window, lost))).is_err() {
                self.own::<ExtensionsScope>().not_looked(window, unasked);
            }
        }
    }

    /// Asks a source for what `window` chose of it. It may take minutes and holds nothing else up.
    pub(super) fn ask_source(
        &mut self,
        window: WindowId,
        choose: impl FnOnce(&mut SourceDesk) -> Option<(Asked, Wanted)>,
    ) -> Result<(), HostError> {
        let mut own = self.own::<ExtensionsScope>();
        let Some((asked, wanted)) = own.window(window).and_then(|page| choose(&mut page.presses.sources)) else {
            return Ok(());
        };
        let begun = self.press_in(window).and_then(|press| {
            let host = Arc::clone(&self.extensions.host);
            let fetch = move || {
                let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
                Ok(wanted.fetch(&sources))
            };
            let fetch = press.outside(self.kernel.lanes.source(), fetch, move |own, found, effects| {
                own.came(press, asked, found, effects)
            });
            self.begin_press(press, Awaited::Source(asked), fetch)
        });
        if begun.is_err()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            page.presses.sources.give_up(asked);
        }
        begun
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
                let folder = folder.to_string_lossy().into_owned();
                core.ask_source(window, |desk| Some(desk.ask_for_folder(folder)))
            }
            Err(_) => Err(HostError::OperationRefused(Message::CustomizationFolderUnread)),
        };
        if let Err(error) = begun {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
