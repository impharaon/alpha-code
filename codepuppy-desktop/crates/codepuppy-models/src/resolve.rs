//! The three independent model predicates (design §4.1), ported from `model-default-core.ts`:
//! selection verdict, automatic default and send preflight. They are pure functions over
//! the inputs below; no clock, no I/O and no pricing.
//!
//! Selection retention and executability are separate questions. A local BYOK selection is
//! kept even when the engine list lacks it (#595), and the preflight then refuses to submit
//! it. An empty `Ready` list is a fact ("nothing registered"), not "not ready" (#686).

use std::collections::BTreeMap;

use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelId, ModelKey, ModelSource, PreflightBlockReason,
    ProviderId, ReasoningVariantId, ResolvedModel, SelectedInvalidReason, SelectedVerdict, SendBlockReason,
};

use crate::ModelChoice;

/// Suffix of the engine-side provider id of an injected BYOK direct node (`<id>-byok`).
const BYOK_ENGINE_SUFFIX: &str = "-byok";

/// Is this engine-side provider id an injected BYOK direct node? Same rule as
/// `isByokEngineId` in `codepuppy-model-types.ts`.
pub fn is_byok_engine_id(provider_id: &str) -> bool {
    provider_id.ends_with(BYOK_ENGINE_SUFFIX)
}

/// One platform model of the effective catalog. There is deliberately no pricing field:
/// the resolution chain must never see a price (#679).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogModel {
    pub id: ModelId,
    pub name: String,
    /// Reasoning variant names in catalog order.
    pub variants: Vec<ReasoningVariantId>,
}

/// Per-model metadata of one BYOK catalog provider (`ByokProvider.modelMeta`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ByokModelMeta {
    /// Reasoning variant names in catalog order.
    pub variants: Vec<ReasoningVariantId>,
}

/// A BYOK catalog provider, keyed by its display id (the engine id is `<id>-byok`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokCatalogProvider {
    pub id: ProviderId,
    pub model_meta: BTreeMap<ModelId, ByokModelMeta>,
}

/// The catalog facts the resolution chain reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    /// The only basis of the platform automatic default; absent or not in
    /// `platform_models` means no platform default (#679).
    pub default_platform_model: Option<ModelId>,
    pub platform_models: Vec<CatalogModel>,
    pub byok_providers: Vec<ByokCatalogProvider>,
}

/// Inputs of the selection verdict and the default resolution (`ModelResolveCtx`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelResolveCtx {
    pub logged_in: bool,
    /// The account can pay for the platform proxy (active membership or positive wallet).
    pub account_usable: bool,
    /// Whether `account_usable` is a known fact. `None` counts as known.
    pub account_verified: Option<bool>,
    pub platform_provider_id: Option<ProviderId>,
    pub engine_models: EngineModelFacts,
    /// BYOK providers whose key is configured and that the engine registered.
    pub configured_providers: Vec<ProviderId>,
    /// Engine-side ids of local catalog BYOK providers with a configured local key; decided
    /// by local facts only and never filtered by the engine list (#595).
    pub local_keyed_byok_providers: Vec<ProviderId>,
    /// The user's new-chat default model (`settings.ui.models.new_chat`, #2000).
    pub preferred: Option<EngineModelRef>,
    pub catalog: Option<ModelCatalog>,
}

/// Inputs of the send preflight. Readiness is carried by `engine_models` itself, so a
/// caller cannot forget it (#686).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightCtx {
    pub engine_models: EngineModelFacts,
    pub logged_in: bool,
    pub platform_provider_id: Option<ProviderId>,
    pub has_configured_byok: bool,
}

/// Registered models; `NotReady` registers nothing that could revoke a selection.
fn registered(facts: &EngineModelFacts) -> &[EngineModelRef] {
    match facts {
        EngineModelFacts::NotReady => &[],
        EngineModelFacts::Ready(models) => models,
    }
}

fn is_platform(provider_id: &ProviderId, platform: Option<&ProviderId>) -> bool {
    platform.is_some_and(|platform| platform == provider_id)
}

fn has_provider(models: &[EngineModelRef], provider_id: &ProviderId) -> bool {
    models.iter().any(|model| &model.provider_id == provider_id)
}

/// Variant names of a BYOK catalog model, or none when the catalog does not list it.
fn byok_variants(
    catalog: &ModelCatalog,
    engine_provider_id: &ProviderId,
    model_id: &ModelId,
) -> Vec<ReasoningVariantId> {
    let Some(display_id) = engine_provider_id.as_str().strip_suffix(BYOK_ENGINE_SUFFIX) else {
        return Vec::new();
    };
    catalog
        .byok_providers
        .iter()
        .find(|provider| provider.id.as_str() == display_id)
        .and_then(|provider| provider.model_meta.get(model_id))
        .map(|meta| meta.variants.clone())
        .unwrap_or_default()
}

