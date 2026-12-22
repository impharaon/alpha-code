//! Port of `model-default-core.test.ts` (REQ-069/090, #595, #679, #686, #2000). Each TS case
//! keeps its name; Rust-only cases are marked "native".

use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, PreflightBlockReason, ResolvedModel, SelectedInvalidReason,
};

use super::custom_providers::entry;
use super::{PLATFORM, catalog, engine_with_ds, engine_with_proxy, mid, mref, pid, var};
use crate::custom_providers::CustomProvidersV1;
use crate::resolve::{
    ModelCatalog, ModelResolveCtx, PreflightCtx, check_selected_model, is_byok_engine_id, preferred_model_ref,
    preflight_block_reason, resolve_default_model, selection_verdict,
};

/// `ctx({})` of the TS suite. `engineModels: []` there means "not ready" for resolution.
fn ctx() -> ModelResolveCtx {
    ModelResolveCtx {
        logged_in: false,
        account_usable: false,
        account_verified: None,
        platform_provider_id: Some(pid(PLATFORM)),
        engine_models: EngineModelFacts::NotReady,
        configured_providers: Vec::new(),
        local_keyed_byok_providers: Vec::new(),
        preferred: None,
        catalog: Some(catalog()),
        custom_providers: None,
    }
}

fn ready(models: Vec<EngineModelRef>) -> EngineModelFacts {
    EngineModelFacts::Ready(models)
}

fn usable(models: Vec<EngineModelRef>) -> ModelResolveCtx {
    ModelResolveCtx { logged_in: true, account_usable: true, engine_models: ready(models), ..ctx() }
}

fn model(provider: &str, id: &str, name: &str, variants: &[&str]) -> DefaultResolution {
    DefaultResolution::Model(ResolvedModel {
        provider_id: pid(provider),
        model_id: mid(id),
        name: name.to_owned(),
        variants: variants.iter().map(|v| var(v)).collect(),
    })
}

fn picked_id(resolution: &DefaultResolution) -> String {
    match resolution {
        DefaultResolution::Model(model) => model.model_id.as_str().to_owned(),
        DefaultResolution::Wait => String::from("wait"),
        DefaultResolution::None => String::from("none"),
    }
}

fn picked_provider(resolution: &DefaultResolution) -> Option<String> {
    match resolution {
        DefaultResolution::Model(model) => Some(model.provider_id.as_str().to_owned()),
        DefaultResolution::Wait | DefaultResolution::None => None,
    }
}

fn proxy_model() -> EngineModelRef {
    mref(PLATFORM, "claude-sonnet-5")
}

fn ds_model() -> EngineModelRef {
    mref("deepseek", "deepseek-chat")
}

fn with_catalog(base: ModelResolveCtx, edit: impl FnOnce(&mut ModelCatalog)) -> ModelResolveCtx {
    let mut cat = catalog();
    edit(&mut cat);
    ModelResolveCtx { catalog: Some(cat), ..base }
}

// ── checkSelectedModel ───────────────────────────────────────────────────────────────────

#[test]
fn proxy_model_logged_out_needs_login() {
    assert_eq!(check_selected_model(&proxy_model(), &ctx()), Err(SelectedInvalidReason::NeedsLogin));
}

#[test]
fn proxy_model_logged_in_without_credit_needs_credit() {
    let c = ModelResolveCtx { logged_in: true, account_usable: false, ..ctx() };
    assert_eq!(check_selected_model(&proxy_model(), &c), Err(SelectedInvalidReason::NeedsCredit));
}

#[test]
fn proxy_model_logged_in_and_usable_is_ok_even_with_unready_or_empty_engine() {
    let c = ModelResolveCtx { logged_in: true, account_usable: true, ..ctx() };
    assert_eq!(check_selected_model(&proxy_model(), &c), Ok(()));
    let empty = ModelResolveCtx { engine_models: ready(Vec::new()), ..c };
    assert_eq!(check_selected_model(&proxy_model(), &empty), Ok(()), "native: Ready(empty) never revokes");
}

