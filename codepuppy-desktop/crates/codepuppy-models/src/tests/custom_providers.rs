//! Custom endpoints: admission (`validateProviderInput`, `classifyBaseUrl`), the projection
//! digest, and how the models service treats their models across the three predicates.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, ModelSource, PreflightBlockReason,
    SelectedInvalidReason,
};

use super::{Chat, PLATFORM, catalog, mid, mref, pid};
use crate::catalog_wire::ProviderProtocol;
use crate::custom_providers::{
    BaseUrlRejection, CustomModelEntryV1, CustomProviderEdit, CustomProviderEntryV1, CustomProviderError,
    CustomProvidersV1, classify_base_url,
};
use crate::service::{AccountFacts, CatalogFacts};
use crate::{CatalogError, Command, DomainError, EngineModelsSnapshot, ImageRoute, RegistrationSource, Snapshot};

pub(super) fn entry(id: &str, models: &[&str]) -> CustomProviderEntryV1 {
    CustomProviderEntryV1 {
        provider_id: pid(id),
        display_name: format!("{id} endpoint"),
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: String::from("https://api.example.com/v1"),
        models: models.iter().map(|model| CustomModelEntryV1 { id: mid(model), image_input: false }).collect(),
        enabled: true,
        has_credential: true,
    }
}

#[test]
fn reserved_ids_cannot_be_shadowed() {
    for id in ["codepuppy", "deepseek", "deepseek-byok", "moonshot", "zhipuai-byok"] {
        assert_eq!(
            CustomProvidersV1::new(vec![entry(id, &["m"])]),
            Err(CustomProviderError::ReservedId(id.to_owned())),
            "{id}"
        );
    }
    // A `-byok` id with no built-in provider behind it is the user's own endpoint.
    assert!(CustomProvidersV1::new(vec![entry("lab-byok", &["m"])]).is_ok());
    assert_eq!(CustomProvidersV1::new(vec![entry("-lab", &["m"])]), Err(CustomProviderError::InvalidId));
    assert_eq!(CustomProvidersV1::new(vec![entry(&"a".repeat(65), &["m"])]), Err(CustomProviderError::InvalidId));
}

#[test]
fn entries_need_a_name_unique_models_and_unique_ids() {
    let unnamed = CustomProviderEntryV1 { display_name: String::new(), ..entry("lab", &["m"]) };
    assert_eq!(CustomProvidersV1::new(vec![unnamed]), Err(CustomProviderError::MissingName));
    assert_eq!(CustomProvidersV1::new(vec![entry("lab", &[])]), Err(CustomProviderError::NoModels));
    assert_eq!(
        CustomProvidersV1::new(vec![entry("lab", &["m", "m"])]),
        Err(CustomProviderError::DuplicateModel(String::from("m")))
    );
    assert_eq!(
        CustomProvidersV1::new(vec![entry("lab", &["m"]), entry("lab", &["n"])]),
        Err(CustomProviderError::DuplicateProvider(String::from("lab")))
    );
}

#[test]
fn base_urls_follow_the_egress_admission_and_carry_no_credentials() {
    use BaseUrlRejection::{EmbeddedCredentials, HostShape, InvalidUrl, Loopback, NotHttps, Port};
    for (url, verdict) in [
        ("https://api.openai.com/v1", Ok(())),
        ("HTTPS://Gateway.Example.COM:8443/v1/", Ok(())),
        ("https://203.0.113.9/v1", Ok(())),
        ("https://127.foo.example/v1", Ok(())),
        ("http://api.example.com/v1", Err(NotHttps)),
        ("ftp://api.example.com", Err(NotHttps)),
        ("http://localhost:11434/v1", Err(Loopback)),
        ("https://127.0.0.1/v1", Err(Loopback)),
        ("https://[::1]:8080", Err(Loopback)),
        ("https://api.localhost", Err(Loopback)),
        ("https://127.1/v1", Err(HostShape)),
        ("https://0x7f.0.0.1/v1", Err(HostShape)),
        ("https://2130706433/v1", Err(HostShape)),
        ("https://010.0.0.1/v1", Err(HostShape)),
        ("https://[2001:db8::1]/v1", Err(HostShape)),
        ("https://api_example.com", Err(HostShape)),
        ("https://user:pw@api.example.com/v1", Err(EmbeddedCredentials)),
        ("https://sk-not-real@api.example.com", Err(EmbeddedCredentials)),
        ("https://api.example.com:0", Err(Port)),
        ("https://api.example.com:70000", Err(Port)),
        ("api.example.com/v1", Err(InvalidUrl)),
        ("https://", Err(InvalidUrl)),
        ("https://api.example.com/v 1", Err(InvalidUrl)),
    ] {
        assert_eq!(classify_base_url(url), verdict, "{url}");
    }
    let leaked = CustomProviderEntryV1 {
        base_url: String::from("https://u:sk-not-real@api.example.com"),
        ..entry("lab", &["m"])
    };
    assert_eq!(
        CustomProvidersV1::new(vec![leaked]),
        Err(CustomProviderError::BaseUrl(BaseUrlRejection::EmbeddedCredentials))
    );
}

