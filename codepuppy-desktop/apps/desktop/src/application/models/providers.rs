//! The page 「模型与服务商」: when the lists of models are asked for and what became of that, the dialog that
//! adds a provider or changes one, and whether a provider answers. The keys and the endpoints themselves are
//! saved like from everywhere else.

use codepuppy_models::{ListFailure, ListRefresh, byok_adapter, decode_byok_catalog_v2};
use codepuppy_platform::ProbeTarget;
use codepuppy_ui::I18nCatalog;
use feature_models::providers::{ProvidersAction, ProvidersProps};

use super::*;
use crate::bindings::providers::{self as providers_binding, ProvidersFacts, ServiceAnswer, ServiceTrouble};

/// The lists of models the platform gives out.
#[derive(Default)]
pub(super) struct Lists {
    /// What it offers the account, asked for with its credential.
    platform: ListRefresh,
    /// The account that is asked for.
    platform_of: Option<AccountEpoch>,
    /// When the platform sent the one that is in force.
    pub(super) platform_at: Option<UtcTimestamp>,
    /// The providers a user can bring a key of, which are the same for everybody.
    providers: ListRefresh,
}

/// A question to a provider whether it answers.
#[derive(Clone, Debug)]
pub(crate) enum ServiceTest {
    /// Work of this number brings the answer.
    Asked(u64),
    Answered(ServiceAnswer),
}

impl ServiceTest {
    /// The answer; `None` while it is awaited.
    pub(crate) const fn answer(&self) -> Option<&ServiceAnswer> {
        match self {
            Self::Asked(_) => None,
            Self::Answered(answer) => Some(answer),
        }
    }
}

/// What a window asks a provider for.
#[derive(Clone)]
enum Asked {
    /// Whether it answers to the key that is stored.
    Stored(ProviderId),
    /// Whether what is typed into the dialog works.
    Typed,
}

/// What a window keeps of the page while it shows it.
#[derive(Default)]
pub(super) struct ProvidersWindow {
    /// The page of the models is this one, and not the one with the picker.
    is_shown: bool,
    /// What it typed into the search over the models of the platform.
    query: String,
    tests: BTreeMap<ProviderId, ServiceTest>,
    /// The test of what is typed into the dialog now.
    typed: Option<ServiceTest>,
}

impl ProvidersWindow {
    /// The page it is on, and nothing that was typed or answered there.
    pub(super) fn emptied(&self) -> Self {
        Self { is_shown: self.is_shown, ..Self::default() }
    }

    /// The dialog says something else than what was tested.
    pub(super) fn dialog_changed(&mut self) {
        self.typed = None;
    }

    fn put(&mut self, asked: &Asked, test: ServiceTest) {
        match asked {
            Asked::Stored(provider) => drop(self.tests.insert(provider.clone(), test)),
            Asked::Typed => self.typed = Some(test),
        }
    }

    /// Whether the answer of work `seq` is still awaited.
    fn awaits(&self, asked: &Asked, seq: u64) -> bool {
        let test = match asked {
            Asked::Stored(provider) => self.tests.get(provider),
            Asked::Typed => self.typed.as_ref(),
        };
        matches!(test, Some(ServiceTest::Asked(awaited)) if *awaited == seq)
    }
}

impl ModelsWindow {
    /// Whether the page of the models is 「模型与服务商」.
    pub(crate) const fn shows_providers(&self) -> bool {
        self.providers.is_shown
    }

    /// What the window typed into the search over the models of the platform.
    pub(crate) const fn platform_query(&self) -> &str {
        self.providers.query.as_str()
    }
}

impl Own<'_, ModelsScope> {
    /// The answer to question `seq` of `window`, which may have taken it back meanwhile.
    fn service_answered(&mut self, window: WindowId, asked: &Asked, seq: u64, answer: ServiceAnswer) {
        if let Some(part) = self.window(window).filter(|part| part.providers.awaits(asked, seq)) {
            part.providers.put(asked, ServiceTest::Answered(answer));
        }
    }
}

const fn failure_of(error: CatalogFetchError) -> ListFailure {
    match error {
        CatalogFetchError::Unreachable => ListFailure::Network,
        CatalogFetchError::Unavailable | CatalogFetchError::Refused | CatalogFetchError::Unauthorized => {
            ListFailure::Server
        }
    }
}

/// Whether what kept a list from coming may be over in a moment.
const fn is_passing(error: CatalogFetchError) -> bool {
    matches!(error, CatalogFetchError::Unreachable | CatalogFetchError::Unavailable)
}

impl HostCore {
    /// The platform is asked for what it offers the account that is signed in.
    pub(super) fn begin_platform_list(&mut self) {
        self.turn_to_account();
        self.models.lists.platform.begin(self.kernel.clock.monotonic());
        self.follow_lists();
    }

