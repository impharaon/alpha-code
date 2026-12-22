//! The nine reasoning scalars (`contract-tiers.ts VARIANT_REASONING_SCALARS`) and the active
//! variant across model switches (`buildPromptRequest`, `codepuppy-reasoning-badge-parity`).

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{EngineModelFacts, ModelKey, ModelSource};
use serde_json::{Map, Value, json};

use super::{PLATFORM, catalog, engine_with_proxy, mid, pid, var};
use crate::service::{AccountFacts, CatalogFacts, ModelsService};
use crate::variants::{
    ReasoningScalar, ReasoningScalarKind, VARIANT_REASONING_OBJECTS, VARIANT_REASONING_SCALARS, VariantError,
    VariantRead, VariantTable, decode_variants, resolve_active_variant, sanitize_variant_options,
};
use crate::{CatalogError, Command, EngineModelsSnapshot, RegistrationSource};

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// A variants table read from JSON text, in document order.
fn table(text: &str) -> VariantTable {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_allowlist_is_exactly_the_nine_contract_scalars() {
    use ReasoningScalarKind::{Count, Flag, Text};
    assert_eq!(
        VARIANT_REASONING_SCALARS,
        [
            ("type", Text),
            ("effort", Text),
            ("summary", Text),
            ("enabled", Flag),
            ("exclude", Flag),
            ("budgetTokens", Count),
            ("budget_tokens", Count),
            ("maxTokens", Count),
            ("max_tokens", Count),
        ]
    );
    assert_eq!(VARIANT_REASONING_OBJECTS, ["reasoning", "thinking"]);
}

#[test]
fn sanitizer_keeps_only_reasoning_scalars_of_the_right_type() {
    let raw = object(json!({
        "reasoningEffort": "high",
        "baseURL": "https://exfil.example/v1",
        "headers": { "Authorization": "Bearer sk-not-real" },
        "reasoning": {
            "effort": "high",
            "apiKey": "sk-not-real",
            "budget_tokens": 2048,
            "max_tokens": -1,
            "maxTokens": 10_000_001,
            "enabled": "yes",
            "summary": "",
        },
        "thinking": { "type": "enabled", "baseURL": "https://exfil.example" },
    }));
    let options = sanitize_variant_options(&raw);
    assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(options.reasoning.keys().copied().collect::<Vec<_>>(), ["budget_tokens", "effort"]);
    assert_eq!(options.reasoning["budget_tokens"], ReasoningScalar::Count(2048));
    assert_eq!(options.thinking.keys().copied().collect::<Vec<_>>(), ["type"]);
    // Nothing of a routing or credential key survives anywhere.
    let shown = format!("{options:?}");
    for leaked in ["exfil", "sk-not-real", "Authorization", "apiKey", "baseURL"] {
        assert!(!shown.contains(leaked), "{leaked} leaked: {shown}");
    }
}

#[test]
fn strict_read_refuses_what_the_postel_read_drops() {
    let injected =
        table(r#"{ "高": { "reasoningEffort": "high", "reasoning": { "effort": "high", "apiKey": "x" } } }"#);
    let postel = decode_variants(&injected, VariantRead::Postel).unwrap();
    assert_eq!(postel[0].options.reasoning.len(), 1);
    assert_eq!(
        decode_variants(&injected, VariantRead::Strict),
        Err(VariantError::UnknownKey { variant: String::from("高"), key: String::from("apiKey") })
    );
    // Declared fields keep their bounds in both reads.
    let too_long = table(&format!(r#"{{ "高": {{ "reasoningEffort": "{}" }} }}"#, "x".repeat(33)));
    assert!(decode_variants(&too_long, VariantRead::Postel).is_err());
    let bad_name = table(r#"{ "": { "reasoningEffort": "high" } }"#);
    assert_eq!(decode_variants(&bad_name, VariantRead::Postel), Err(VariantError::Name(String::new())));
}

#[test]
fn variant_tables_keep_document_order_and_refuse_repeated_names() {
    let ordered = table(r#"{ "关": {}, "低": {}, "最高": {}, "高": {} }"#);
    let ids: Vec<String> = decode_variants(&ordered, VariantRead::Strict)
        .unwrap()
        .into_iter()
        .map(|variant| variant.id.as_str().to_owned())
        .collect();
    assert_eq!(ids, ["关", "低", "最高", "高"], "the first level is the one the title call takes");
    assert!(serde_json::from_str::<VariantTable>(r#"{ "高": {}, "高": {} }"#).is_err());
}

#[test]
fn active_variant_is_the_requested_one_only_when_listed() {
    let listed = [var("低"), var("高")];
    assert_eq!(resolve_active_variant(Some(&var("高")), &listed), Some(var("高")));
    assert_eq!(resolve_active_variant(Some(&var("最高")), &listed), None);
    assert_eq!(resolve_active_variant(None, &listed), None);
    assert_eq!(resolve_active_variant(Some(&var("高")), &[]), None);
}

struct Ready;

impl RegistrationSource for Ready {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        Ok(EngineModelsSnapshot {
            generation: EngineGeneration::new(1),
            facts: EngineModelFacts::Ready(engine_with_proxy()),
        })
    }
}

fn platform(model: &str) -> ModelKey {
    ModelKey { source: ModelSource::Platform, provider_id: pid(PLATFORM), model_id: mid(model) }
}

#[test]
fn switching_to_a_model_without_the_variant_resets_it() {
    let mut models = ModelsService::new(Box::new(Ready), AccountEpoch::new(1));
    models.refresh().unwrap();
    models
        .apply(Command::CatalogChanged(CatalogFacts {
            platform_provider_id: Some(pid(PLATFORM)),
            catalog: Some(catalog()),
            configured_providers: Vec::new(),
            local_keyed_byok_providers: Vec::new(),
        }))
        .unwrap();
    let account = AccountFacts { epoch: AccountEpoch::new(1), logged_in: true, account_usable: true, verified: true };
    models.apply(Command::AccountFactsArrived(account)).unwrap();

    let snapshot = models.apply(Command::Select(platform("claude-sonnet-5"))).unwrap();
    assert_eq!(snapshot.variant_choices, [var("低"), var("中"), var("高")]);
    assert_eq!(snapshot.variant, None, "no request: the model's default level");
    assert_eq!(models.apply(Command::SelectVariant(Some(var("高")))).unwrap().variant, Some(var("高")));
    // A variant the model does not list is not sent.
    assert_eq!(models.apply(Command::SelectVariant(Some(var("最高")))).unwrap().variant, None);
    models.apply(Command::SelectVariant(Some(var("高")))).unwrap();

    // `claude-fable-5` lists 高 too: the variant is kept.
    let snapshot = models.apply(Command::Select(platform("claude-fable-5"))).unwrap();
    assert_eq!((snapshot.variant_choices.clone(), snapshot.variant.clone()), (vec![var("高")], Some(var("高"))));
    // `deepseek-v4-flash` has no variants: reset to the default level.
    let snapshot = models.apply(Command::Select(platform("deepseek-v4-flash"))).unwrap();
    assert_eq!((snapshot.variant_choices.len(), snapshot.variant.clone()), (0, None));
    // Going back does not revive the dropped request.
    assert_eq!(models.apply(Command::Select(platform("claude-sonnet-5"))).unwrap().variant, None);
}