#[test]
fn every_projected_change_moves_the_digest_and_nothing_else_does() {
    let base = CustomProvidersV1::new(vec![entry("lab", &["qwen"]), entry("home", &["llama"])]).unwrap();
    let digest = base.projection_trigger();
    let reordered = CustomProvidersV1::new(vec![entry("home", &["llama"]), entry("lab", &["qwen"])]).unwrap();
    assert_eq!(reordered.projection_trigger(), digest, "the user's order is not projected");
    let renamed = CustomProviderEntryV1 { display_name: String::from("Lab"), ..entry("lab", &["qwen"]) };
    let imaging = CustomProviderEntryV1 {
        models: vec![CustomModelEntryV1 { id: mid("qwen"), image_input: true }],
        ..entry("lab", &["qwen"])
    };
    let edits = [
        CustomProviderEdit::Add(entry("cloud", &["m"])),
        CustomProviderEdit::Replace(renamed),
        CustomProviderEdit::Replace(imaging),
        CustomProviderEdit::Replace(entry("lab", &["qwen", "qwen-coder"])),
        CustomProviderEdit::Remove(pid("home")),
        CustomProviderEdit::SetEnabled { provider_id: pid("lab"), enabled: false },
        CustomProviderEdit::SetCredential { provider_id: pid("lab"), has_credential: false },
    ];
    for edit in edits {
        let after = base.apply(edit.clone()).unwrap();
        assert_ne!(after.projection_trigger(), digest, "{edit:?}");
    }
    let same = base.apply(CustomProviderEdit::Replace(entry("lab", &["qwen"]))).unwrap();
    assert_eq!(same.projection_trigger(), digest);
    assert_eq!(
        base.apply(CustomProviderEdit::Remove(pid("gone"))),
        Err(CustomProviderError::UnknownProvider(String::from("gone")))
    );
    assert_eq!(
        base.apply(CustomProviderEdit::Add(entry("lab", &["x"]))),
        Err(CustomProviderError::DuplicateProvider(String::from("lab")))
    );
}

struct Registered(Vec<EngineModelRef>);

impl RegistrationSource for Registered {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        Ok(EngineModelsSnapshot {
            generation: EngineGeneration::new(1),
            facts: EngineModelFacts::Ready(self.0.clone()),
        })
    }
}

fn signed_out() -> AccountFacts {
    AccountFacts { epoch: AccountEpoch::new(1), account: None, logged_in: false, account_usable: false, verified: true }
}

fn service(registered: Vec<EngineModelRef>, local_keyed: &[&str]) -> Chat {
    let mut models = Chat::new(Box::new(Registered(registered)), AccountEpoch::new(1));
    models.refresh().unwrap();
    models
        .apply(Command::CatalogChanged(CatalogFacts {
            platform_provider_id: Some(pid(PLATFORM)),
            catalog: Some(catalog()),
            configured_providers: Vec::new(),
            local_keyed_byok_providers: local_keyed.iter().map(|p| pid(p)).collect(),
            ..CatalogFacts::default()
        }))
        .unwrap();
    models.apply(Command::AccountFactsArrived(signed_out())).unwrap();
    models
}

fn custom(provider: &str, model: &str) -> ModelKey {
    ModelKey { source: ModelSource::Custom, provider_id: pid(provider), model_id: mid(model) }
}

fn choice<'a>(snapshot: &'a Snapshot, key: &ModelKey) -> Option<&'a crate::ModelChoice> {
    snapshot.choices.iter().find(|choice| &choice.key == key)
}