#[test]
fn byok_model_with_unready_engine_is_ok() {
    assert_eq!(check_selected_model(&ds_model(), &ctx()), Ok(()));
    let empty = ModelResolveCtx { engine_models: ready(Vec::new()), ..ctx() };
    assert_eq!(check_selected_model(&ds_model(), &empty), Ok(()), "native: cold start never revokes");
}

#[test]
fn byok_model_missing_from_loaded_engine_list_is_provider_gone() {
    let c = ModelResolveCtx { engine_models: ready(engine_with_proxy()), ..ctx() };
    assert_eq!(check_selected_model(&ds_model(), &c), Err(SelectedInvalidReason::ProviderGone));
}

#[test]
fn byok_model_still_registered_is_ok_regardless_of_login() {
    let c = ModelResolveCtx { engine_models: ready(engine_with_ds()), ..ctx() };
    assert_eq!(check_selected_model(&ds_model(), &c), Ok(()));
}

#[test]
fn issue_595_local_keyed_byok_survives_engine_list_without_it() {
    let local = mref("deepseek-byok", "deepseek-v4-flash");
    let keyed = ModelResolveCtx {
        engine_models: ready(engine_with_proxy()),
        local_keyed_byok_providers: vec![pid("deepseek-byok")],
        ..ctx()
    };
    assert_eq!(check_selected_model(&local, &keyed), Ok(()));
    // Counter-example: same shape without a local key is revoked.
    let unkeyed = ModelResolveCtx { engine_models: ready(engine_with_proxy()), ..ctx() };
    assert_eq!(check_selected_model(&local, &unkeyed), Err(SelectedInvalidReason::ProviderGone));
    // The exemption covers local catalog BYOK only: a vanished custom node is revoked.
    assert_eq!(check_selected_model(&mref("my-endpoint", "x"), &keyed), Err(SelectedInvalidReason::ProviderGone));
}

#[test]
fn issue_595_exemption_never_reaches_the_platform_proxy() {
    let c = ModelResolveCtx { local_keyed_byok_providers: vec![pid(PLATFORM)], ..ctx() };
    assert_eq!(check_selected_model(&proxy_model(), &c), Err(SelectedInvalidReason::NeedsLogin));
}

// ── resolveDefaultModel ──────────────────────────────────────────────────────────────────

#[test]
fn unready_engine_waits() {
    let c = ModelResolveCtx { logged_in: true, account_usable: true, ..ctx() };
    assert_eq!(resolve_default_model(&c), DefaultResolution::Wait);
    let empty = ModelResolveCtx { engine_models: ready(Vec::new()), ..c };
    assert_eq!(resolve_default_model(&empty), DefaultResolution::Wait, "native: Ready(empty) also waits");
}

#[test]
fn level_2_picks_the_declared_platform_model() {
    assert_eq!(
        resolve_default_model(&usable(engine_with_proxy())),
        model(PLATFORM, "deepseek-v4-flash", "DeepSeek V4 Flash", &[])
    );
}

#[test]
fn level_2_follows_a_different_declaration_with_its_variants() {
    let c = with_catalog(usable(engine_with_proxy()), |cat| cat.default_platform_model = Some(mid("claude-fable-5")));
    assert_eq!(resolve_default_model(&c), model(PLATFORM, "claude-fable-5", "Claude Fable 5", &["高"]));
}

#[test]
fn issue_679_reversed_catalog_order_picks_the_same_model() {
    let c = with_catalog(usable(engine_with_proxy()), |cat| cat.platform_models.reverse());
    assert_eq!(picked_id(&resolve_default_model(&c)), "deepseek-v4-flash");
}

#[test]
fn issue_679_absent_declaration_never_falls_back_to_a_platform_model() {
    let c = with_catalog(usable(engine_with_proxy()), |cat| cat.default_platform_model = None);
    assert_eq!(resolve_default_model(&c), DefaultResolution::None);
}

