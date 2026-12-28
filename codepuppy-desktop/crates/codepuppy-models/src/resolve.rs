//! The three independent model predicates (design §4.1), ported from `model-default-core.ts`:
//! selection verdict, automatic default and send preflight. They are pure functions over
//! the inputs below; no clock, no I/O and no pricing.
//!
//! Selection retention and executability are separate questions. A local BYOK selection is
//! kept even when the engine list lacks it (#595), and the preflight then refuses to submit
//! it. An empty `Ready` list is a fact ("nothing registered"), not "not ready" (#686).
//!
//! Custom endpoints are judged the same way once the user's endpoint list is known: a model of a
//! usable endpoint is kept and offered before the engine registers it, and the preflight holds the
//! send until it does; a disabled, keyless or removed endpoint is a definite negative fact. While
//! the list is unknown, only the engine list judges custom models.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelId, ModelKey, ModelSource, PreflightBlockReason,
    ProviderId, ReasoningVariantId, ResolvedModel, SelectedInvalidReason, SelectedVerdict, SendBlockReason,
};
use codepuppy_contracts::settings::ModelSettings;

use crate::catalog_wire::{BYOK_ADAPTERS, ModelTraits, ModelTraitsIndex, byok_adapter};
use crate::custom_providers::CustomProvidersV1;
use crate::payer::Payer;
use crate::{ModelChoice, SavedDefault};

/// Suffix of the engine-side provider id of an injected BYOK direct node (`<id>-byok`).
const BYOK_ENGINE_SUFFIX: &str = "-byok";

/// Is this engine-side provider id an injected BYOK direct node? Same rule as
/// `isByokEngineId` in `codepuppy-model-types.ts`.
pub fn is_byok_engine_id(provider_id: &str) -> bool {
    provider_id.ends_with(BYOK_ENGINE_SUFFIX)
}

/// The built-in direct provider, by display id, whose key `engine_provider` needs and `configured` (the
/// providers the key table holds a key of) does not have. The key table alone decides: an engine that was
/// started with a key goes on registering the provider after the key is gone.
pub fn missing_byok_key(engine_provider: &ProviderId, configured: &BTreeSet<ProviderId>) -> Option<ProviderId> {
    let adapter = byok_adapter(engine_provider.as_str().strip_suffix(BYOK_ENGINE_SUFFIX)?)?;
    let display = ProviderId::new(adapter.id).ok()?;
    (!configured.contains(&display)).then_some(display)
}

/// Engine-side ids of the built-in direct providers `configured` has a key of, in the order of the adapter
/// table. A catalog that lists direct providers has to list the provider too (#595).
pub fn keyed_byok_providers(configured: &BTreeSet<ProviderId>, catalog: Option<&ModelCatalog>) -> Vec<ProviderId> {
    let listed = catalog.map(|catalog| catalog.byok_providers.as_slice()).unwrap_or_default();
    BYOK_ADAPTERS
        .iter()
        .filter(|adapter| configured.iter().any(|provider| provider.as_str() == adapter.id))
        .filter(|adapter| listed.is_empty() || listed.iter().any(|provider| provider.id.as_str() == adapter.id))
        .filter_map(|adapter| ProviderId::new(format!("{}{BYOK_ENGINE_SUFFIX}", adapter.id)).ok())
        .collect()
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
    /// What the catalog calls it; `None` where that is its id.
    pub name: Option<String>,
    /// Reasoning variant names in catalog order.
    pub variants: Vec<ReasoningVariantId>,
}

/// A BYOK catalog provider, keyed by its display id (the engine id is `<id>-byok`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokCatalogProvider {
    pub id: ProviderId,
    /// What the provider is called.
    pub name: String,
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
    /// The user's new-chat default model (`settings.ui.models.new_chat`, #2000). It decides here only when it is
    /// one of the platform: see [`own_default`].
    pub preferred: Option<EngineModelRef>,
    pub catalog: Option<ModelCatalog>,
    /// The user's custom endpoints; `None` while unknown.
    pub custom_providers: Option<CustomProvidersV1>,
}

/// Inputs of the send preflight. Readiness is carried by `engine_models` itself, so a
/// caller cannot forget it (#686).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightCtx {
    pub engine_models: EngineModelFacts,
    pub logged_in: bool,
    pub platform_provider_id: Option<ProviderId>,
    pub has_configured_byok: bool,
    /// Models of usable custom endpoints, by local facts only; the engine may not list them yet.
    pub local_custom_models: Vec<EngineModelRef>,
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

