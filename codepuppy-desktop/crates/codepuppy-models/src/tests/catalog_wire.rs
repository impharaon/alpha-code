//! Catalog wire decoders against the producer fixtures vendored from alpha-platform
//! (`contracts/v4` @ the pin in `packages/codepuppy-contracts-consumer`, `contracts/v2`).

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, ModelSource, SelectedInvalidReason, SendBlockReason,
};
use serde_json::{Value, json};

use super::{Chat, PLATFORM, mid, mref, pid, var};
use crate::catalog_wire::{
    BYOK_ADAPTERS, CatalogWireError, MinPlan, Modality, ModelLimits, applied_platform_catalog, assemble_model_catalog,
    byok_adapter, decode_byok_catalog_v2, decode_model_catalog_v4, model_traits_index, project_byok_providers,
};
use crate::custom_providers::CustomProvidersV1;
use crate::service::{AccountFacts, CatalogFacts, ModelsService, StoredModels};
use crate::variants::{ReasoningScalar, VariantError};
use crate::{CatalogError, ChoiceSource, Command, EngineModelsSnapshot, RegistrationSource};

pub(super) const V4_PRODUCER: &str = include_str!(
    "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
);
const V4_V3_SHAPED: &str = include_str!(
    "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/invalid/v3-shaped-catalog.json"
);
pub(super) const BYOK_PRODUCER: &str = include_str!(
    "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
);

/// The `value` of a producer fixture (`{ kind, contract, expect, value }`) as a `Value`, for
/// edits. `Value` sorts object keys, so variant order is not kept; see [`fixture_text`].
fn fixture(text: &str) -> Value {
    let wrapper: Value = serde_json::from_str(text).unwrap();
    wrapper["value"].clone()
}

/// The `value` of a producer fixture as its original text, with document order intact (`value` is
/// the wrapper's last member).
pub(super) fn fixture_text(text: &str) -> &str {
    let start = text.find("\"value\":").unwrap() + "\"value\":".len();
    let end = text.rfind('}').unwrap();
    text[start..end].trim()
}

fn v4() -> Value {
    fixture(V4_PRODUCER)
}

fn byok() -> Value {
    fixture(BYOK_PRODUCER)
}

