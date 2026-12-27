//! The page 「模型与服务商」: when the lists of models are asked for and what became of that, the dialog that
//! adds a provider or changes one, and whether a provider answers.

use codepuppy_models::{Event as ModelsEvent, FetchFailure, ListFailure, ProviderFetchTicket};
use codepuppy_platform::ProbeTarget;
use codepuppy_ui::I18nCatalog;
use feature_models::providers::{ProvidersAction, ProvidersProps};

use super::*;
use crate::bindings::providers::{self as providers_binding, ProvidersFacts, ServiceAnswer, ServiceTrouble};

/// A question to a provider whether it answers.
#[derive(Clone, Debug)]
pub(crate) enum ServiceTest {
    Asked(u64),
    Answered(ServiceAnswer),
}

impl ServiceTest {
    pub(crate) const fn answer(&self) -> Option<&ServiceAnswer> {
        match self {
            Self::Asked(_) => None,
            Self::Answered(answer) => Some(answer),
        }
    }
}

#[derive(Clone)]
enum Asked {
    Stored(ProviderId),
    Typed,
}

#[derive(Default)]
pub(super) struct ProvidersWindow {
    is_shown: bool,
    query: String,
    tests: BTreeMap<ProviderId, ServiceTest>,
    typed: Option<ServiceTest>,
}

impl ProvidersWindow {
    pub(super) fn emptied(&self) -> Self {
        Self { is_shown: self.is_shown, ..Self::default() }
    }

    pub(super) fn dialog_changed(&mut self) {
        self.typed = None;
    }

    fn leave(&mut self) {
        self.is_shown = false;
        self.query.clear();
        self.tests.clear();
    }

    fn put(&mut self, asked: &Asked, test: ServiceTest) {
        match asked {
            Asked::Stored(provider) => drop(self.tests.insert(provider.clone(), test)),
            Asked::Typed => self.typed = Some(test),
        }
    }

    fn awaits(&self, asked: &Asked, seq: u64) -> bool {
        let test = match asked {
            Asked::Stored(provider) => self.tests.get(provider),
            Asked::Typed => self.typed.as_ref(),
        };
        matches!(test, Some(ServiceTest::Asked(awaited)) if *awaited == seq)
    }
}

impl ModelsWindow {
    pub(crate) const fn shows_providers(&self) -> bool {
        self.providers.is_shown
    }

    pub(crate) const fn platform_query(&self) -> &str {
        self.providers.query.as_str()
    }
}

impl Own<'_, ModelsScope> {
    pub(super) fn open_dialog(&mut self, window: WindowId, form: CustomProviderForm) {
        if let Some(part) = self.window(window) {
            part.open_form(Some(form));
            self.redraw(window);
        }
    }

    pub(super) fn leave_providers(&mut self, window: WindowId) {
        if let Some(part) = self.window(window) {
            part.providers.leave();
        }
    }

    pub(super) fn search_platform(&mut self, window: WindowId, text: String) {
        if let Some(part) = self.window(window) {
            part.providers.query = text;
            self.redraw(window);
        }
    }

    pub(super) fn forget_tests(&mut self, provider: &ProviderId) {
        for window in self.windows() {
            let mut changed = false;
            if let Some(part) = self.window(window) {
                changed |= part.providers.tests.remove(provider).is_some();
                if let Some(form) = part.form.as_mut() {
                    if form.built_in.as_ref() == Some(provider) {
                        form.seen.key += 1;
                        part.providers.dialog_changed();
                        changed = true;
                    } else if form.editing.as_ref() == Some(provider) && form.api_key.expose_secret().trim().is_empty()
                    {
                        part.providers.dialog_changed();
                        changed = true;
                    }
                }
            }
            if changed {
                self.redraw(window);
            }
        }
    }

    fn service_answered(&mut self, window: WindowId, asked: &Asked, seq: u64, answer: ServiceAnswer) {
        if let Some(part) = self.window(window).filter(|part| part.providers.awaits(asked, seq)) {
            part.providers.put(asked, ServiceTest::Answered(answer));
            self.redraw(window);
        }
    }
}