    /// The platform is asked for the providers a user can bring a key of.
    pub(super) fn begin_provider_list(&mut self) {
        if self.models.catalog_feed.is_some() {
            self.models.lists.providers.begin(self.kernel.clock.monotonic());
        }
    }

    /// The list of the providers this run has is as good as before the clear. Asked for now, the next one would be
    /// the first thing in the root that was emptied.
    pub(super) fn keep_provider_list(&mut self) {
        self.models.lists.providers.came(self.kernel.clock.monotonic());
    }

    /// What was known of the way to the platform was known of the account before.
    fn turn_to_account(&mut self) {
        let (epoch, lists) = (self.account.epoch(), &mut self.models.lists);
        if lists.platform_of.replace(epoch) != Some(epoch) {
            lists.platform.end();
        }
    }

    /// The user wants both lists now.
    pub(in crate::application) fn ask_for_lists(&mut self) {
        let now = self.kernel.clock.monotonic();
        self.models.lists.platform.ask(now);
        if self.models.catalog_feed.is_some() {
            self.models.lists.providers.ask(now);
        }
        self.follow_lists();
    }

    /// Asks for each list that is due.
    pub(in crate::application) fn follow_lists(&mut self) {
        let now = self.kernel.clock.monotonic();
        self.turn_to_account();
        if self.models.lists.platform.is_due(now) {
            self.fetch_platform_catalog();
        }
        if self.models.lists.providers.is_due(now) {
            self.fetch_provider_list();
        }
    }

    /// The network gave no answer just before the list of the platform would have been asked for: that is as good
    /// as a question, and the next one follows by itself.
    pub(super) fn platform_list_unreached(&mut self) {
        self.turn_to_account();
        let now = self.kernel.clock.monotonic();
        self.models.lists.platform.begin(now);
        if self.models.lists.platform.is_due(now) {
            self.platform_list_missed(CatalogFetchError::Unreachable);
        }
    }

    /// The list of the platform did not come.
    pub(super) fn platform_list_missed(&mut self, error: CatalogFetchError) {
        let now = self.kernel.clock.monotonic();
        self.models.lists.platform.failed(now, failure_of(error), is_passing(error));
        self.kernel.redraw();
    }

    /// Whether the platform answered with a list this build reads.
    pub(super) fn platform_list_came(&mut self, is_read: bool) {
        let now = self.kernel.clock.monotonic();
        if is_read {
            self.models.lists.platform.came(now);
            self.models.lists.platform_at = Some(self.kernel.clock.now_utc());
        } else {
            self.models.lists.platform.failed(now, ListFailure::NeedsUpdate, false);
        }
        self.kernel.redraw();
    }

    /// Why the platform's list never came, once nothing tries by itself any more
    /// (`catalog-problem-watcher.tsx`). With one that is kept there is nothing the user has to do.
    pub(in crate::application) fn without_catalog(&self) -> Option<ListFailure> {
        let trouble = self.models.lists.platform.trouble().filter(|_| self.models.catalog.platform_list.is_none());
        trouble.map(|(why, _)| why)
    }

    /// Nobody is signed in whom the platform offers something.
    pub(super) fn end_platform_list(&mut self) {
        self.models.lists.platform.end();
    }

    fn fetch_provider_list(&mut self) {
        let Some(feed) = self.models.catalog_feed.clone() else { return };
        let fetch = move || -> Settle<ModelsScope> {
            let found = feed.fetch_providers();
            Box::new(move |_, _, effects| {
                effects.raise(ModelsEffect::ProvidersFetched(found));
                None
            })
        };
        let fetch = Job::on(LaneName::Models, fetch).within(&[Scope::Root]).lost_untold().if_lost(|_, _, effects| {
            effects.raise(ModelsEffect::ProvidersFetched(Err(CatalogFetchError::Unavailable)));
        });
        if self.queue(fetch).is_err() {
            self.provider_list_came(Err(CatalogFetchError::Unavailable));
        }
    }