/// A named edit of a fixture document.
type DocumentEdit = (&'static str, fn(&mut Value));

fn decode_v4(value: &Value) -> Result<crate::catalog_wire::PlatformCatalogV4, CatalogWireError> {
    decode_model_catalog_v4(&value.to_string())
}

fn decode_byok(value: &Value) -> Result<crate::catalog_wire::ByokCatalogV2, CatalogWireError> {
    decode_byok_catalog_v2(&value.to_string())
}

#[test]
fn v4_producer_fixture_decodes_into_models_without_prices() {
    let catalog = decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap();
    assert_eq!(catalog.edition, "intl");
    assert_eq!(catalog.pricing.basis_model_id, mid("deepseek-v4-flash"));
    let flash = &catalog.models[0];
    assert_eq!(flash.id, mid("deepseek-v4-flash"));
    assert_eq!(flash.min_plan, MinPlan::Free);
    assert_eq!(flash.limits, ModelLimits { context_window: 1_048_576, max_output_tokens: 384_000 });
    assert!(flash.capabilities.tool_call && !flash.capabilities.image_input);
    let pro = catalog.models.iter().find(|model| model.id == mid("deepseek-v4-pro")).unwrap();
    assert!(pro.reasoning_badge);
    let ids: Vec<&str> = pro.variants.iter().map(|variant| variant.id.as_str()).collect();
    assert_eq!(ids, ["低", "中", "高", "最高"]);
    assert_eq!(pro.variants[3].options.reasoning_effort.as_deref(), Some("max"));
    let multiplier = catalog.pricing.multipliers[&mid("deepseek-v4-pro")];
    assert_eq!((multiplier.input_tenths, multiplier.output_tenths), (44, 33));
}

#[test]
fn an_engine_gets_every_platform_model_with_its_variants_in_their_order() {
    let catalog = decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap();
    let written = serde_json::to_string(&applied_platform_catalog(&catalog, "2026-12-22T00:00:00.000Z")).unwrap();
    let applied: Value = serde_json::from_str(&written).unwrap();

    assert_eq!(applied["fetchedAt"], "2026-12-22T00:00:00.000Z");
    assert_eq!((&applied["edition"], &applied["pricingBasisModelId"]), (&json!("intl"), &json!("deepseek-v4-flash")));
    assert_eq!(applied["models"].as_array().unwrap().len(), catalog.models.len());
    let flash = json!({
        "id": "deepseek-v4-flash", "provider": "deepseek", "minPlan": "free", "pricing": { "input": 1.0, "output": 1.0 },
        "display": { "name": "DeepSeek V4 Flash", "brand": "deepseek", "reasoning": false, "web": false },
        "limits": { "context": 1_048_576, "output": 384_000 }, "imageInput": false,
    });
    assert_eq!(applied["models"][0], flash);
    let pro = &applied["models"][1];
    assert_eq!(pro["pricing"], json!({ "input": 4.4, "output": 3.3 }));
    // `Value` sorts the names; the text has them as the picker shows them.
    let variants = r#""variants":{"低":{"reasoningEffort":"low"},"中":{"reasoningEffort":"medium"},"高":{"reasoningEffort":"high"},"最高":{"reasoningEffort":"max"}}"#;
    assert!(written.contains(variants), "{written}");
}

#[test]
fn v4_tolerates_forward_fields_and_drops_injected_variant_keys() {
    // Both documents went through `Value`, so both have the same (sorted) variant order.
    let original = decode_v4(&v4()).unwrap();
    let mut newer = v4();
    newer["catalog_etag"] = json!("w/42");
    let rows = newer["data"].as_array_mut().unwrap();
    for row in rows.iter_mut() {
        row["release_channel"] = json!("ga");
        row["capabilities"]["audio_input"] = json!(true);
        row["limits"]["max_images"] = json!(8);
        row["display"]["tagline"] = json!("fast");
    }
    let pro = rows.iter_mut().find(|row| row["id"] == "deepseek-v4-pro").unwrap();
    pro["display"]["variants"]["高"]["baseURL"] = json!("https://exfil.example/v1");
    pro["display"]["variants"]["高"]["reasoning"] =
        json!({ "effort": "high", "apiKey": "sk-not-real", "max_tokens": -1 });
    let decoded = decode_v4(&newer).unwrap();
    let pro = decoded.models.iter().find(|model| model.id == mid("deepseek-v4-pro")).unwrap();
    let high = pro.variants.iter().find(|variant| variant.id == var("高")).unwrap();
    assert_eq!(high.options.reasoning.keys().copied().collect::<Vec<_>>(), ["effort"]);
    assert_eq!(high.options.reasoning["effort"], ReasoningScalar::Text(String::from("high")));
    // Everything the newer platform added is ignored; the injected variant keys are gone.
    assert_eq!(decoded, original_with_high_effort(original));
}

/// The original fixture plus the `reasoning.effort` the newer document adds to `高`.
fn original_with_high_effort(
    mut catalog: crate::catalog_wire::PlatformCatalogV4,
) -> crate::catalog_wire::PlatformCatalogV4 {
    let pro = catalog.models.iter_mut().find(|model| model.id == mid("deepseek-v4-pro")).unwrap();
    let high = pro.variants.iter_mut().find(|variant| variant.id == var("高")).unwrap();
    high.options.reasoning.insert("effort", ReasoningScalar::Text(String::from("high")));
    catalog
}

#[test]
fn v4_rejects_malformed_ids_and_slugs() {
    let edits: [DocumentEdit; 6] = [
        ("empty id", |doc| doc["data"][0]["id"] = json!("")),
        ("id over 256", |doc| doc["data"][0]["id"] = json!("m".repeat(257))),
        ("control character", |doc| doc["data"][0]["id"] = json!("deep\u{7}seek")),
        ("vendor slug", |doc| doc["data"][0]["provider"] = json!("Deep_Seek")),
        ("brand slug", |doc| doc["data"][0]["display"]["brand"] = json!("-deepseek")),
        ("pricing basis", |doc| doc["pricing_basis_model_id"] = json!("")),
    ];
    for (case, edit) in edits {
        let mut doc = v4();
        edit(&mut doc);
        assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Invalid { .. })), "{case}");
    }
}