#[test]
fn issue_679_declaration_filtered_out_of_catalog_never_falls_back_in_any_order() {
    let filtered = |cat: &mut ModelCatalog| cat.default_platform_model = Some(mid("model-that-edition-filtered-out"));
    let c = with_catalog(usable(engine_with_proxy()), filtered);
    assert_eq!(resolve_default_model(&c), DefaultResolution::None);
    let reversed = with_catalog(usable(engine_with_proxy()), |cat| {
        filtered(cat);
        cat.platform_models.reverse();
    });
    assert_eq!(resolve_default_model(&reversed), DefaultResolution::None);
}

#[test]
fn issue_679_absent_declaration_still_degrades_to_keyed_byok() {
    let base = ModelResolveCtx {
        configured_providers: vec![pid("deepseek")],
        ..usable([engine_with_proxy(), engine_with_ds()].concat())
    };
    let c = with_catalog(base, |cat| cat.default_platform_model = None);
    assert_eq!(picked_provider(&resolve_default_model(&c)).as_deref(), Some("deepseek"));
}

#[test]
fn logged_out_never_defaults_to_platform_and_degrades_to_keyed_byok() {
    let c = ModelResolveCtx {
        engine_models: ready([engine_with_proxy(), engine_with_ds()].concat()),
        configured_providers: vec![pid("deepseek")],
        ..ctx()
    };
    assert_eq!(resolve_default_model(&c), model("deepseek", "deepseek-chat", "deepseek-chat", &[]));
}

#[test]
fn level_3_byok_variants_come_only_from_the_byok_catalog() {
    let level3 = |id: &str| ModelResolveCtx {
        engine_models: ready(vec![mref("zhipuai-byok", id)]),
        configured_providers: vec![pid("zhipuai-byok")],
        ..ctx()
    };
    // A platform namesake is not borrowed.
    assert_eq!(
        resolve_default_model(&level3("claude-sonnet-5")),
        model("zhipuai-byok", "claude-sonnet-5", "claude-sonnet-5", &[])
    );
    assert_eq!(
        resolve_default_model(&level3("glm-4.5-air")),
        model("zhipuai-byok", "glm-4.5-air", "glm-4.5-air", &["开", "关"])
    );
    assert_eq!(resolve_default_model(&level3("glm-nowhere")), model("zhipuai-byok", "glm-nowhere", "glm-nowhere", &[]));
}

#[test]
fn logged_in_without_credit_degrades_to_byok() {
    let c = ModelResolveCtx {
        account_usable: false,
        configured_providers: vec![pid("deepseek")],
        ..usable([engine_with_proxy(), engine_with_ds()].concat())
    };
    assert_eq!(picked_provider(&resolve_default_model(&c)).as_deref(), Some("deepseek"));
}

#[test]
fn byok_counts_only_keyed_providers() {
    let c = ModelResolveCtx { engine_models: ready([engine_with_proxy(), engine_with_ds()].concat()), ..ctx() };
    assert_eq!(resolve_default_model(&c), DefaultResolution::None);
}

#[test]
fn platform_id_in_configured_providers_is_skipped() {
    let c = ModelResolveCtx {
        engine_models: ready(engine_with_proxy()),
        configured_providers: vec![pid(PLATFORM)],
        ..ctx()
    };
    assert_eq!(resolve_default_model(&c), DefaultResolution::None);
}

#[test]
fn level_4_nothing_usable_is_none() {
    let c = ModelResolveCtx { engine_models: ready(engine_with_proxy()), ..ctx() };
    assert_eq!(resolve_default_model(&c), DefaultResolution::None);
}

#[test]
fn native_logged_in_usable_without_registered_proxy_degrades_without_waiting() {
    let c = ModelResolveCtx { configured_providers: vec![pid("deepseek")], ..usable(engine_with_ds()) };
    assert_eq!(picked_provider(&resolve_default_model(&c)).as_deref(), Some("deepseek"));
}

