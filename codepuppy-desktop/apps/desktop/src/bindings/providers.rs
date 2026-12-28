//! Providers binding: projects the lists of models, what is known of the keys and how the providers answered
//! into the page 「模型与服务商」. It decides nothing: what can be used is the models domain's word.

use std::collections::BTreeMap;
use std::time::Duration;

use codepuppy_account::{ByokKeyStatus, KeyMark, KeySource, StoredKeys};
use codepuppy_contracts::models::{ModelSource, ProviderId};
use codepuppy_contracts::primitives::{Redacted, UtcTimestamp};
use codepuppy_models::{
    ByokCatalogV2, CatalogFacts, CustomListState, CustomProvidersV1, ListFailure, ModelChoice, ModelRecoveryAction,
    PlatformModelV4, PricingMultiplier, ProviderProtocol, Snapshot as ModelsSnapshot,
};
use codepuppy_platform::{ModelApi, ProbeFailure, ProbeTarget};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message};
use feature_models::providers::{
    KeyView, ListTrouble, NewChatOption, NewChatView, PlatformModelRow, PlatformProps, PriceView, ProviderDialog,
    ProviderKind, ProviderName, ProviderRow, ProvidersProps, TestView,
};
use feature_models::{CustomProviderForm, EndpointProtocol, FormProblem, StoredPart};

use super::models::{place_of, typed_models};
use super::wall_time::WallTime;
use crate::application::ServiceTest;

/// The end of the id the engine has for a provider whose key the user brought.
const BYOK_SUFFIX: &str = "-byok";

/// What is said of a list with nothing in it.
const NOTHING: &str = "—";

/// Why it is not known whether a provider answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceTrouble {
    Probe(ProbeFailure),
    /// There is no key to ask it with.
    NoKey,
    /// The question ended without an answer.
    Unfinished,
}

/// How long a provider took to answer, or why it did not.
pub type ServiceAnswer = Result<Duration, ServiceTrouble>;

/// What the page is drawn from.
pub struct ProvidersFacts<'a> {
    /// The models as the window resolves them.
    pub models: &'a ModelsSnapshot,
    pub lists: &'a CatalogFacts,
    pub keys: &'a ByokKeyStatus,
    pub own_list: CustomListState,
    pub tests: &'a BTreeMap<ProviderId, ServiceTest>,
    /// Why the last list of the platform did not come, and whether it is being asked for again.
    pub platform_trouble: Option<(ListFailure, bool)>,
    /// When the one that is shown came.
    pub platform_at: Option<UtcTimestamp>,
    pub now: UtcTimestamp,
    /// How many minutes the clock on the wall is ahead of UTC.
    pub offset: i16,
    /// The saved model of new chats, as `provider/model`; `None` while the settings cannot be read.
    pub new_chat: Option<&'a str>,
    /// Why the window's last change of a setting was refused.
    pub refused: Option<Message>,
}