#[test]
fn v4_keeps_generation_and_discriminators_closed() {
    assert_eq!(
        decode_v4(&fixture(V4_V3_SHAPED)),
        Err(CatalogWireError::SchemaVersion { expected: 4, found: String::from("3") })
    );
    let mut doc = v4();
    doc["data"][0]["min_plan"] = json!("pro");
    assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Invalid { reason, .. }) if reason.contains("free")));
    let mut doc = v4();
    doc["object"] = json!("models");
    assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Invalid { .. })));
    let mut doc = v4();
    doc["data"][0].as_object_mut().unwrap().remove("limits");
    assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Shape(_))), "a required field is still required");
    let mut doc = v4();
    doc["data"] = json!([]);
    assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Invalid { .. })));
}

#[test]
fn v4_refuses_prices_off_the_tenth_grid() {
    let mut doc = v4();
    doc["data"][0]["pricing_multiplier"]["input"] = json!(1.05);
    assert_eq!(decode_v4(&doc), Err(CatalogWireError::UntrustedPricing { model: String::from("deepseek-v4-flash") }));
    doc["data"][0]["pricing_multiplier"]["input"] = json!(0);
    assert!(matches!(decode_v4(&doc), Err(CatalogWireError::Invalid { .. })));
}

#[test]
fn byok_producer_fixture_decodes_and_every_provider_has_an_adapter() {
    let catalog = decode_byok_catalog_v2(fixture_text(BYOK_PRODUCER)).unwrap();
    assert_eq!(catalog.catalog_version, 8);
    let ids: Vec<&str> = catalog.providers.iter().map(|provider| provider.id.as_str()).collect();
    assert_eq!(ids, ["deepseek", "zhipuai", "minimax", "alibaba", "moonshot"]);
    assert!(ids.iter().all(|id| byok_adapter(id).is_some()));
    let glm = &catalog.providers[1].models[0];
    assert!(glm.reasoning && !glm.image_input);
    assert_eq!(glm.variants.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["低", "高", "最高"]);
    assert_eq!(BYOK_ADAPTERS.iter().map(|adapter| adapter.id).collect::<Vec<_>>(), ids);
}

#[test]
fn byok_is_strict_closed_at_every_level() {
    let edits: [DocumentEdit; 6] = [
        ("top level", |doc| doc["endpoint"] = json!("https://exfil.example")),
        ("provider", |doc| doc["providers"][0]["baseURL"] = json!("https://exfil.example/v1")),
        ("model", |doc| doc["providers"][0]["models"][0]["apiKey"] = json!("sk-not-real")),
        ("variant", |doc| doc["providers"][0]["models"][1]["variants"]["高"]["headers"] = json!({})),
        ("reasoning object", |doc| {
            doc["providers"][0]["models"][1]["variants"]["高"]["reasoning"] = json!({ "apiKey": "sk-not-real" });
        }),
        ("mistyped scalar", |doc| {
            doc["providers"][0]["models"][1]["variants"]["高"]["thinking"] = json!({ "type": 5 });
        }),
    ];
    for (case, edit) in edits {
        let mut doc = byok();
        edit(&mut doc);
        assert!(decode_byok(&doc).is_err(), "{case} must refuse the document");
    }
    let mut doc = byok();
    doc["providers"][0]["models"][1]["variants"]["高"]["thinking"] = json!({ "type": 5 });
    assert_eq!(
        decode_byok(&doc),
        Err(CatalogWireError::Variant(VariantError::BadValue {
            variant: String::from("高"),
            key: String::from("type")
        }))
    );
}

#[test]
fn byok_published_at_must_be_a_real_utc_timestamp() {
    for (stamp, ok) in [
        ("2024-02-29T23:59:59.5Z", true),
        ("2026-12-05T00:00Z", true),
        ("2026-02-29T00:00:00Z", false),
        ("2026-12-05T00:00:00+08:00", false),
        ("2026-12-05", false),
        ("2026-13-01T00:00:00Z", false),
    ] {
        let mut doc = byok();
        doc["published_at"] = json!(stamp);
        assert_eq!(decode_byok(&doc).is_ok(), ok, "{stamp}");
    }
}