#[test]
fn native_missing_catalog_skips_platform_and_byok_variants() {
    let c = ModelResolveCtx {
        catalog: None,
        engine_models: ready(vec![mref("zhipuai-byok", "glm-4.5-air")]),
        configured_providers: vec![pid("zhipuai-byok")],
        ..usable(engine_with_proxy())
    };
    assert_eq!(resolve_default_model(&c), model("zhipuai-byok", "glm-4.5-air", "glm-4.5-air", &[]));
}

/// Native: who is signed in and what they can pay decides over the platform's models and never over a
/// model the user brings a key for.
#[test]
fn ac19_only_the_platforms_models_depend_on_the_platform_account() {
    use SelectedInvalidReason::{NeedsCredit, NeedsLogin};
    let (byok, custom) = (mref("deepseek-byok", "deepseek-v4-flash"), mref("my-lab", "lab-large"));
    let list = CustomProvidersV1::new(vec![entry("my-lab", &["lab-large"])]).unwrap();
    for (logged_in, account_usable, account_verified, platform) in [
        (false, false, None, Err(NeedsLogin)),
        (false, false, Some(true), Err(NeedsLogin)),
        (true, false, Some(true), Err(NeedsCredit)),
        (true, true, Some(true), Ok(())),
        // Not known yet: nothing is refused by name.
        (false, false, Some(false), Ok(())),
        (true, false, Some(false), Ok(())),
    ] {
        let state = (logged_in, account_usable, account_verified);
        let facts = ready(vec![proxy_model(), byok.clone(), custom.clone()]);
        let c = ModelResolveCtx {
            logged_in,
            account_usable,
            account_verified,
            engine_models: facts.clone(),
            local_keyed_byok_providers: vec![pid("deepseek-byok")],
            custom_providers: Some(list.clone()),
            ..ctx()
        };
        assert_eq!(selection_verdict(&proxy_model(), &c), platform, "platform, {state:?}");
        let sends = PreflightCtx {
            engine_models: facts,
            logged_in,
            has_configured_byok: true,
            local_custom_models: vec![custom.clone()],
            ..pctx()
        };
        for own in [&byok, &custom] {
            assert_eq!(selection_verdict(own, &c), Ok(()), "{own:?}, {state:?}");
            assert_eq!(preflight_block_reason(Some(own), &sends), None, "{own:?}, {state:?}");
        }
    }
}

// ── preflightBlockReason ─────────────────────────────────────────────────────────────────

/// `pctx({})` of the TS suite: engine facts ready with an empty list.
fn pctx() -> PreflightCtx {
    PreflightCtx {
        engine_models: ready(Vec::new()),
        logged_in: false,
        platform_provider_id: Some(pid(PLATFORM)),
        has_configured_byok: false,
        local_custom_models: Vec::new(),
    }
}

fn not_ready(base: PreflightCtx) -> PreflightCtx {
    PreflightCtx { engine_models: EngineModelFacts::NotReady, ..base }
}

#[test]
fn preflight_logged_out_platform_selection_needs_login() {
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &pctx()), Some(PreflightBlockReason::PlatformNeedsLogin));
}

#[test]
fn preflight_logged_in_platform_selection_passes() {
    let c = PreflightCtx { logged_in: true, ..pctx() };
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &c), None);
}

#[test]
fn preflight_plain_byok_selection_passes_logged_out() {
    assert_eq!(preflight_block_reason(Some(&ds_model()), &pctx()), None);
}

#[test]
fn preflight_no_selection_logged_out_without_keys_is_nothing_usable() {
    assert_eq!(preflight_block_reason(None, &pctx()), Some(PreflightBlockReason::NothingUsable));
}

#[test]
fn preflight_no_selection_with_a_key_passes() {
    let c = PreflightCtx { has_configured_byok: true, ..pctx() };
    assert_eq!(preflight_block_reason(None, &c), None);
}