#[test]
fn signing_out_never_blocks_an_enabled_custom_or_byok_model() {
    let mut models = service(vec![mref("lab", "qwen"), mref(PLATFORM, "claude-sonnet-5")], &["zhipuai-byok"]);
    models
        .apply(Command::CustomProvidersChanged(CustomProvidersV1::new(vec![entry("lab", &["qwen"])]).unwrap()))
        .unwrap();
    let snapshot = models.pick(custom("lab", "qwen")).clone();
    assert_eq!(snapshot.selected_invalid, None);
    assert_eq!(snapshot.preflight, None);
    assert_eq!(snapshot.send_block, None);
    assert_eq!(snapshot.executable_target, Some(custom("lab", "qwen")));
    let byok = ModelKey { source: ModelSource::Byok, provider_id: pid("zhipuai-byok"), model_id: mid("glm-4.5-air") };
    assert!(choice(&snapshot, &byok).is_some_and(|choice| choice.selectable && choice.unavailable.is_none()));
    let platform =
        ModelKey { source: ModelSource::Platform, provider_id: pid(PLATFORM), model_id: mid("claude-sonnet-5") };
    assert_eq!(
        choice(&snapshot, &platform).and_then(|choice| choice.unavailable),
        Some(SelectedInvalidReason::NeedsLogin)
    );
}

#[test]
fn a_usable_endpoint_is_offered_before_registration_and_held_until_it_registers() {
    let mut models = service(Vec::new(), &[]);
    let list = CustomProvidersV1::new(vec![CustomProviderEntryV1 {
        models: vec![CustomModelEntryV1 { id: mid("qwen-vl"), image_input: true }],
        ..entry("lab", &[])
    }])
    .unwrap();
    let snapshot = models.apply(Command::CustomProvidersChanged(list)).unwrap().clone();
    let offered = choice(&snapshot, &custom("lab", "qwen-vl")).unwrap();
    assert!(offered.selectable);
    assert!(offered.traits.as_ref().is_some_and(|traits| traits.image_input));
    assert_eq!(snapshot.default, DefaultResolution::Wait, "an empty engine list is not ready for defaults yet");
    let snapshot = models.pick(custom("lab", "qwen-vl"));
    assert_eq!(snapshot.selected_invalid, None);
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::ByokNotRegistered));
    assert!(snapshot.executable_target.is_none());
}

#[test]
fn a_picture_goes_to_a_model_that_sees_else_to_the_cloud_and_nothing_is_claimed_of_a_model_nobody_describes() {
    let mut models = service(vec![mref("lab", "blind"), mref("lab", "seeing"), mref("deepseek", "deepseek-chat")], &[]);
    let route = |snapshot: &Snapshot| [true, false].map(|cloud| snapshot.image_route(|| cloud));
    // No chat is on any model yet.
    assert_eq!(route(models.snapshot()), [ImageRoute::Unknown; 2]);
    let models_of = |id: &str, image_input| CustomModelEntryV1 { id: mid(id), image_input };
    let list = CustomProvidersV1::new(vec![CustomProviderEntryV1 {
        models: vec![models_of("blind", false), models_of("seeing", true)],
        ..entry("lab", &[])
    }])
    .unwrap();
    models.apply(Command::CustomProvidersChanged(list)).unwrap();
    for (model, expected) in [
        (custom("lab", "seeing"), [ImageRoute::Native; 2]),
        (custom("lab", "blind"), [ImageRoute::Cloud, ImageRoute::None]),
        // Neither the list of the platform nor one of the direct providers was read: nobody says what it can do.
        (ModelKey { source: ModelSource::Byok, ..custom("deepseek", "deepseek-chat") }, [ImageRoute::Unknown; 2]),
    ] {
        assert_eq!(route(models.pick(model.clone())), expected, "{model:?}");
    }
    // The cloud is asked only where that decides.
    models.pick(custom("lab", "seeing")).image_route(|| unreachable!("the model sees for itself"));
}

#[test]
fn disabling_or_removing_an_endpoint_is_a_definite_fact_and_re_projects() {
    let mut models = service(vec![mref("lab", "qwen"), mref("home", "llama")], &[]);
    let list = CustomProvidersV1::new(vec![entry("lab", &["qwen"]), entry("home", &["llama"])]).unwrap();
    let first = models.apply(Command::CustomProvidersChanged(list)).unwrap().custom_projection;
    models.pick(custom("lab", "qwen"));
    let disabled = models
        .apply(Command::EditCustomProviders(CustomProviderEdit::SetEnabled { provider_id: pid("lab"), enabled: false }))
        .unwrap()
        .clone();
    assert_eq!(disabled.selected, Some(custom("lab", "qwen")), "the selection is kept and explained");
    assert_eq!(disabled.selected_invalid, Some(SelectedInvalidReason::ProviderGone));
    assert!(choice(&disabled, &custom("lab", "qwen")).is_none(), "a stale engine registration is not offered");
    assert_ne!(disabled.custom_projection, first);
    let removed = models.apply(Command::EditCustomProviders(CustomProviderEdit::Remove(pid("home")))).unwrap().clone();
    assert!(choice(&removed, &custom("home", "llama")).is_none());
    assert_ne!(removed.custom_projection, disabled.custom_projection);
    let snapshot = models
        .apply(Command::EditCustomProviders(CustomProviderEdit::SetEnabled { provider_id: pid("lab"), enabled: true }))
        .unwrap();
    assert_eq!(snapshot.selected_invalid, None);
    assert_eq!(snapshot.custom_providers.as_ref().map(|list| list.entries().len()), Some(1));
}