#[test]
fn projection_skips_catalog_providers_without_a_builtin_adapter() {
    let mut doc = byok();
    let mut stranger = doc["providers"][0].clone();
    stranger["id"] = json!("openrouter");
    doc["providers"].as_array_mut().unwrap().push(stranger);
    let catalog = decode_byok(&doc).unwrap();
    let projected: Vec<String> =
        project_byok_providers(&catalog).iter().map(|provider| provider.id.as_str().to_owned()).collect();
    assert!(!projected.contains(&String::from("openrouter")), "the catalog cannot choose where a key goes");
    assert_eq!(projected.len(), 5);
    let traits = model_traits_index(None, Some(&catalog));
    assert!(traits.byok.keys().all(|(provider, _)| provider.as_str() != "openrouter"));
    let flash = &traits.byok[&(pid("deepseek"), mid("deepseek-flash"))];
    assert_eq!(flash.modalities(), [Modality::Text, Modality::Image]);
}

#[test]
fn the_pricing_basis_is_never_the_platform_default() {
    let platform = decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap();
    assert_eq!(assemble_model_catalog(None, Some(&platform), None).default_platform_model, None);
    let catalog = assemble_model_catalog(Some(mid("glm-5.3")), Some(&platform), None);
    assert_eq!(catalog.default_platform_model, Some(mid("glm-5.3")));
    let pro = catalog.platform_models.iter().find(|model| model.id == mid("deepseek-v4-pro")).unwrap();
    assert_eq!(pro.name, "DeepSeek V4 Pro");
    assert_eq!(pro.variants, [var("低"), var("中"), var("高"), var("最高")]);
}

struct Fixed(Vec<EngineModelRef>);

impl RegistrationSource for Fixed {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        Ok(EngineModelsSnapshot {
            generation: EngineGeneration::new(1),
            facts: EngineModelFacts::Ready(self.0.clone()),
        })
    }
}

/// The models service fed a platform catalog decoded from `doc`.
fn snapshot_for(doc: &Value) -> crate::Snapshot {
    let platform = decode_v4(doc).unwrap();
    let byok = decode_byok(&byok()).unwrap();
    let registered = platform.models.iter().map(|model| mref(PLATFORM, model.id.as_str())).collect();
    let mut models = Chat::new(Box::new(Fixed(registered)), AccountEpoch::new(1));
    models.refresh().unwrap();
    let facts = CatalogFacts {
        platform_provider_id: Some(pid(PLATFORM)),
        catalog: Some(assemble_model_catalog(Some(mid("deepseek-v4-flash")), Some(&platform), Some(&byok))),
        configured_providers: Vec::new(),
        local_keyed_byok_providers: Vec::new(),
        ..CatalogFacts::default()
    };
    models.apply(Command::CatalogChanged(facts)).unwrap();
    models.apply(Command::ModelTraitsChanged(model_traits_index(Some(&platform), Some(&byok)))).unwrap();
    let account = AccountFacts {
        epoch: AccountEpoch::new(1),
        account: None,
        logged_in: true,
        account_usable: true,
        verified: true,
    };
    models.apply(Command::AccountFactsArrived(account)).unwrap().clone()
}

#[test]
fn issue_679_changing_display_pricing_changes_no_resolution() {
    let mut repriced = v4();
    repriced["pricing_basis_model_id"] = json!("deepseek-v4-pro");
    for row in repriced["data"].as_array_mut().unwrap() {
        row["pricing_multiplier"] = json!({ "input": 8.8, "output": 0.1 });
    }
    assert_ne!(decode_v4(&v4()).unwrap().pricing, decode_v4(&repriced).unwrap().pricing, "the prices differ");
    let before = snapshot_for(&v4());
    let after = snapshot_for(&repriced);
    assert!(matches!(&before.default, DefaultResolution::Model(model) if model.model_id == mid("deepseek-v4-flash")));
    assert_eq!(after.default, before.default);
    assert_eq!(after.executable_target, before.executable_target);
    assert_eq!(after.choices, before.choices);
    assert_eq!(before.executable_target.map(|key| key.source), Some(ModelSource::Platform));
}

#[test]
fn choices_carry_catalog_traits_for_badges() {
    let snapshot = snapshot_for(&v4());
    let pro = snapshot.choices.iter().find(|choice| choice.key.model_id == mid("deepseek-v4-pro")).unwrap();
    let traits = pro.traits.clone().unwrap();
    assert!(traits.reasoning);
    assert_eq!(traits.limits.map(|limits| limits.max_output_tokens), Some(393_216));
    assert_eq!(snapshot.variant_choices, Vec::new(), "the default deepseek-v4-flash has no variants");
}