impl ProvidersFacts<'_> {
    fn byok(&self) -> Option<&ByokCatalogV2> {
        self.lists.byok_list.as_deref()
    }

    fn own(&self) -> Option<&CustomProvidersV1> {
        self.models.custom_providers.as_ref()
    }

    fn platform_model(&self, id: &str) -> Option<&PlatformModelV4> {
        self.lists.platform_list.as_deref()?.model(id)
    }

    /// What `provider` is called, of those the user can bring a key of or has an endpoint at.
    fn name_of(&self, provider: &ProviderId) -> String {
        let known = self.byok().and_then(|list| list.provider(provider.as_str()));
        let own = self.own().and_then(|list| list.get(provider));
        let name = known.map(|listed| &listed.name).or_else(|| own.map(|entry| &entry.display_name));
        name.cloned().unwrap_or_else(|| provider.as_str().to_owned())
    }

    fn option(&self, choice: &ModelChoice) -> NewChatOption {
        let (provider, model) = (choice.key.provider_id.as_str(), choice.key.model_id.as_str());
        let (name, of, brand) = match choice.key.source {
            ModelSource::Platform => (None, None, self.platform_model(model).map(|listed| listed.brand.clone())),
            ModelSource::Byok => {
                let id = provider.strip_suffix(BYOK_SUFFIX).unwrap_or(provider);
                let listed = self.byok().and_then(|list| list.provider(id));
                let known = listed.and_then(|entry| entry.model(model));
                let of = listed.map(|entry| entry.name.clone());
                (known.map(|entry| entry.name.clone()), of, listed.map(|entry| entry.brand.clone()))
            }
            ModelSource::Custom => (
                None,
                self.own().and_then(|list| list.get(&choice.key.provider_id)).map(|own| own.display_name.clone()),
                None,
            ),
        };
        NewChatOption {
            reference: format!("{provider}/{model}"),
            name: name.unwrap_or_else(|| choice.name.clone()),
            provider: of,
            brand,
            unavailable: choice.unavailable,
        }
    }

    fn test(&self, provider: &ProviderId, catalog: &I18nCatalog) -> Option<TestView> {
        self.tests.get(provider).map(|test| test_view(test, Message::ProvidersUsableIn, catalog))
    }

    fn rows(&self, catalog: &I18nCatalog) -> Vec<ProviderRow> {
        let key = |mark: Option<&KeyMark>| match mark {
            None if self.keys.stored != StoredKeys::Read => KeyView::Unread,
            None => KeyView::Missing,
            Some(KeyMark { source: KeySource::Environment, .. }) => KeyView::Environment,
            Some(KeyMark { source: KeySource::Saved, end }) => KeyView::Saved(end.clone()),
        };
        let row = |id: &ProviderId, name: &str, kind, mark| ProviderRow {
            id: id.clone(),
            name: name.to_owned(),
            kind,
            key: key(mark),
            test: self.test(id, catalog),
            more: catalog.filled(Message::ProvidersMore, name),
        };
        let keyed = self.byok().into_iter().flat_map(|list| &list.providers);
        let direct = keyed.filter_map(|listed| {
            let mark = self.keys.marks.get(&listed.id)?;
            Some(row(&listed.id, &listed.name, ProviderKind::Direct { brand: listed.brand.clone() }, Some(mark)))
        });
        let own = self.own().into_iter().flat_map(CustomProvidersV1::entries).map(|entry| {
            let kind = ProviderKind::Own { host: entry.host().to_owned(), is_on: entry.enabled };
            row(&entry.provider_id, &entry.display_name, kind, self.keys.services.get(&place_of(entry)))
        });
        direct.chain(own).collect()
    }
}

pub const fn api_of(protocol: ProviderProtocol) -> ModelApi {
    match protocol {
        ProviderProtocol::OpenAiCompatible => ModelApi::OpenAi,
        ProviderProtocol::AnthropicCompatible => ModelApi::Anthropic,
    }
}

/// The endpoint that is typed into `form`, without its key.
pub fn typed_service(form: &CustomProviderForm) -> ProbeTarget {
    ProbeTarget {
        api: match form.protocol {
            EndpointProtocol::OpenAi => ModelApi::OpenAi,
            EndpointProtocol::Anthropic => ModelApi::Anthropic,
        },
        base_url: form.base_url.trim().to_owned(),
        model: typed_models(form).next().unwrap_or_default().to_owned(),
        key: Redacted::default(),
    }
}

/// Why a provider did not answer as it should, in words, and behind them what it said itself.
fn trouble(trouble: &ServiceTrouble, catalog: &I18nCatalog) -> ChoiceLabel {
    match trouble {
        ServiceTrouble::Probe(ProbeFailure::Refused { status, said }) => {
            let lower = said.to_lowercase();
            let has_no_model = ["model_not_found", "model not exist"].iter().any(|name| lower.contains(name));
            let means = match status {
                _ if has_no_model => Some(catalog.text(Message::ProvidersTestNoModel)),
                401 => Some(catalog.text(Message::ProvidersTestKeyRefused)),
                403 => Some(catalog.text(Message::ProvidersTestKeyNotAllowed)),
                404 if lower.contains("model") => Some(catalog.text(Message::ProvidersTestNoModel)),
                404 => Some(catalog.text(Message::ProvidersTestNotThere)),
                200..=299 => Some(match catalog.locale() {
                    Locale::ZhCn => "没有收到模型的回答",
                    Locale::EnUs => "No model answered",
                }),
                _ => None,
            };
            let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
            let parts = [means.map(str::to_owned), Some(format!("HTTP {status}")), Some(said)];
            let parts: Vec<String> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
            ChoiceLabel::Text(parts.join(" · "))
        }
        ServiceTrouble::Probe(ProbeFailure::Timeout) => Message::ProvidersTestTimeout.into(),
        ServiceTrouble::Probe(ProbeFailure::Unreachable) => Message::ProvidersTestUnreachable.into(),
        ServiceTrouble::Probe(ProbeFailure::Address(_)) => Message::ProvidersTestAddress.into(),
        ServiceTrouble::Probe(ProbeFailure::Key) => Message::ProvidersTestKey.into(),
        ServiceTrouble::NoKey => Message::ProvidersTestNoKey.into(),
        ServiceTrouble::Unfinished => Message::ProvidersTestUnfinished.into(),
    }
}