/// Variants of a non-platform model: BYOK catalog metadata for direct nodes, none otherwise
/// (custom node variants live only in the engine list).
fn direct_variants(catalog: Option<&ModelCatalog>, model: &EngineModelRef) -> Vec<ReasoningVariantId> {
    match catalog {
        Some(catalog) if is_byok_engine_id(model.provider_id.as_str()) => {
            byok_variants(catalog, &model.provider_id, &model.model_id)
        }
        _ => Vec::new(),
    }
}

fn platform_model(provider_id: &ProviderId, pick: &CatalogModel) -> DefaultResolution {
    DefaultResolution::Model(ResolvedModel {
        provider_id: provider_id.clone(),
        model_id: pick.id.clone(),
        name: pick.name.clone(),
        variants: pick.variants.clone(),
    })
}

fn direct_model(catalog: Option<&ModelCatalog>, model: &EngineModelRef) -> DefaultResolution {
    DefaultResolution::Model(ResolvedModel {
        provider_id: model.provider_id.clone(),
        model_id: model.model_id.clone(),
        name: model.model_id.as_str().to_owned(),
        variants: direct_variants(catalog, model),
    })
}

/// Parses the persisted `provider/model` preference. Empty, missing either side, or either
/// side with leading or trailing whitespace means "not set". The model id may itself
/// contain `/` (`openrouter-byok/anthropic/claude`).
pub fn preferred_model_ref(raw: &str) -> Option<EngineModelRef> {
    let (provider, model) = raw.split_once('/')?;
    let well_formed = |part: &str| !part.is_empty() && part.trim() == part;
    if !well_formed(provider) || !well_formed(model) {
        return None;
    }
    Some(EngineModelRef { provider_id: ProviderId::new(provider).ok()?, model_id: ModelId::new(model).ok()? })
}

/// Level 1: is the current selection usable? Only definite negative facts revoke it.
pub fn check_selected_model(selected: &EngineModelRef, ctx: &ModelResolveCtx) -> SelectedVerdict {
    if is_platform(&selected.provider_id, ctx.platform_provider_id.as_ref()) {
        if !ctx.logged_in {
            return Err(SelectedInvalidReason::NeedsLogin);
        }
        if !ctx.account_usable {
            return Err(SelectedInvalidReason::NeedsCredit);
        }
        return Ok(());
    }
    if ctx.local_keyed_byok_providers.contains(&selected.provider_id) {
        return Ok(());
    }
    let models = registered(&ctx.engine_models);
    if !models.is_empty() && !has_provider(models, &selected.provider_id) {
        return Err(SelectedInvalidReason::ProviderGone);
    }
    Ok(())
}

/// Levels 2 to 4: the automatic default. `Wait` while engine facts are unknown or a platform
/// preference awaits the account value; `None` when nothing can be defaulted.
pub fn resolve_default_model(ctx: &ModelResolveCtx) -> DefaultResolution {
    let models = registered(&ctx.engine_models);
    if models.is_empty() {
        return DefaultResolution::Wait;
    }
    let catalog = ctx.catalog.as_ref();
    let platform = ctx.platform_provider_id.as_ref();

    if let Some(preferred) = ctx.preferred.as_ref().and_then(|reference| preferred_model(reference, ctx, models)) {
        return preferred;
    }

    if let (Some(catalog), Some(platform)) = (catalog, platform)
        && ctx.logged_in
        && ctx.account_usable
        && has_provider(models, platform)
        && let Some(pick) = catalog
            .default_platform_model
            .as_ref()
            .and_then(|declared| catalog.platform_models.iter().find(|model| &model.id == declared))
    {
        return platform_model(platform, pick);
    }

    for provider_id in &ctx.configured_providers {
        if is_platform(provider_id, platform) {
            continue;
        }
        if let Some(model) = models.iter().find(|model| &model.provider_id == provider_id) {
            return direct_model(catalog, model);
        }
    }
    DefaultResolution::None
}

/// The user's new-chat default, if it is usable right now (#2000). `None` falls through.
fn preferred_model(
    reference: &EngineModelRef,
    ctx: &ModelResolveCtx,
    models: &[EngineModelRef],
) -> Option<DefaultResolution> {
    let catalog = ctx.catalog.as_ref();
    if is_platform(&reference.provider_id, ctx.platform_provider_id.as_ref()) {
        let pick = catalog?.platform_models.iter().find(|model| model.id == reference.model_id)?;
        if !ctx.logged_in || !has_provider(models, &reference.provider_id) {
            return None;
        }
        if !ctx.account_usable {
            return (ctx.account_verified == Some(false)).then_some(DefaultResolution::Wait);
        }
        return Some(platform_model(&reference.provider_id, pick));
    }
    if !models.contains(reference) {
        return None;
    }
    Some(direct_model(catalog, reference))
}