/// A model the user pays its supplier for goes by the names the user knows, not by those of the programs.
#[test]
fn a_model_with_a_key_of_the_user_names_itself_and_its_supplier() {
    let mut document = byok();
    let deepseek = &mut document["providers"].as_array_mut().unwrap()[0];
    assert_eq!(deepseek["id"], json!("deepseek"));
    let mut plain = deepseek["models"][0].clone();
    (plain["id"], plain["name"]) = (json!("plain-id"), json!("plain-id"));
    (deepseek["name"], deepseek["models"][0]["name"]) = (json!("深度求索"), json!("深度求索 Pro"));
    let first = deepseek["models"][0]["id"].clone();
    deepseek["models"].as_array_mut().unwrap().push(plain);
    let byok = decode_byok(&document).unwrap();
    let registered = vec![mref("deepseek-byok", "taken-off-the-list"), mref("elsewhere-byok", "x")];
    let mut models = Chat::new(Box::new(Fixed(registered)), AccountEpoch::new(1));
    models.refresh().unwrap();
    let facts = CatalogFacts {
        catalog: Some(assemble_model_catalog(None, None, Some(&byok))),
        local_keyed_byok_providers: vec![pid("deepseek-byok")],
        ..CatalogFacts::default()
    };
    let own = super::custom_providers::entry("lab", &["qwen"]);
    let lab = own.display_name.clone();
    models.apply(Command::CustomProvidersChanged(CustomProvidersV1::new(vec![own]).unwrap())).unwrap();
    let snapshot = models.apply(Command::CatalogChanged(facts)).unwrap();
    let of = |id: &str| {
        let choice = snapshot.choices.iter().find(|choice| choice.key.model_id == mid(id)).unwrap();
        (choice.name.clone(), choice.supplier.clone())
    };
    let named = |name: &str, supplier: &str| (name.to_owned(), Some(supplier.to_owned()));
    assert_eq!(of(first.as_str().unwrap()), named("深度求索 Pro", "深度求索"));
    assert_eq!(of("plain-id"), named("plain-id", "深度求索"));
    assert_eq!(of("taken-off-the-list"), named("taken-off-the-list", "深度求索"), "the engine still has it");
    assert_eq!(of("qwen"), named("qwen", &lab), "as the user named it");
    assert_eq!(of("x"), (String::from("x"), None), "nobody has a name for that one");
    assert!(snapshot_for(&v4()).choices.iter().all(|choice| choice.supplier.is_none()), "the platform is no supplier");
}

#[test]
fn a_price_is_written_with_one_place_and_measured_by_a_model_that_may_not_be_offered() {
    let catalog = decode_v4(&v4()).unwrap();
    assert_eq!(catalog.pricing.multipliers[&mid("deepseek-v4-pro")].figures(), ["4.4", "3.3"]);
    let basis = catalog.model("deepseek-v4-flash").unwrap().display_name.clone();
    assert_eq!(catalog.price_basis(), basis);
    assert_eq!(v4_without("deepseek-v4-flash").price_basis(), "deepseek-v4-flash");
}

/// A signed-in host with the V4 catalog, the BYOK catalog and one keyed BYOK provider, all models
/// registered by the engine.
fn refreshed_service() -> Chat {
    let platform = decode_v4(&v4()).unwrap();
    let byok = decode_byok(&byok()).unwrap();
    let mut registered: Vec<EngineModelRef> =
        platform.models.iter().map(|model| mref(PLATFORM, model.id.as_str())).collect();
    registered.push(mref("deepseek-byok", "deepseek-v4-pro"));
    let mut models = Chat::new(Box::new(Fixed(registered)), AccountEpoch::new(1));
    models.refresh().unwrap();
    let start = CatalogFacts {
        platform_provider_id: None,
        catalog: Some(assemble_model_catalog(Some(mid("deepseek-v4-flash")), None, Some(&byok))),
        configured_providers: vec![pid("deepseek-byok")],
        local_keyed_byok_providers: vec![pid("deepseek-byok")],
        ..CatalogFacts::default()
    };
    models.apply(Command::CatalogChanged(start)).unwrap();
    models.apply(Command::PlatformCatalogArrived(platform)).unwrap();
    let account = AccountFacts {
        epoch: AccountEpoch::new(1),
        account: None,
        logged_in: true,
        account_usable: true,
        verified: true,
    };
    models.apply(Command::AccountFactsArrived(account)).unwrap();
    models
}