/// `passed` has a place for how many milliseconds it took.
fn test_view(test: &ServiceTest, passed: Message, catalog: &I18nCatalog) -> TestView {
    match test.answer() {
        None => TestView::Running,
        Some(Ok(took)) => TestView::Passed(catalog.filled(passed, &took.as_millis().to_string())),
        Some(Err(why)) => TestView::Failed(trouble(why, catalog)),
    }
}

/// The page without what the window has open or typed.
pub fn props(facts: &ProvidersFacts<'_>, catalog: &I18nCatalog) -> ProvidersProps {
    ProvidersProps {
        new_chat: NewChatView {
            options: facts.models.choices.iter().map(|choice| facts.option(choice)).collect(),
            chosen: facts.new_chat.unwrap_or_default().to_owned(),
            is_usable: facts.new_chat.is_some(),
            refused: facts.refused,
        },
        needs_credit: facts.models.selected_recovery() == Some(ModelRecoveryAction::ShowExistingBillingEntry),
        providers: facts.rows(catalog),
        is_reading: facts.own_list == CustomListState::NotRead,
        is_damaged: facts.own_list == CustomListState::Damaged,
        is_unread: facts.own_list == CustomListState::Unreadable || facts.keys.stored != StoredKeys::Read,
        ..ProvidersProps::default()
    }
}

fn price(multiplier: PricingMultiplier) -> PriceView {
    let shown = |tenths: u32| format!("×{}.{}", tenths / 10, tenths % 10);
    let PricingMultiplier { input_tenths, output_tenths } = multiplier;
    let shown = if input_tenths == output_tenths {
        shown(input_tenths)
    } else {
        format!("{} / {}", shown(input_tenths), shown(output_tenths))
    };
    PriceView { shown, tenths: i64::from(input_tenths) }
}

/// What the platform offers, with what the window searches in it.
pub fn platform(facts: &ProvidersFacts<'_>, query: &str, catalog: &I18nCatalog) -> PlatformProps {
    let list = facts.lists.platform_list.as_deref();
    let multipliers = list.map(|list| &list.pricing.multipliers);
    let size = |tokens: u64| (tokens, catalog.window_size(tokens));
    let models = list.map(|list| {
        let row = |model: &PlatformModelV4| PlatformModelRow {
            id: model.id.as_str().to_owned(),
            name: model.display_name.clone(),
            brand: model.brand.clone(),
            context: size(model.limits.context_window),
            output: size(model.limits.max_output_tokens),
            reads_images: model.capabilities.image_input,
            price: list.pricing.multipliers.get(&model.id).copied().map(price),
            is_basis: model.id == list.pricing.basis_model_id,
        };
        list.models.iter().map(row).collect()
    });
    let trouble = facts.platform_trouble.map(|(why, is_asking)| {
        let reason = match why {
            ListFailure::Network => Message::ProvidersReasonNetwork,
            ListFailure::Server => Message::ProvidersReasonServer,
            ListFailure::NeedsUpdate => Message::ProvidersReasonUpdate,
        };
        let kept = facts.platform_at.filter(|_| models.is_some()).map(|at| {
            let (then, now) = (WallTime::at(at, facts.offset), WallTime::at(facts.now, facts.offset));
            let is_today = (then.year, then.month, then.day) == (now.year, now.month, now.day);
            let day = (!is_today).then_some((then.month, then.day));
            let when = catalog.moment(day, &format!("{:02}:{:02}", then.hour, then.minute));
            ChoiceLabel::Text(catalog.filled(Message::ProvidersPlatformKept, &when))
        });
        ListTrouble { says: kept.unwrap_or_else(|| reason.into()), is_asking }
    });
    PlatformProps {
        query: query.to_owned(),
        models,
        is_price_split: multipliers
            .is_some_and(|all| all.values().any(|price| price.input_tenths != price.output_tenths)),
        trouble,
    }
}