    /// Takes the list of providers into use when it is newer than the one there is, and keeps it for the engine
    /// and the next start.
    pub(super) fn provider_list_came(&mut self, found: Result<Vec<u8>, CatalogFetchError>) {
        let now = self.kernel.clock.monotonic();
        let bytes = match found {
            Ok(bytes) => bytes,
            Err(error) => {
                return self.models.lists.providers.failed(now, failure_of(error), is_passing(error));
            }
        };
        let list = std::str::from_utf8(&bytes).ok().and_then(|text| decode_byok_catalog_v2(text).ok());
        let Some(list) = list else {
            return self.models.lists.providers.failed(now, ListFailure::NeedsUpdate, false);
        };
        self.models.lists.providers.came(now);
        let current = self.models.service.catalog_facts().byok_list.as_deref();
        let Some(newer) = list.in_place_of(current) else { return };
        // It only replaces what was known.
        self.models.service.apply(ModelsCommand::ByokCatalogArrived(newer)).ok();
        self.kernel.redraw();
        let engine = self.server.engine().cloned();
        let path = self.data_clear.root().join(codepuppy_storage::relative_path(LayoutKey::ByokCatalog));
        let keep = move || -> Settle<ModelsScope> {
            let hardening = &PlatformWriteHardening;
            let kept = codepuppy_storage::write_durable(&path, &bytes, Confidentiality::Ordinary, hardening).is_ok();
            if let Some(engine) = engine.filter(|_| kept) {
                engine.list_kept();
            }
            nothing()
        };
        // One that is not kept is fetched again by the next start.
        self.submit(Job::on(LaneName::Host, keep).within(&[Scope::Root]).lost_untold()).ok();
    }

    /// Shows the page 「模型与服务商」 in `window`.
    pub(in crate::application) fn show_providers(&mut self, window: WindowId) {
        if self.windows.get(&window).is_some_and(|state| !state.shows(Surface::Models)) {
            self.switch_surface(window, Surface::Models);
        }
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.providers.is_shown = true;
        }
        self.look_at_endpoints();
        self.windows.redraw(window);
    }

    /// `window` shows another page now. The next time nothing was searched or tested on this one yet.
    pub(in crate::application) fn providers_left(&mut self, window: WindowId) {
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.providers.is_shown = false;
            part.providers.query.clear();
            part.providers.tests.clear();
        }
    }

    /// `window` typed `text` into the search over the models of the platform.
    pub(in crate::application) fn search_platform(&mut self, window: WindowId, text: String) {
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.providers.query = text;
        }
    }

    /// `provider` has another key or is gone: how it answered before says nothing any more.
    pub(super) fn forget_tests(&mut self, provider: &ProviderId) {
        for window in self.windows.ids() {
            if let Some(part) = self.own::<ModelsScope>().window(window) {
                part.providers.tests.remove(provider);
            }
        }
    }

    /// Whom a test of `provider` asks: its address, its interface and its first model, as they are in force, with the
    /// key that is stored for that address.
    fn service_of(&self, provider: &ProviderId) -> Option<(ProbeTarget, Option<Redacted<String>>)> {
        let (key, account) = (Redacted::default(), self.account.service());
        if let Some(adapter) = byok_adapter(provider.as_str()) {
            let list = self.models.service.catalog_facts().byok_list.as_deref()?;
            let model = list.provider(provider.as_str())?.tested()?.as_str().to_owned();
            let api = providers_binding::api_of(adapter.protocol);
            let target = ProbeTarget { api, base_url: adapter.base_url.to_owned(), model, key };
            return Some((target, account.and_then(|account| account.byok_key(provider))));
        }
        let entry = self.models.service.snapshot().custom_providers.as_ref()?.get(provider)?;
        let model = entry.tested()?.as_str().to_owned();
        let api = providers_binding::api_of(entry.protocol);
        let target = ProbeTarget { api, base_url: entry.base_url.clone(), model, key };
        Some((target, account.and_then(|account| account.service_key(&models_binding::place_of(entry)))))
    }

    /// Asks `provider` whether it answers to its stored key.
    fn test_stored(&mut self, window: WindowId, provider: ProviderId) -> Result<(), HostError> {
        // Removed since the row was drawn.
        let Some((target, key)) = self.service_of(&provider) else { return Ok(()) };
        self.ask_service(window, Asked::Stored(provider), target, key)
    }

    /// Asks the provider of the dialog whether it answers to what is typed. Where no key is, it is asked with
    /// the one that is stored.
    fn test_typed(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(form) = self.own::<ModelsScope>().form(window).cloned() else { return Ok(()) };
        let asked = match &form.built_in {
            Some(provider) => self.service_of(provider),
            None => {
                Some((providers_binding::typed_service(&form), self.stored_key(window, &form).and_then(|(_, key)| key)))
            }
        };
        let Some((target, stored)) = asked else { return Ok(()) };
        self.ask_service(window, Asked::Typed, target, models_binding::typed_key(&form).or(stored))
    }

    /// Asks `target` for `window` with `key`. Both are taken as they are now, so what is stored meanwhile goes to
    /// nobody it was not stored for.
    fn ask_service(
        &mut self,
        window: WindowId,
        asked: Asked,
        target: ProbeTarget,
        key: Option<Redacted<String>>,
    ) -> Result<(), HostError> {
        let feed = self.models.catalog_feed.clone().ok_or(HostError::AccountUnavailable)?;
        // Every job counts, so no other question has this number.
        let seq = self.kernel.submitted;
        let (of, lost) = (asked.clone(), asked.clone());
        let ask = move || -> Settle<ModelsScope> {
            let answer = match key {
                Some(key) => feed.ask_service(ProbeTarget { key, ..target }).map_err(ServiceTrouble::Probe),
                None => Err(ServiceTrouble::NoKey),
            };
            Box::new(move |own, _, _| {
                own.service_answered(window, &of, seq, answer);
                None
            })
        };
        let ask = Job::on(LaneName::Models, ask).within(&[]).lost_untold().if_lost(move |own, _, _| {
            own.service_answered(window, &lost, seq, Err(ServiceTrouble::Unfinished));
        });
        self.submit(ask)?;
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.providers.put(&asked, ServiceTest::Asked(seq));
        }
        Ok(())
    }

    /// Opens the dialog of `window` with `form`.
    fn open_dialog(&mut self, window: WindowId, form: CustomProviderForm) {
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.open_form(Some(form));
        }
    }

    /// The page of `state`, whose window resolves the models as `models` says.
    pub(in crate::application) fn providers_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
        models: &ModelsSnapshot,
    ) -> ProvidersProps {
        let part = state.parts.models();
        let now = self.kernel.clock.now_utc();
        let facts = ProvidersFacts {
            models,
            lists: self.models.service.catalog_facts(),
            keys: &self.models.keys,
            tests: &part.providers.tests,
            platform_trouble: self.models.lists.platform.trouble(),
            platform_at: self.models.lists.platform_at,
            now,
            offset: self.shell.offset_at(now),
            new_chat: settings.ui.as_ref().map(|ui| ui.value.models.new_chat.as_str()),
            refused: state.parts.settings().refusal(settings),
        };
        let catalog = I18nCatalog::new(state.summary.locale);
        ProvidersProps {
            is_reading: !self.start.account_known(),
            is_damaged: self.models.custom.list == CustomListState::Damaged,
            platform: providers_binding::platform(&facts, &part.providers.query, &catalog),
            dialog: part
                .form
                .as_ref()
                .map(|form| providers_binding::dialog(&facts, form.clone(), part.providers.typed.as_ref(), &catalog)),
            ..providers_binding::props(&facts, &catalog)
        }
    }
}