pub(super) const fn fetch_failure(error: CatalogFetchError) -> FetchFailure {
    FetchFailure {
        failure: match error {
            CatalogFetchError::Unreachable => ListFailure::Network,
            CatalogFetchError::Unavailable | CatalogFetchError::Refused | CatalogFetchError::Unauthorized => {
                ListFailure::Server
            }
        },
        is_passing: matches!(error, CatalogFetchError::Unreachable | CatalogFetchError::Unavailable),
    }
}

impl ModelsScope {
    fn service_of(
        &self,
        account: Option<&Arc<codepuppy_account::AccountService>>,
        provider: &ProviderId,
    ) -> Option<(ProbeTarget, Option<Redacted<String>>)> {
        let (protocol, base_url, model, is_byok) = self.service.probe_endpoint(provider)?;
        let key = account.and_then(|account| {
            if is_byok {
                account.byok_key(provider)
            } else {
                account.service_key(&ServiceAt { provider: provider.clone(), address: base_url.clone() })
            }
        });
        let target =
            ProbeTarget { api: providers_binding::api_of(protocol), base_url, model, key: Redacted::default() };
        Some((target, key))
    }
}

impl HostCore {
    pub(in crate::application) fn ask_for_lists(&mut self) {
        let (epoch, now) = (self.account.epoch(), self.kernel.clock.monotonic());
        self.apply_models_event(ModelsEvent::AskForLists { epoch, now });
    }

    pub(in crate::application) fn follow_lists(&mut self) {
        let (epoch, now) = (self.account.epoch(), self.kernel.clock.monotonic());
        self.apply_models_event(ModelsEvent::FollowLists { epoch, now });
    }

    pub(in crate::application) fn without_catalog(&self) -> Option<ListFailure> {
        self.models.service.without_catalog()
    }

    pub(super) fn fetch_provider_list(&mut self, ticket: ProviderFetchTicket) {
        let Some(feed) = self.models.catalog_feed.clone() else { return };
        let fetch = move || -> Settle<ModelsScope> {
            let found = feed.fetch_providers();
            Box::new(move |_, _, effects| {
                effects.raise(ModelsEffect::ProvidersFetched(ticket, found));
                None
            })
        };
        let fetch = Job::on(LaneName::Models, fetch).draws_what_it_says().within(&[Scope::Root]).lost_untold().if_lost(
            move |_, _, effects| {
                effects.raise(ModelsEffect::ProvidersFetched(ticket, Err(CatalogFetchError::Unavailable)));
            },
        );
        if self.queue(fetch).is_err() {
            let now = self.kernel.clock.monotonic();
            self.apply_models_event(ModelsEvent::ProvidersCatalogFetched {
                ticket,
                now,
                result: Err(fetch_failure(CatalogFetchError::Unavailable)),
            });
        }
    }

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

    pub(in crate::application) fn providers_left(&mut self, window: WindowId) {
        self.own::<ModelsScope>().leave_providers(window);
    }

    pub(in crate::application) fn search_platform(&mut self, window: WindowId, text: String) {
        self.own::<ModelsScope>().search_platform(window, text);
    }

    fn test_stored(&mut self, window: WindowId, provider: ProviderId) -> Result<(), HostError> {
        let Some((target, key)) = self.models.service_of(self.account.service(), &provider) else { return Ok(()) };
        self.ask_service(window, Asked::Stored(provider), target, key)
    }

    fn test_typed(&mut self, window: WindowId, seen: FormSeen) -> Result<(), HostError> {
        let Some(form) = self.own::<ModelsScope>().form(window).cloned() else { return Ok(()) };
        if form.seen != seen {
            self.windows.redraw(window);
            return Ok(());
        }
        let account = self.account.service();
        let asked = match &form.built_in {
            Some(provider) => self.models.service_of(account, provider),
            None => {
                let stored = self
                    .windows
                    .get(&window)
                    .and_then(|s| self.models.stored_key(account, s.parts.models(), &form))
                    .and_then(|(_, key)| key);
                Some((providers_binding::typed_service(&form), stored))
            }
        };
        let Some((target, stored)) = asked else { return Ok(()) };
        self.ask_service(window, Asked::Typed, target, models_binding::typed_key(&form).or(stored))
    }