/// The dialog with `form` in it, and how the provider answered to what is typed.
pub fn dialog(
    facts: &ProvidersFacts<'_>,
    form: CustomProviderForm,
    test: Option<&ServiceTest>,
    catalog: &I18nCatalog,
) -> ProviderDialog {
    let title = match (&form.built_in, &form.editing) {
        (Some(provider), _) if !form.is_adding => {
            ChoiceLabel::Text(catalog.filled(Message::ProvidersKeyOf, &facts.name_of(provider)))
        }
        (None, Some(endpoint)) => ChoiceLabel::Text(catalog.filled(Message::ProvidersEditOf, &facts.name_of(endpoint))),
        _ => Message::ProvidersAdd.into(),
    };
    let test = test.map(|test| match test_view(test, Message::ProvidersAnswered, catalog) {
        TestView::Failed(why) => {
            let why = match why {
                ChoiceLabel::Text(words) => words,
                ChoiceLabel::Message(message) => catalog.text_or_key(message).to_owned(),
            };
            TestView::Failed(ChoiceLabel::Text(catalog.filled(Message::ProvidersNotAnswered, &why)))
        }
        other => other,
    });
    let listed = facts.byok().into_iter().flat_map(|list| &list.providers);
    let providers = listed.map(|listed| ProviderName { id: listed.id.clone(), name: listed.name.clone() });
    let elsewhere = match &form.problem {
        Some(FormProblem::Changed(parts)) => parts.iter().map(|part| elsewhere(part, catalog)).collect(),
        _ => Vec::new(),
    };
    ProviderDialog { form, title, providers: providers.collect(), test, elsewhere }
}