/// The last check before submission. `None` lets the send through.
pub fn preflight_block_reason(selected: Option<&EngineModelRef>, ctx: &PreflightCtx) -> Option<PreflightBlockReason> {
    let EngineModelFacts::Ready(models) = &ctx.engine_models else {
        return Some(PreflightBlockReason::NotReady);
    };
    match selected {
        Some(model) if is_platform(&model.provider_id, ctx.platform_provider_id.as_ref()) && !ctx.logged_in => {
            Some(PreflightBlockReason::PlatformNeedsLogin)
        }
        Some(model) if is_byok_engine_id(model.provider_id.as_str()) && !models.contains(model) => {
            Some(PreflightBlockReason::ByokNotRegistered)
        }
        Some(_) => None,
        None if !ctx.logged_in && !ctx.has_configured_byok => Some(PreflightBlockReason::NothingUsable),
        None => None,
    }
}

/// The source a registered engine model belongs to: the platform provider, an injected BYOK
/// direct node, or a custom endpoint. Same rule the picker rows use.
pub fn model_source(provider_id: &ProviderId, platform: Option<&ProviderId>) -> ModelSource {
    if is_platform(provider_id, platform) {
        ModelSource::Platform
    } else if is_byok_engine_id(provider_id.as_str()) {
        ModelSource::Byok
    } else {
        ModelSource::Custom
    }
}

/// The model a send runs on, or why there is none. This is the single executability verdict:
/// an unusable kept selection blocks first (the selection itself stays visible), then the
/// preflight; only then the explicit selection, else the automatic default. A default still
/// waiting on facts is "not known yet", never a refusal.
pub fn send_verdict(
    selected: Option<&ModelKey>,
    selected_invalid: Option<SelectedInvalidReason>,
    preflight: Option<PreflightBlockReason>,
    default: &DefaultResolution,
    platform: Option<&ProviderId>,
) -> Result<ModelKey, SendBlockReason> {
    if let Some(reason) = selected_invalid {
        return Err(SendBlockReason::Selected(reason));
    }
    if let Some(reason) = preflight {
        return Err(SendBlockReason::Preflight(reason));
    }
    if let Some(key) = selected {
        return Ok(key.clone());
    }
    match default {
        DefaultResolution::Model(model) => Ok(ModelKey {
            source: model_source(&model.provider_id, platform),
            provider_id: model.provider_id.clone(),
            model_id: model.model_id.clone(),
        }),
        DefaultResolution::Wait => Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady)),
        DefaultResolution::None => Err(SendBlockReason::NoModel),
    }
}

/// The models the picker offers, in display order: platform catalog models, then the models of
/// local-keyed BYOK providers (kept even when the engine has not registered them, #595), then the
/// other registered models (BYOK direct nodes, custom endpoints). `selectable` is the selection
/// verdict of [`check_selected_model`]; a registered platform model absent from the catalog is not
/// offered, so the picker never surfaces an unpriced paid source.
pub fn model_choices(ctx: &ModelResolveCtx) -> Vec<ModelChoice> {
    let mut choices: Vec<ModelChoice> = Vec::new();
    let mut push = |source: ModelSource, reference: EngineModelRef, name: String| {
        if choices.iter().any(|choice| choice.key.engine_ref() == reference) {
            return;
        }
        let selectable = check_selected_model(&reference, ctx).is_ok();
        let key = ModelKey { source, provider_id: reference.provider_id, model_id: reference.model_id };
        choices.push(ModelChoice { key, name, selectable });
    };
    let platform = ctx.platform_provider_id.as_ref();
    if let (Some(platform), Some(catalog)) = (platform, ctx.catalog.as_ref()) {
        for model in &catalog.platform_models {
            let reference = EngineModelRef { provider_id: platform.clone(), model_id: model.id.clone() };
            push(ModelSource::Platform, reference, model.name.clone());
        }
    }
    if let Some(catalog) = ctx.catalog.as_ref() {
        for engine_id in &ctx.local_keyed_byok_providers {
            let Some(display_id) = engine_id.as_str().strip_suffix(BYOK_ENGINE_SUFFIX) else { continue };
            let Some(provider) = catalog.byok_providers.iter().find(|provider| provider.id.as_str() == display_id)
            else {
                continue;
            };
            for model_id in provider.model_meta.keys() {
                let reference = EngineModelRef { provider_id: engine_id.clone(), model_id: model_id.clone() };
                push(ModelSource::Byok, reference, model_id.as_str().to_owned());
            }
        }
    }
    for model in registered(&ctx.engine_models) {
        if is_platform(&model.provider_id, platform) {
            continue;
        }
        push(model_source(&model.provider_id, platform), model.clone(), model.model_id.as_str().to_owned());
    }
    choices
}
