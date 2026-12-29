//! Extensions from outside the catalogue: what a press on the page asks of a source, on which lane, and how it goes on
//! with what comes of it. What a source is, what it may hold, what of it is newer and what the page shows of all that is
//! the domain's.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::sources::desk::{Came, Reply, Wanted};
use codepuppy_extensions::sources::newer::Here;
use codepuppy_extensions::sources::{Found, Plugin, SourceRefusal};

use super::*;
use crate::bindings::sources::{lacks, notice};

/// What is installed, as a check for something newer goes by it.
pub(super) fn here(view: &ExtensionsView) -> impl Iterator<Item = Here<'_>> {
    view.packages.iter().map(|PackageView { package, update, is_withdrawn, .. }| Here {
        key: &package.key,
        manifest: &package.manifest_digest,
        facts: &package.facts,
        is_from_catalog: package.is_from_catalog,
        is_outdated: update.is_some(),
        is_withdrawn: *is_withdrawn,
    })
}

impl Own<'_, ExtensionsScope> {
    /// `window` typed `text` as the address of a source.
    pub(in crate::application) fn type_source(&mut self, window: WindowId, text: &str) {
        if let Some(page) = self.window(window) {
            page.presses.sources.typed(text);
        }
    }

    /// What a source was asked for `window` came to this: the page shows it, and the rest is asked for.
    fn heard(&mut self, window: WindowId, reply: Reply, effects: &mut Effects) {
        let at = self.clock.now_utc();
        let Some((own, page)) = self.both(window) else { return };
        let rest = page.presses.sources.heard(reply, at, &own.refers);
        page.tell_checked();
        effects.raise(ExtensionsEffect::LookOutside(window, rest));
    }

    /// What was `asked` of a source for `press` is there: it is installed in `scope` as anything else is, or the page
    /// shows it.
    fn came(
        &mut self,
        press: Press,
        asked: Asked,
        scope: LedgerScope,
        found: Result<Found, SourceRefusal>,
        effects: &mut Effects,
    ) -> Step {
        let Some((own, page)) = self.both(press.window) else { return Step::Ends(None) };
        let Plugin { made, missing } = match page.presses.sources.found(asked, found) {
            Came::Plugin(plugin) => *plugin,
            Came::Refused(why) => return Step::Ends(Some(notice(&why))),
            Came::Shown | Came::Late => return Step::Ends(None),
        };
        let Ok(mut installing) = imported(&made.plugin, scope.install_scope()) else {
            return Step::Ends(Some(notice(&SourceRefusal::Unreadable)));
        };
        if own.view.state_of(&installing.item.id, &installing.item.scope).is_some() {
            installing.said.message = Message::CustomizationUpdated;
        }
        if !missing.is_empty() {
            installing.said = lacks(&missing);
            page.told.tell(Some(installing.said.clone()));
        }
        page.presses.begin(press.number, Awaited::Package(installing.item.id.clone()));
        let open = self.windows().into_iter().collect();
        effects.go_on(self.install_job(press, installing, move |host| {
            host.request_found((press.window, press.account), &open, made, scope)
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
    pub(super) fn look_outside(&mut self, window: WindowId, inquiries: impl IntoIterator<Item = Inquiry>) {
        for inquiry in inquiries {
            let (host, lost) = (Arc::clone(&self.extensions.host), inquiry.clone());
            let ask = move || {
                let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
                let reply = inquiry.answer(&sources);
                told(move |own: &mut Own<'_, ExtensionsScope>, _, effects| own.heard(window, reply, effects))
            };
            let ask = Job::on(self.kernel.lanes.source(), ask).asked_in(window).within(&[Scope::Window]).lost_untold();
            self.go_on(ask.if_lost(move |own, _, effects| own.heard(window, lost.lost(), effects))).ok();
        }
    }

    /// `window` wants to know what is newer than what is installed, or than `only` that.
    pub(super) fn check(&mut self, window: WindowId, only: Option<PackageKey>) -> Result<(), HostError> {
        let project = self.chat_project(window).map(|(project, ..)| project);
        let press = self.press_in(window)?;
        let mut own = self.own::<ExtensionsScope>();
        let Some((scope, page)) = own.both(window) else { return Ok(()) };
        let asked = page.presses.sources.check(here(&scope.view), project.as_ref(), only.as_ref());
        let Some((asks_catalog, others)) = asked else { return Ok(()) };
        self.look_outside(window, others);
        let refresh = asks_catalog.then(|| self.extensions.refresh_catalog(press));
        let begun = refresh.map_or(Ok(()), |refresh| self.begin_press(press, Awaited::Catalog, refresh));
        if let Some(page) = self.own::<ExtensionsScope>().window(window) {
            if begun.is_err() {
                page.presses.sources.catalog_asked();
            }
            // There may be nobody to ask.
            page.tell_checked();
        }
        begun
    }

    /// Installs what there is that is newer than the installed `item`: what the catalogue has, or its own source.
    pub(super) fn update(&mut self, window: WindowId, item: ItemRef) -> Result<(), HostError> {
        let row = self.extensions.view.package(&item.id, &item.scope);
        if row.is_some_and(|row| row.update.is_some()) {
            let press = self.press_in(window)?;
            return self.install(press, item);
        }
        let scope = ledger_scope(item.scope.clone(), self.chat_project(window))?;
        self.ask_source(window, scope, |desk| desk.update(&PackageKey { id: item.id, scope: item.scope }))
    }

    /// Goes on with what the windows want up to date.
    pub(super) fn go_on_updating(&mut self) {
        for window in self.windows.ids() {
            let is_asked = self.extensions.view.consents.contains_key(&window);
            let next = self.own::<ExtensionsScope>().window(window).and_then(|page| page.presses.next_update(is_asked));
            if let Some(PackageKey { id, scope }) = next
                && let Err(error) = self.update(window, ItemRef { id, scope })
            {
                self.windows.tell(window, error);
            }
        }
    }

    /// Reads what a chat wants to install at the source that has it, and goes on with the install. It may take minutes and
    /// holds nothing else up.
    pub(super) fn read_for_chat(&mut self, unread: UnreadInstall<HubInstallRequest>) -> Result<(), HostError> {
        let (host, allowed) = (Arc::clone(&self.extensions.host), Arc::clone(&self.extensions.allowed));
        let (language, asked) = (language(self.kernel.locale), unread.clone());
        let go_on = move |own: &mut Own<'_, ExtensionsScope>, _: Standing, effects: &mut Effects| {
            effects.go_on(own.chats_job(move |host| {
                host.request_from_chat(&unread.asked, unread.account, &allowed, language, true).ok();
            }));
        };
        let lost = go_on.clone();
        let read = move || {
            let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
            asked.asked.asked().read(asked.has_agreed, &sources);
            told(go_on)
        };
        self.go_on(Job::on(self.kernel.lanes.source(), read).within(&[]).lost_untold().if_lost(lost))
    }

    /// Asks a source for what `window` chose of it, which is installed in `scope`. It may take minutes and holds nothing
    /// else up.
    pub(super) fn ask_source(
        &mut self,
        window: WindowId,
        scope: LedgerScope,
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
                own.came(press, asked, scope, found, effects)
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
                core.ask_source(window, LedgerScope::Global, |desk| Some(desk.ask_for_folder(folder)))
            }
            Err(_) => Err(HostError::OperationRefused(Message::CustomizationFolderUnread)),
        };
        if let Err(error) = begun {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