#[test]
fn edits_wait_for_the_stored_list_and_invalid_edits_change_nothing() {
    let mut models = service(Vec::new(), &[]);
    assert_eq!(
        models.apply(Command::EditCustomProviders(CustomProviderEdit::Add(entry("lab", &["m"])))),
        Err(DomainError::CustomProvider(CustomProviderError::NotLoaded))
    );
    models.apply(Command::CustomProvidersChanged(CustomProvidersV1::default())).unwrap();
    let before = models.snapshot().clone();
    assert_eq!(
        models.apply(Command::EditCustomProviders(CustomProviderEdit::Add(entry("codepuppy", &["m"])))),
        Err(DomainError::CustomProvider(CustomProviderError::ReservedId(String::from("codepuppy"))))
    );
    assert_eq!(models.snapshot(), &before);
}

#[test]
fn a_registered_usable_endpoint_is_an_automatic_default_and_keeps_the_custom_source() {
    let mut models = service(vec![mref("lab-byok", "qwen")], &[]);
    let snapshot = models
        .apply(Command::CustomProvidersChanged(CustomProvidersV1::new(vec![entry("lab-byok", &["qwen"])]).unwrap()))
        .unwrap();
    assert!(matches!(&snapshot.default, DefaultResolution::Model(model) if model.provider_id == pid("lab-byok")));
    assert_eq!(snapshot.preflight, None);
    assert_eq!(
        snapshot.executable_target,
        Some(custom("lab-byok", "qwen")),
        "a known endpoint wins over the suffix rule"
    );
    let keyless = models
        .apply(Command::EditCustomProviders(CustomProviderEdit::SetCredential {
            provider_id: pid("lab-byok"),
            has_credential: false,
        }))
        .unwrap();
    assert_eq!(keyless.default, DefaultResolution::None);
    assert_eq!(keyless.preflight, Some(PreflightBlockReason::NothingUsable));
}

/// The rule of `newProviderId` in `ModelsProvidersPage.tsx`.
#[test]
fn a_new_endpoint_is_called_by_its_name_and_never_like_something_that_is_there() {
    let list = CustomProvidersV1::new(vec![entry("gateway", &["a"]), entry("gateway-2", &["a"])]).unwrap();
    for (name, id) in [
        ("Company LLM", "company-llm"),
        ("  Lab / GPU #3  ", "lab-gpu-3"),
        ("公司内网网关", "custom"),
        ("gateway", "gateway-3"),
        ("DeepSeek", "deepseek-2"),
        ("deepseek byok", "deepseek-byok-2"),
        ("codepuppy", "codepuppy-2"),
        (".hidden", "hidden"),
    ] {
        assert_eq!(list.new_id(name, &BTreeSet::new()), id, "{name}");
    }
    assert_eq!(list.new_id(&"x".repeat(200), &BTreeSet::new()).len(), 60);
    let mut added = entry(&list.new_id("公司内网网关", &BTreeSet::new()), &["a"]);
    added.display_name = String::from("公司内网网关");
    let list = list.apply(CustomProviderEdit::Add(added)).unwrap();
    assert_eq!(list.new_id("测试环境", &BTreeSet::new()), "custom-2");
    assert_eq!(list.new_id("测试环境", &[pid("custom-2")].into()), "custom-3", "another one is being added");
}

#[test]
fn the_switches_that_were_kept_come_back_and_an_endpoint_is_told_by_its_host() {
    let list = CustomProvidersV1::new(vec![entry("lab", &["a"]), entry("gateway", &["a"])]).unwrap();
    let list = list.switched(&[pid("lab"), pid("gone")].into());
    assert_eq!(list.entries().iter().map(|entry| entry.enabled).collect::<Vec<_>>(), [false, true]);
    assert!(list.switched(&[].into()).entries().iter().all(|entry| entry.enabled));

    let mut endpoint = entry("lab", &["a"]);
    for (base, host) in [
        ("https://llm.example.com/v1", "llm.example.com"),
        ("https://llm.example.com:8443", "llm.example.com:8443"),
        ("https://llm.example.com?key=1", "llm.example.com"),
    ] {
        endpoint.base_url = base.to_owned();
        assert_eq!(endpoint.host(), host);
    }
}