#[test]
fn preflight_no_selection_logged_in_passes() {
    let c = PreflightCtx { logged_in: true, ..pctx() };
    assert_eq!(preflight_block_reason(None, &c), None);
}

#[test]
fn issue_595_local_byok_missing_from_non_empty_list_is_not_registered() {
    let byok = mref("deepseek-byok", "deepseek-v4-flash");
    let c = PreflightCtx { engine_models: ready(engine_with_proxy()), ..pctx() };
    assert_eq!(preflight_block_reason(Some(&byok), &c), Some(PreflightBlockReason::ByokNotRegistered));
}

#[test]
fn issue_595_registered_byok_passes_and_unknown_model_id_is_blocked() {
    let byok = mref("deepseek-byok", "deepseek-v4-flash");
    let c = PreflightCtx { engine_models: ready(vec![byok.clone()]), ..pctx() };
    assert_eq!(preflight_block_reason(Some(&byok), &c), None);
    let ghost = mref("deepseek-byok", "ghost");
    assert_eq!(preflight_block_reason(Some(&ghost), &c), Some(PreflightBlockReason::ByokNotRegistered));
}

#[test]
fn issue_595_ready_empty_list_is_not_registered() {
    let byok = mref("deepseek-byok", "deepseek-v4-flash");
    assert_eq!(preflight_block_reason(Some(&byok), &pctx()), Some(PreflightBlockReason::ByokNotRegistered));
}

#[test]
fn issue_595_empty_list_does_not_spill_to_platform_or_custom_nodes() {
    let c = PreflightCtx { logged_in: true, ..pctx() };
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &c), None);
    assert_eq!(preflight_block_reason(Some(&mref("my-endpoint", "x")), &c), None);
}

#[test]
fn issue_595_constraint_does_not_spill_with_a_loaded_list() {
    let c = PreflightCtx { logged_in: true, engine_models: ready(engine_with_ds()), ..pctx() };
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &c), None);
    assert_eq!(preflight_block_reason(Some(&mref("my-endpoint", "x")), &c), None);
}

#[test]
fn issue_686_unready_engine_with_byok_selection_is_not_ready() {
    let byok = mref("deepseek-byok", "deepseek-v4-flash");
    assert_eq!(preflight_block_reason(Some(&byok), &not_ready(pctx())), Some(PreflightBlockReason::NotReady));
}

#[test]
fn issue_686_unready_engine_overrides_every_factual_refusal() {
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &pctx()), Some(PreflightBlockReason::PlatformNeedsLogin));
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &not_ready(pctx())), Some(PreflightBlockReason::NotReady));
    assert_eq!(preflight_block_reason(None, &pctx()), Some(PreflightBlockReason::NothingUsable));
    assert_eq!(preflight_block_reason(None, &not_ready(pctx())), Some(PreflightBlockReason::NotReady));
}

#[test]
fn issue_686_ready_engine_still_blocks_unregistered_byok() {
    let byok = mref("deepseek-byok", "deepseek-v4-flash");
    let loaded = PreflightCtx { engine_models: ready(engine_with_proxy()), ..pctx() };
    assert_eq!(preflight_block_reason(Some(&byok), &loaded), Some(PreflightBlockReason::ByokNotRegistered));
    let registered = PreflightCtx { engine_models: ready(vec![byok.clone()]), ..pctx() };
    assert_eq!(preflight_block_reason(Some(&byok), &registered), None);
}

#[test]
fn preflight_unknown_platform_id_does_not_misjudge_platform() {
    let c = PreflightCtx { platform_provider_id: None, has_configured_byok: true, ..pctx() };
    assert_eq!(preflight_block_reason(Some(&proxy_model()), &c), None);
}

// ── #2000 new-chat default model ─────────────────────────────────────────────────────────