/// The field `part` is in, and what it says of the change that was made elsewhere.
fn elsewhere(part: &StoredPart, catalog: &I18nCatalog) -> (&'static str, String) {
    let stored = match part {
        StoredPart::Name(text) | StoredPart::BaseUrl(text) | StoredPart::Models(text) => text.as_str(),
        StoredPart::Protocol(protocol) => catalog.text(protocol.label()),
        StoredPart::Images(models) if models.is_empty() => NOTHING,
        StoredPart::Images(models) => models.as_str(),
    };
    (part.field(), catalog.filled(Message::ModelsCustomElsewhere, stored))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::AccountEpoch;
    use codepuppy_contracts::models::SelectedInvalidReason;
    use codepuppy_models::decode_model_catalog_v4;

    use super::*;

    const HOUR: i64 = 3_600_000;
    /// 2026-12-22T04:00:00Z.
    const NOW: i64 = 1_797_912_000_000;

    fn catalog() -> I18nCatalog {
        I18nCatalog::new(Locale::ZhCn)
    }

    /// What a page is drawn from, with the lists as the platform's own serializer writes them.
    struct Sample {
        models: ModelsSnapshot,
        lists: CatalogFacts,
        keys: ByokKeyStatus,
        tests: BTreeMap<ProviderId, ServiceTest>,
    }

    impl Sample {
        fn new() -> Self {
            let sample = include_str!(
                "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
            );
            let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
            let platform = decode_model_catalog_v4(&sample["value"].to_string()).unwrap();
            let platform_list = Some(std::sync::Arc::new(platform));
            Self {
                models: ModelsSnapshot::initial(AccountEpoch::new(1)),
                lists: CatalogFacts { platform_list, ..CatalogFacts::shipped() },
                keys: ByokKeyStatus::default(),
                tests: BTreeMap::new(),
            }
        }

        fn facts(&self) -> ProvidersFacts<'_> {
            ProvidersFacts {
                models: &self.models,
                lists: &self.lists,
                keys: &self.keys,
                own_list: CustomListState::Loaded,
                tests: &self.tests,
                platform_trouble: None,
                platform_at: None,
                now: UtcTimestamp::from_epoch_millis(NOW),
                offset: 480,
                new_chat: Some(""),
                refused: None,
            }
        }
    }

    #[test]
    fn a_failed_list_says_from_when_the_shown_one_is_on_the_clock_of_the_user() {
        let sample = Sample::new();
        let says = |at: Option<i64>| {
            let platform_at = at.map(UtcTimestamp::from_epoch_millis);
            let platform_trouble = Some((ListFailure::NeedsUpdate, false));
            let facts = ProvidersFacts { platform_trouble, platform_at, ..sample.facts() };
            platform(&facts, "", &catalog()).trouble.unwrap().says
        };
        let text = |words: &str| ChoiceLabel::Text(words.to_owned());
        assert_eq!(says(Some(NOW - 2 * HOUR)), text("当前使用 今天 10:00 同步的清单"));
        assert_eq!(says(Some(NOW - 13 * HOUR)), text("当前使用 12月21日 23:00 同步的清单"));
        assert_eq!(says(None), Message::ProvidersReasonUpdate.into());
    }

    #[test]
    fn a_price_is_a_multiple_of_the_basis_with_one_or_two_sides() {
        let price = |input_tenths, output_tenths| price(PricingMultiplier { input_tenths, output_tenths });
        assert_eq!(price(10, 10), PriceView { shown: String::from("×1.0"), tenths: 10 });
        assert_eq!(price(44, 125), PriceView { shown: String::from("×4.4 / ×12.5"), tenths: 44 });
        let sample = Sample::new();
        let shown = platform(&sample.facts(), "", &catalog());
        let models = shown.models.unwrap();
        let basis: Vec<&str> = models.iter().filter(|model| model.is_basis).map(|model| model.id.as_str()).collect();
        assert_eq!(basis, ["deepseek-v4-flash"]);
        assert_eq!(models[0].context, (1_048_576, String::from("104.9 万")));
    }

    #[test]
    fn a_key_is_told_by_where_it_is_from_and_a_provider_by_what_it_answered() {
        let id = |provider: &str| ProviderId::new(provider).unwrap();
        let mark = |source, end: &str| KeyMark { source, end: end.to_owned() };
        let marks =
            [(id("deepseek"), mark(KeySource::Environment, "0001")), (id("zhipuai"), mark(KeySource::Saved, "0002"))];
        let refused = |status: u16, said: &str| {
            Err(ServiceTrouble::Probe(ProbeFailure::Refused { status, said: said.to_owned() }))
        };
        let answer = |answer: ServiceAnswer| {
            let tests = [(id("zhipuai"), ServiceTest::Answered(answer))].into();
            let keys = ByokKeyStatus { marks: marks.clone().into(), ..ByokKeyStatus::default() };
            let sample = Sample { tests, keys, ..Sample::new() };
            sample.facts().rows(&catalog())
        };
        let rows = answer(Ok(Duration::from_millis(320)));
        let shown: Vec<_> = rows.iter().map(|row| (row.name.as_str(), &row.key)).collect();
        assert_eq!(
            shown,
            [("DeepSeek", &KeyView::Environment), ("智谱 GLM", &KeyView::Saved(String::from("0002")))],
            "in the order of the list, and nothing of a key of the environment"
        );
        assert_eq!(rows[1].test, Some(TestView::Passed(String::from("可用 · 320 毫秒"))));
        // What a refusal means is said first; what the service said itself stays behind it.
        for (trouble, says) in [
            (refused(401, ""), "密钥没有被接受 · HTTP 401"),
            (refused(403, "  no\n access "), "这个密钥没有权限 · HTTP 403 · no access"),
            (refused(404, "The model `m` does not exist"), "没有这个模型 · HTTP 404 · The model `m` does not exist"),
            (refused(400, "Model Not Exist"), "没有这个模型 · HTTP 400 · Model Not Exist"),
            (refused(404, "<h1>Not Found</h1>"), "地址不对 · HTTP 404 · <h1>Not Found</h1>"),
            (
                refused(200, r#"{"error":"model_not_found"}"#),
                "没有这个模型 · HTTP 200 · {\"error\":\"model_not_found\"}",
            ),
            (
                refused(200, r#"{"choices":null,"base_resp":{"status_msg":"login fail"}}"#),
                "没有收到模型的回答 · HTTP 200 · {\"choices\":null,\"base_resp\":{\"status_msg\":\"login fail\"}}",
            ),
            (refused(200, "{}"), "没有收到模型的回答 · HTTP 200 · {}"),
            (refused(200, ""), "没有收到模型的回答 · HTTP 200"),
            (refused(500, " "), "HTTP 500"),
        ] {
            assert_eq!(answer(trouble)[1].test, Some(TestView::Failed(ChoiceLabel::Text(says.to_owned()))));
        }
        let unfinished = answer(Err(ServiceTrouble::Unfinished))[1].test.clone();
        assert_eq!(unfinished, Some(TestView::Failed(Message::ProvidersTestUnfinished.into())));
    }

    #[test]
    fn only_a_chosen_model_without_credit_is_answered_with_the_account_page() {
        let needs_credit = |selected_invalid| {
            let models = ModelsSnapshot { selected_invalid, ..ModelsSnapshot::initial(AccountEpoch::new(1)) };
            props(&Sample { models, ..Sample::new() }.facts(), &catalog()).needs_credit
        };
        assert!(needs_credit(Some(SelectedInvalidReason::NeedsCredit)));
        for other in [None, Some(SelectedInvalidReason::NeedsLogin), Some(SelectedInvalidReason::ProviderGone)] {
            assert!(!needs_credit(other), "{other:?}");
        }
    }
}