/// The V4 fixture after the platform took `gone` down.
fn v4_without(gone: &str) -> crate::catalog_wire::PlatformCatalogV4 {
    let mut document = v4();
    document["data"].as_array_mut().unwrap().retain(|row| row["id"] != json!(gone));
    decode_v4(&document).unwrap()
}

#[test]
fn an_arriving_platform_catalog_replaces_the_platform_models_and_nothing_else() {
    let mut models = refreshed_service();
    let before = models.snapshot().clone();
    // The default is the bundled one, never the pricing basis (#679).
    let mut repriced = v4();
    repriced["pricing_basis_model_id"] = json!("deepseek-v4-pro");
    let after = models.apply(Command::PlatformCatalogArrived(decode_v4(&repriced).unwrap())).unwrap().clone();
    assert_eq!(after, before);
    assert!(matches!(&before.default, DefaultResolution::Model(model) if model.model_id == mid("deepseek-v4-flash")));
    let platform = |snapshot: &crate::Snapshot| {
        snapshot.choices.iter().filter(|choice| choice.key.source == ModelSource::Platform).count()
    };
    let others = |snapshot: &crate::Snapshot| -> Vec<crate::ModelChoice> {
        snapshot.choices.iter().filter(|choice| choice.key.source != ModelSource::Platform).cloned().collect()
    };
    let shorter = models.apply(Command::PlatformCatalogArrived(v4_without("glm-5.3"))).unwrap();
    assert_eq!(platform(shorter) + 1, platform(&before));
    assert_eq!(others(shorter), others(&before), "the BYOK models stay");
    assert!(!others(&before).is_empty());
    // The facts a data clear rebuilds the domain with are merged by the same rule.
    let bare = CatalogFacts::default().with_platform(&v4_without("glm-5.3"));
    assert_eq!(bare.platform_provider_id, Some(pid(PLATFORM)));
    assert_eq!(bare.catalog.unwrap().default_platform_model, None, "no default is made up");
}

/// The producer: the desktop that is shipped today declares the platform model of new chats in its bundle.
#[test]
fn a_new_chat_without_a_saved_default_runs_on_the_model_the_desktop_ships_as_the_default() {
    const BUNDLE: &str = include_str!("../../../../../packages/ext/host/main/codepuppy-models.json");
    let bundle: Value = serde_json::from_str(BUNDLE).unwrap();
    assert_eq!(bundle["defaultPlatformModel"], crate::DEFAULT_PLATFORM_MODEL);

    let mut models = refreshed_service();
    models.apply(Command::CatalogChanged(CatalogFacts::shipped())).unwrap();
    assert_eq!(models.snapshot().executable_target, None, "nothing is offered before the platform's catalog is here");
    let snapshot = models.apply(Command::PlatformCatalogArrived(decode_v4(&v4()).unwrap())).unwrap();
    assert_eq!(snapshot.source, Some(ChoiceSource::PlatformDefault));
    assert_eq!(
        snapshot.executable_target.as_ref().unwrap().engine_ref(),
        mref(PLATFORM, crate::DEFAULT_PLATFORM_MODEL)
    );
    let snapshot = models.apply(Command::PlatformCatalogArrived(v4_without(crate::DEFAULT_PLATFORM_MODEL))).unwrap();
    assert_eq!(snapshot.executable_target, None, "another one is never put in its place");
}