fn preferring(preferred: Option<EngineModelRef>) -> ModelResolveCtx {
    ModelResolveCtx {
        configured_providers: vec![pid("deepseek")],
        preferred,
        ..usable([engine_with_proxy(), engine_with_ds()].concat())
    }
}

#[test]
fn issue_2000_usable_platform_preference_wins_over_declared_default() {
    let c = preferring(Some(mref(PLATFORM, "claude-fable-5")));
    assert_eq!(resolve_default_model(&c), model(PLATFORM, "claude-fable-5", "Claude Fable 5", &["高"]));
}

#[test]
fn issue_2000_registered_byok_preference_wins() {
    assert_eq!(
        resolve_default_model(&preferring(Some(ds_model()))),
        model("deepseek", "deepseek-chat", "deepseek-chat", &[])
    );
}

#[test]
fn issue_2000_unset_preference_keeps_the_declared_default() {
    assert_eq!(picked_id(&resolve_default_model(&preferring(None))), "deepseek-v4-flash");
}

#[test]
fn issue_2000_unusable_preference_degrades_along_the_chain() {
    assert_eq!(picked_id(&resolve_default_model(&preferring(Some(mref("gone", "x"))))), "deepseek-v4-flash");
    let platform = Some(mref(PLATFORM, "claude-fable-5"));
    let logged_out = ModelResolveCtx { logged_in: false, ..preferring(platform.clone()) };
    assert_eq!(picked_id(&resolve_default_model(&logged_out)), "deepseek-chat");
    let no_credit = ModelResolveCtx { account_usable: false, account_verified: Some(true), ..preferring(platform) };
    assert_eq!(picked_id(&resolve_default_model(&no_credit)), "deepseek-chat");
}

#[test]
fn issue_2000_platform_preference_waits_for_the_account_value() {
    let c = ModelResolveCtx {
        account_usable: false,
        account_verified: Some(false),
        ..preferring(Some(mref(PLATFORM, "claude-fable-5")))
    };
    assert_eq!(resolve_default_model(&c), DefaultResolution::Wait);
}

#[test]
fn native_issue_2000_platform_preference_missing_from_catalog_falls_through() {
    let c = ModelResolveCtx {
        account_usable: false,
        account_verified: Some(false),
        ..preferring(Some(mref(PLATFORM, "not-in-catalog")))
    };
    assert_eq!(picked_id(&resolve_default_model(&c)), "deepseek-chat");
}

#[test]
fn native_issue_2000_byok_preference_needs_exact_model_registration() {
    let c = preferring(Some(mref("deepseek", "deepseek-reasoner")));
    assert_eq!(picked_id(&resolve_default_model(&c)), "deepseek-v4-flash");
}

#[test]
fn issue_2000_preference_string_parsing() {
    assert_eq!(preferred_model_ref("codepuppy/claude-fable-5"), Some(mref("codepuppy", "claude-fable-5")));
    assert_eq!(
        preferred_model_ref("openrouter-byok/anthropic/claude"),
        Some(mref("openrouter-byok", "anthropic/claude"))
    );
    for raw in ["", "/x", "x/", "x", "/"] {
        assert_eq!(preferred_model_ref(raw), None, "{raw:?}");
    }
}

#[test]
fn native_preference_string_rejects_edge_whitespace_and_control_characters() {
    for raw in [" codepuppy/x", "codepuppy /x", "codepuppy/ x", "codepuppy/x ", " / ", "a/\n", "a\tb/x"] {
        assert_eq!(preferred_model_ref(raw), None, "{raw:?}");
    }
    assert_eq!(preferred_model_ref("local/my model"), Some(mref("local", "my model")));
}

#[test]
fn byok_engine_id_matches_the_suffix_rule() {
    assert!(is_byok_engine_id("deepseek-byok"));
    assert!(!is_byok_engine_id("deepseek"));
    assert!(!is_byok_engine_id("byok-deepseek"));
    assert!(!is_byok_engine_id("codepuppy"));
}