impl DesktopHost {
    /// Shows the page 「模型与服务商」 in `window` with the dialog that adds an endpoint. One that is open
    /// already keeps what was typed.
    pub(in crate::application) fn add_endpoint(&self, window: WindowId) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.show_providers(window);
        let mut own = core.own::<ModelsScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        if part.form().is_none_or(|form| form.built_in.is_some()) {
            part.open_form(Some(CustomProviderForm::adding(None)));
        }
        Ok(())
    }

    /// Does what the page 「模型与服务商」 of `window` asks for.
    pub fn providers_action(&self, window: WindowId, action: ProvidersAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.windows.redraw(window);
        let mut own = core.own::<ModelsScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        match action {
            ProvidersAction::SetNewChatModel(reference) => core.set_new_chat_model(window, reference)?,
            ProvidersAction::OpenAccount => core.switch_surface(window, Surface::Account),
            ProvidersAction::Add => {
                let list = core.models.service.catalog_facts().byok_list.as_deref();
                let first = list.and_then(|list| list.providers.first()).map(|provider| provider.id.clone());
                core.open_dialog(window, CustomProviderForm::adding(first));
            }
            ProvidersAction::UpdateKey(provider) => {
                core.open_dialog(window, CustomProviderForm::for_key_of(provider));
            }
            ProvidersAction::Edit(provider) => core.edit_custom_form(window, &provider)?,
            ProvidersAction::Switch { id, is_on } => core.toggle_custom(Some(window), id, is_on)?,
            ProvidersAction::RemoveKey(provider) => core.remove_provider_key(window, provider)?,
            ProvidersAction::Remove(provider) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider))?;
            }
            ProvidersAction::Test(provider) => core.test_stored(window, provider)?,
            ProvidersAction::Repair => core.repair_endpoints(window)?,
            ProvidersAction::ReadLists => core.ask_for_lists(),
            ProvidersAction::ClearSearch => part.providers.query.clear(),
            ProvidersAction::Choose(provider) => part.change_form(|form| form.choose(provider)),
            ProvidersAction::SetProtocol(protocol) => part.change_form(|form| form.set_protocol(protocol)),
            ProvidersAction::SetImages(on) => part.change_form(|form| form.set_images(on)),
            ProvidersAction::TestTyped => core.test_typed(window)?,
            ProvidersAction::Save if part.form().is_some_and(|form| form.built_in.is_some()) => {
                core.save_provider_key(window)?;
            }
            ProvidersAction::Save => core.save_custom_form(window)?,
            ProvidersAction::Close => part.open_form(None),
        }
        Ok(())
    }
}