    fn ask_service(
        &mut self,
        window: WindowId,
        asked: Asked,
        target: ProbeTarget,
        key: Option<Redacted<String>>,
    ) -> Result<(), HostError> {
        let feed = self.models.catalog_feed.clone().ok_or(HostError::AccountUnavailable)?;
        let (seq, of, lost) = (self.kernel.submitted, asked.clone(), asked.clone());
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
        let ask =
            Job::on(LaneName::Models, ask).draws_what_it_says().within(&[]).lost_untold().if_lost(move |own, _, _| {
                own.service_answered(window, &lost, seq, Err(ServiceTrouble::Unfinished));
            });
        self.submit(ask)?;
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.providers.put(&asked, ServiceTest::Asked(seq));
        }
        Ok(())
    }

    pub(in crate::application) fn providers_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
        models: &ModelsSnapshot,
    ) -> ProvidersProps {
        let (part, now) = (state.parts.models(), self.kernel.clock.now_utc());
        let facts = ProvidersFacts {
            models,
            lists: self.models.service.catalog_facts(),
            keys: &self.models.keys,
            tests: &part.providers.tests,
            platform_trouble: self.models.service.platform_trouble(),
            platform_at: self.models.service.platform_at(),
            now,
            offset: self.shell.offset_at(now),
            new_chat: settings.ui.as_ref().map(|ui| ui.value.models.new_chat.as_str()),
            refused: state.parts.settings().refusal(settings),
        };
        let catalog = I18nCatalog::new(state.summary.locale);
        ProvidersProps {
            is_reading: !self.start.account_known(),
            is_damaged: self.models.custom_list() == CustomListState::Damaged,
            platform: providers_binding::platform(&facts, &part.providers.query, &catalog),
            dialog: part
                .form()
                .map(|form| providers_binding::dialog(&facts, form.clone(), part.providers.typed.as_ref(), &catalog)),
            ..providers_binding::props(&facts, &catalog)
        }
    }
}

impl DesktopHost {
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

    pub fn providers_action(&self, window: WindowId, action: ProvidersAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.windows.redraw(window);
        match action {
            ProvidersAction::SetNewChatModel(reference) => core.set_new_chat_model(window, reference)?,
            ProvidersAction::OpenAccount => core.switch_surface(window, Surface::Account),
            ProvidersAction::Add => {
                let list = core.models.service.catalog_facts().byok_list.as_deref();
                let first = list.and_then(|list| list.providers.first()).map(|provider| provider.id.clone());
                core.own::<ModelsScope>().open_dialog(window, CustomProviderForm::adding(first));
            }
            ProvidersAction::UpdateKey(provider) => {
                core.own::<ModelsScope>().open_dialog(window, CustomProviderForm::for_key_of(provider));
            }
            ProvidersAction::Edit(provider) => core.own::<ModelsScope>().edit_custom_form(window, &provider)?,
            ProvidersAction::Switch { id, is_on } => core.toggle_custom(Some(window), id, is_on)?,
            ProvidersAction::RemoveKey(provider) => core.remove_provider_key(window, provider)?,
            ProvidersAction::Remove(provider) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider))?;
            }
            ProvidersAction::Test(provider) => core.test_stored(window, provider)?,
            ProvidersAction::Repair => core.repair_endpoints(window)?,
            ProvidersAction::ReadLists => core.ask_for_lists(),
            ProvidersAction::ClearSearch => core.own::<ModelsScope>().in_window(window, |p| p.providers.query.clear()),
            ProvidersAction::Choose(provider) => {
                core.own::<ModelsScope>().in_window(window, |p| p.choose_provider(provider))
            }
            ProvidersAction::SetProtocol(protocol) => {
                core.own::<ModelsScope>().in_window(window, |p| p.set_protocol(protocol))
            }
            ProvidersAction::SetImages(on) => core.own::<ModelsScope>().in_window(window, |p| p.set_images(on)),
            ProvidersAction::TestTyped(seen) => core.test_typed(window, seen)?,
            ProvidersAction::Save(seen)
                if core.own::<ModelsScope>().form(window).is_some_and(|f| f.built_in.is_some()) =>
            {
                core.save_provider_key(window, Some(seen))?;
            }
            ProvidersAction::Save(seen) => core.save_custom_form(window, Some(seen))?,
            ProvidersAction::Close => core.own::<ModelsScope>().in_window(window, |p| p.open_form(None)),
        }
        Ok(())
    }
}