/// The endpoint list's verdict on a custom model: `None` when it has no say (the list is unknown
/// or `reference` is not a custom model), else whether a usable endpoint serves it.
fn custom_verdict(reference: &EngineModelRef, ctx: &ModelResolveCtx) -> Option<bool> {
    let custom = ctx.custom_providers.as_ref()?;
    let source = model_source(&reference.provider_id, ctx.platform_provider_id.as_ref(), Some(custom));
    (source == ModelSource::Custom).then(|| custom.allows(reference))
}

/// The direct provider the engine knows as `engine_provider_id`; `None` when the catalog does not list it.
fn direct_provider<'a>(
    catalog: Option<&'a ModelCatalog>,
    engine_provider_id: &ProviderId,
) -> Option<&'a ByokCatalogProvider> {
    let display_id = engine_provider_id.as_str().strip_suffix(BYOK_ENGINE_SUFFIX)?;
    catalog?.byok_providers.iter().find(|provider| provider.id.as_str() == display_id)
}

/// Variants of a non-platform model: BYOK catalog metadata for direct nodes, none otherwise
/// (custom node variants live only in the engine list).
fn direct_variants(catalog: Option<&ModelCatalog>, model: &EngineModelRef) -> Vec<ReasoningVariantId> {
    let meta =
        direct_provider(catalog, &model.provider_id).and_then(|provider| provider.model_meta.get(&model.model_id));
    meta.map(|meta| meta.variants.clone()).unwrap_or_default()
}