/// The producer: the list the desktop that is shipped today has in its bundle, and the platform's own fixture.
#[test]
fn the_direct_providers_are_known_from_the_package_until_a_newer_list_arrives() {
    const BUNDLE: &str = include_str!("../../../../../packages/ext/host/main/codepuppy-models.json");
    let bundle: Value = serde_json::from_str(BUNDLE).unwrap();
    let packaged: Value = serde_json::from_str(include_str!("../../assets/byok-catalog.json")).unwrap();
    assert_eq!(packaged, bundle["byokCatalog"], "copied as it is shipped");

    let mut models = ModelsService::new(Box::new(Fixed(Vec::new())), AccountEpoch::new(1));
    models.apply(Command::CatalogChanged(CatalogFacts::shipped())).unwrap();
    let names = |models: &ModelsService| -> Vec<String> {
        let list = models.catalog_facts().byok_list.clone().unwrap();
        list.providers.iter().map(|provider| provider.name.clone()).collect()
    };
    let shipped = ["DeepSeek", "智谱 GLM", "MiniMax", "通义千问 Qwen", "Kimi (Moonshot)"];
    assert_eq!(names(&models), shipped);

    let version = packaged["catalog_version"].as_u64().unwrap();
    let list = |version: u64| {
        let mut document = byok();
        document["catalog_version"] = json!(version);
        let providers = document["providers"].as_array_mut().unwrap();
        providers.truncate(1);
        providers[0]["name"] = json!(format!("list {version}"));
        let mut unknown = providers[0].clone();
        unknown["id"] = json!("nobody-has-an-adapter");
        providers.push(unknown);
        decode_byok(&document).unwrap()
    };
    // Not newer than the one in force, whether it was fetched or read back.
    for old in [version, version - 1] {
        models.apply(Command::ByokCatalogArrived(list(old))).unwrap();
        let stored = StoredModels { byok: Some(list(old)), ..StoredModels::default() };
        models.apply(Command::StoredModelsArrived(stored)).unwrap();
        assert_eq!(names(&models), shipped);
    }
    let stored = StoredModels { byok: Some(list(version + 1)), ..StoredModels::default() };
    models.apply(Command::StoredModelsArrived(stored)).unwrap();
    assert_eq!(names(&models), [format!("list {}", version + 1)], "and no provider this build cannot reach");
    models.apply(Command::ByokCatalogArrived(list(version + 2))).unwrap();
    assert_eq!(names(&models), [format!("list {}", version + 2)]);
    let projected = models.catalog_facts().catalog.clone().unwrap().byok_providers;
    assert_eq!(projected.iter().map(|provider| provider.id.as_str()).collect::<Vec<_>>(), ["deepseek"]);
}

#[test]
fn ac07_a_refresh_that_drops_the_chosen_platform_model_keeps_the_choice_and_never_sends_on_another() {
    let mut models = refreshed_service();
    let chosen = ModelKey { source: ModelSource::Platform, provider_id: pid(PLATFORM), model_id: mid("glm-5.3") };
    let ready = models.pick(chosen.clone());
    assert_eq!((ready.executable_target.as_ref(), ready.send_block), (Some(&chosen), None));

    let gone = models.apply(Command::PlatformCatalogArrived(v4_without("glm-5.3"))).unwrap().clone();
    assert_eq!(gone.selected, Some(chosen.clone()), "the user's choice stays");
    assert_eq!(gone.selected_invalid, Some(SelectedInvalidReason::ProviderGone));
    assert_eq!(gone.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
    // The default would run, and the engine still registers the model: neither is sent on.
    assert!(matches!(gone.default, DefaultResolution::Model(_)));
    assert_eq!(gone.executable_target, None);
    assert!(!gone.choices.iter().any(|choice| choice.key == chosen), "it is not offered any more");

    // The balance is not read yet: what does not depend on it still holds.
    let unread = AccountFacts {
        epoch: AccountEpoch::new(1),
        account: None,
        logged_in: true,
        account_usable: false,
        verified: false,
    };
    let snapshot = models.apply(Command::AccountFactsArrived(unread)).unwrap();
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
    // Out of credit: paying would not bring the model back.
    let broke = AccountFacts {
        epoch: AccountEpoch::new(1),
        account: None,
        logged_in: true,
        account_usable: false,
        verified: true,
    };
    let snapshot = models.apply(Command::AccountFactsArrived(broke)).unwrap();
    assert_eq!(snapshot.selected_invalid, Some(SelectedInvalidReason::ProviderGone));

    // The model is back: the same choice runs again without being made again.
    let account = AccountFacts {
        epoch: AccountEpoch::new(1),
        account: None,
        logged_in: true,
        account_usable: true,
        verified: true,
    };
    models.apply(Command::AccountFactsArrived(account)).unwrap();
    let back = models.apply(Command::PlatformCatalogArrived(decode_v4(&v4()).unwrap())).unwrap();
    assert_eq!((back.executable_target.as_ref(), back.send_block), (Some(&chosen), None));
}

#[test]
fn ac07_a_platform_refresh_never_revokes_a_direct_providers_model() {
    let mut models = refreshed_service();
    let own =
        ModelKey { source: ModelSource::Byok, provider_id: pid("deepseek-byok"), model_id: mid("deepseek-v4-pro") };
    models.pick(own.clone());
    let snapshot = models.apply(Command::PlatformCatalogArrived(v4_without("deepseek-v4-pro"))).unwrap();
    assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&own), None));
}