/// What the model `reference`, whose key the user brings, is called, and its supplier: a direct one as the catalog has
/// both, an endpoint of the user's own as they named it. A model nobody has a name for goes by its id.
fn own_names(source: ModelSource, reference: &EngineModelRef, ctx: &ModelResolveCtx) -> (String, Option<String>) {
    let id = || reference.model_id.as_str().to_owned();
    if source == ModelSource::Byok {
        let provider = direct_provider(ctx.catalog.as_ref(), &reference.provider_id);
        let named = provider.and_then(|provider| provider.model_meta.get(&reference.model_id)?.name.clone());
        return (named.unwrap_or_else(id), provider.map(|provider| provider.name.clone()));
    }
    let own = ctx.custom_providers.as_ref().and_then(|custom| custom.get(&reference.provider_id));
    (id(), own.map(|own| own.display_name.clone()))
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

/// The model of new chats as the user saved it in `settings`.
pub fn saved_default(settings: &ModelSettings) -> SavedDefault {
    preferred_model_ref(&settings.new_chat)
}

/// Does the platform catalog say that `model_id` is not served any more? A catalog that is not known,
/// or that lists no platform model at all, says nothing.
fn left_the_platform(model_id: &ModelId, catalog: Option<&ModelCatalog>) -> bool {
    let listed = catalog.map(|catalog| catalog.platform_models.as_slice()).unwrap_or_default();
    !listed.is_empty() && !listed.iter().any(|model| &model.id == model_id)
}

/// Why an account can use no model of the platform at all. Without a plan only a balance known to be negative refuses;
/// one not read yet does not.
pub(crate) const fn account_refusal(
    logged_in: bool,
    account_usable: bool,
    is_verified: bool,
) -> Option<SelectedInvalidReason> {
    match (logged_in, account_usable || !is_verified) {
        (false, _) => Some(SelectedInvalidReason::NeedsLogin),
        (true, false) => Some(SelectedInvalidReason::NeedsCredit),
        (true, true) => None,
    }
}

/// Level 1: is the current selection usable? Only definite negative facts revoke it.
pub fn check_selected_model(selected: &EngineModelRef, ctx: &ModelResolveCtx) -> SelectedVerdict {
    if is_platform(&selected.provider_id, ctx.platform_provider_id.as_ref()) {
        return match account_refusal(ctx.logged_in, ctx.account_usable, ctx.account_verified != Some(false)) {
            Some(SelectedInvalidReason::NeedsLogin) => Err(SelectedInvalidReason::NeedsLogin),
            // No payment brings back a model the platform took down.
            _ if left_the_platform(&selected.model_id, ctx.catalog.as_ref()) => {
                Err(SelectedInvalidReason::ProviderGone)
            }
            refusal => refusal.map_or(Ok(()), Err),
        };
    }
    if ctx.local_keyed_byok_providers.contains(&selected.provider_id) {
        return Ok(());
    }
    match custom_verdict(selected, ctx) {
        Some(true) => return Ok(()),
        Some(false) => return Err(SelectedInvalidReason::ProviderGone),
        None => {}
    }
    let models = registered(&ctx.engine_models);
    if !models.is_empty() && !has_provider(models, &selected.provider_id) {
        return Err(SelectedInvalidReason::ProviderGone);
    }
    Ok(())
}

/// The verdict on `selected` that the picker, the selection and the send share. An account whose facts
/// are still on their way refuses nothing: only what does not depend on it revokes a platform model.
pub fn selection_verdict(selected: &EngineModelRef, ctx: &ModelResolveCtx) -> SelectedVerdict {
    match check_selected_model(selected, ctx) {
        Err(SelectedInvalidReason::NeedsLogin | SelectedInvalidReason::NeedsCredit)
            if ctx.account_verified == Some(false) =>
        {
            Ok(())
        }
        verdict => verdict,
    }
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

    let runnable = |model: &&EngineModelRef| custom_verdict(model, ctx) != Some(false);
    for provider_id in &ctx.configured_providers {
        if is_platform(provider_id, platform) {
            continue;
        }
        if let Some(model) = models.iter().filter(runnable).find(|model| &model.provider_id == provider_id) {
            return direct_model(catalog, model);
        }
    }
    for entry in ctx.custom_providers.iter().flat_map(CustomProvidersV1::usable) {
        let served = |model: &&EngineModelRef| model.provider_id == entry.provider_id && entry.serves(&model.model_id);
        if let Some(model) = models.iter().find(served) {
            return direct_model(catalog, model);
        }
    }
    DefaultResolution::None
}

/// The saved model of new chats, when it runs on a service of the user's own. It is judged like a pick: one that
/// cannot run now stays and says why, and never becomes a model of the platform, which costs money.
pub fn own_default(saved: &SavedDefault) -> Option<&EngineModelRef> {
    saved.as_ref().filter(|saved| Payer::of(&saved.provider_id) == Payer::User)
}

/// The platform model the user saved for new chats, if it is usable right now (#2000). `None` falls through.
fn preferred_model(
    reference: &EngineModelRef,
    ctx: &ModelResolveCtx,
    models: &[EngineModelRef],
) -> Option<DefaultResolution> {
    if !is_platform(&reference.provider_id, ctx.platform_provider_id.as_ref()) {
        return None;
    }
    let pick = ctx.catalog.as_ref()?.platform_models.iter().find(|model| model.id == reference.model_id)?;
    if !ctx.logged_in || !has_provider(models, &reference.provider_id) {
        return None;
    }
    if !ctx.account_usable {
        return (ctx.account_verified == Some(false)).then_some(DefaultResolution::Wait);
    }
    Some(platform_model(&reference.provider_id, pick))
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
        Some(model)
            if (is_byok_engine_id(model.provider_id.as_str()) || ctx.local_custom_models.contains(model))
                && !models.contains(model) =>
        {
            Some(PreflightBlockReason::ByokNotRegistered)
        }
        Some(_) => None,
        None if !ctx.logged_in && !ctx.has_configured_byok => Some(PreflightBlockReason::NothingUsable),
        None => None,
    }
}

/// The source a registered engine model belongs to: the platform provider, one of the user's
/// custom endpoints, an injected BYOK direct node, or another custom endpoint. Same rule the
/// picker rows use. A known custom endpoint wins over the `-byok` suffix rule.
pub fn model_source(
    provider_id: &ProviderId,
    platform: Option<&ProviderId>,
    custom: Option<&CustomProvidersV1>,
) -> ModelSource {
    if is_platform(provider_id, platform) {
        ModelSource::Platform
    } else if custom.is_some_and(|custom| custom.contains(provider_id)) {
        ModelSource::Custom
    } else if is_byok_engine_id(provider_id.as_str()) {
        ModelSource::Byok
    } else {
        ModelSource::Custom
    }
}

/// Whether what runs with `model` uses the quota of the platform. Without one the engine chooses, which takes one of
/// the platform for whoever is signed in.
pub fn uses_platform_quota(model: Option<&EngineModelRef>, is_signed_in: bool) -> bool {
    is_signed_in && model.is_none_or(|model| Payer::of(&model.provider_id) == Payer::Platform)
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
    custom: Option<&CustomProvidersV1>,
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
            source: model_source(&model.provider_id, platform, custom),
            provider_id: model.provider_id.clone(),
            model_id: model.model_id.clone(),
        }),
        DefaultResolution::Wait => Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady)),
        DefaultResolution::None => Err(SendBlockReason::NoModel),
    }
}

/// The reasoning variants of a model, in catalog order: platform models from the platform catalog,
/// BYOK direct nodes from the BYOK catalog, none for custom endpoints.
pub fn model_variants(reference: &EngineModelRef, ctx: &ModelResolveCtx) -> Vec<ReasoningVariantId> {
    let catalog = ctx.catalog.as_ref();
    if is_platform(&reference.provider_id, ctx.platform_provider_id.as_ref()) {
        return catalog
            .and_then(|catalog| catalog.platform_models.iter().find(|model| model.id == reference.model_id))
            .map(|model| model.variants.clone())
            .unwrap_or_default();
    }
    if ctx.custom_providers.as_ref().is_some_and(|custom| custom.contains(&reference.provider_id)) {
        return Vec::new();
    }
    direct_variants(catalog, reference)
}

/// The picker facts of a model: catalog traits for platform and BYOK models, the user's image
/// declaration for custom endpoints.
pub fn model_traits(
    source: ModelSource,
    reference: &EngineModelRef,
    index: &ModelTraitsIndex,
    custom: Option<&CustomProvidersV1>,
) -> Option<ModelTraits> {
    match source {
        ModelSource::Platform => index.platform.get(&reference.model_id).cloned(),
        ModelSource::Byok => {
            let display = reference.provider_id.as_str().strip_suffix(BYOK_ENGINE_SUFFIX)?;
            let display = ProviderId::new(display).ok()?;
            index.byok.get(&(display, reference.model_id.clone())).cloned()
        }
        ModelSource::Custom => {
            let model = custom?.get(&reference.provider_id)?.model(&reference.model_id)?;
            Some(ModelTraits { image_input: model.image_input, ..ModelTraits::default() })
        }
    }
}

/// The models the picker offers, in display order: platform catalog models, then the models of
/// local-keyed BYOK providers (kept even when the engine has not registered them, #595), then the
/// models of usable custom endpoints, then the other registered models (BYOK direct nodes, custom
/// endpoints). `unavailable` is the selection verdict of [`selection_verdict`]; a registered
/// platform model absent from the catalog is not offered, so the picker never surfaces an unpriced
/// paid source, and a registered model of a disabled, keyless or removed endpoint is not offered.
pub fn model_choices(ctx: &ModelResolveCtx, traits: &ModelTraitsIndex) -> Vec<ModelChoice> {
    let platform = ctx.platform_provider_id.as_ref();
    let custom = ctx.custom_providers.as_ref();
    let mut choices: Vec<ModelChoice> = Vec::new();
    let mut push = |source: ModelSource, reference: EngineModelRef, name: Option<&str>| {
        if choices.iter().any(|choice| choice.key.engine_ref() == reference) {
            return;
        }
        let (name, supplier) = name.map_or_else(|| own_names(source, &reference, ctx), |name| (name.to_owned(), None));
        let unavailable = selection_verdict(&reference, ctx).err();
        let traits = model_traits(source, &reference, traits, custom);
        let key = ModelKey { source, provider_id: reference.provider_id, model_id: reference.model_id };
        choices.push(ModelChoice { key, name, supplier, selectable: unavailable.is_none(), unavailable, traits });
    };
    if let (Some(platform), Some(catalog)) = (platform, ctx.catalog.as_ref()) {
        for model in &catalog.platform_models {
            let reference = EngineModelRef { provider_id: platform.clone(), model_id: model.id.clone() };
            push(ModelSource::Platform, reference, Some(&model.name));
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
                push(ModelSource::Byok, reference, None);
            }
        }
    }
    for entry in custom.into_iter().flat_map(CustomProvidersV1::usable) {
        for reference in entry.engine_refs() {
            push(ModelSource::Custom, reference, None);
        }
    }
    for model in registered(&ctx.engine_models) {
        if is_platform(&model.provider_id, platform) || custom_verdict(model, ctx) == Some(false) {
            continue;
        }
        push(model_source(&model.provider_id, platform, custom), model.clone(), None);
    }
    choices
}
