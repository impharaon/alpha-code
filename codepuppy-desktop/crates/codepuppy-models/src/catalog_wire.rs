//! Wire decoders of the two model catalogs and their projection onto the resolution inputs.
//!
//! - `ModelCatalogV4` (`GET /v1/models`, the only platform generation the desktop decodes, #1896)
//!   is a Postel read: fields a newer platform adds are ignored, while the generation, the
//!   semantic discriminators (`object`, `min_plan`) and every declared field's bounds are still
//!   checked. Variant reasoning objects are cut down to the reasoning scalars.
//! - `ByokCatalogV2` (bundled bootstrap and `GET /v1/byok-catalog`) is strict-closed: its variants
//!   reach the engine request, so any unknown key anywhere refuses the whole document.
//!
//! Pricing (`pricing_multiplier`, `pricing_basis_model_id`) is decoded into [`PricingDisplay`] and
//! nowhere else: [`assemble_model_catalog`] never reads it, so a price can change neither the
//! automatic default nor the executable target (#679). The platform default model is a separate
//! input, never the pricing basis.
//!
//! The catalog never says where a key goes. Endpoints, key slots and protocols of direct providers
//! come only from the built-in [`BYOK_ADAPTERS`] table; a catalog provider without an adapter is
//! not projected (`byok-adapters.ts`).

use std::collections::BTreeMap;

use codepuppy_contracts::models::{ModelId, ProviderId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::error::Category;

use crate::resolve::{ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog};
use crate::variants::{ReasoningVariant, VariantError, VariantRead, VariantTable, decode_variants, variant_ids};

/// The platform catalog generation the desktop decodes.
pub const MODEL_CATALOG_SCHEMA_VERSION: u64 = 4;
/// The BYOK catalog generation the desktop decodes.
pub const BYOK_CATALOG_SCHEMA_VERSION: u64 = 2;

const MAX_PLATFORM_MODELS: usize = 512;
const MAX_BYOK_PROVIDERS: usize = 64;
const MAX_BYOK_MODELS: usize = 256;
const MAX_MODEL_ID_CHARS: usize = 256;
const MAX_NAME_CHARS: usize = 128;
const MAX_SLUG_CHARS: usize = 64;
/// `Number.MAX_SAFE_INTEGER`, the schemas' bound on token counts.
const MAX_TOKENS: u64 = 9_007_199_254_740_991;
/// A pricing multiplier above this many tenths is not a believable price.
const MAX_MULTIPLIER_TENTHS: f64 = 1_000_000.0;

/// Why a catalog document was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogWireError {
    #[error("the catalog is not well-formed JSON: {0}")]
    Syntax(String),
    #[error("catalog generation {found} is not the expected {expected}")]
    SchemaVersion { expected: u64, found: String },
    #[error("the catalog does not have the expected shape: {0}")]
    Shape(String),
    #[error("catalog field `{field}` is invalid: {reason}")]
    Invalid { field: String, reason: &'static str },
    #[error("model `{model}` has a pricing multiplier that is not on the 0.1 grid")]
    UntrustedPricing { model: String },
    #[error(transparent)]
    Variant(#[from] VariantError),
}

fn invalid(field: impl Into<String>, reason: &'static str) -> CatalogWireError {
    CatalogWireError::Invalid { field: field.into(), reason }
}

/// Token limits of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModelLimits {
    pub context_window: u64,
    pub max_output_tokens: u64,
}

/// What a platform model can do (`capabilities`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ModelCapabilities {
    pub reasoning: bool,
    pub image_input: bool,
    pub tool_call: bool,
    pub web_search: bool,
}

/// An input a model accepts. The catalogs only declare images; text is always accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Modality {
    Text,
    Image,
}

/// The least plan a platform model needs. Shown only: whether the account can use the platform is
/// the account domain's fact, not this field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MinPlan {
    Free,
    Member,
}

/// One platform model, without any price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformModelV4 {
    pub id: ModelId,
    /// The upstream vendor slug (`provider`), not an engine provider id.
    pub vendor: String,
    pub min_plan: MinPlan,
    pub limits: ModelLimits,
    pub capabilities: ModelCapabilities,
    pub display_name: String,
    pub brand: String,
    /// The reasoning badge (`display.reasoning`).
    pub reasoning_badge: bool,
    pub web_badge: bool,
    pub variants: Vec<ReasoningVariant>,
}

/// A price multiplier in tenths (`4.4` is `44`); the platform publishes them on the 0.1 grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PricingMultiplier {
    pub input_tenths: u32,
    pub output_tenths: u32,
}

impl PricingMultiplier {
    /// What goes in and what comes out, as they are written: with one place behind the point.
    pub fn figures(self) -> [String; 2] {
        [self.input_tenths, self.output_tenths].map(|tenths| format!("{}.{}", tenths / 10, tenths % 10))
    }
}

/// Pricing display metadata. No resolution predicate reads it (#679).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricingDisplay {
    pub basis_model_id: ModelId,
    pub multipliers: BTreeMap<ModelId, PricingMultiplier>,
}

/// A decoded `ModelCatalogV4`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformCatalogV4 {
    pub edition: String,
    pub models: Vec<PlatformModelV4>,
    pub pricing: PricingDisplay,
}

/// One model of a BYOK catalog provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokModelV2 {
    pub id: ModelId,
    pub name: String,
    pub reasoning: bool,
    pub variants: Vec<ReasoningVariant>,
    pub image_input: bool,
    pub limits: ModelLimits,
}

/// One provider of a BYOK catalog, keyed by its display id (the engine id is `<id>-byok`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokCatalogEntryV2 {
    pub id: ProviderId,
    pub name: String,
    pub brand: String,
    pub preset: bool,
    pub models: Vec<ByokModelV2>,
}

/// A decoded `ByokCatalogV2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokCatalogV2 {
    pub catalog_version: u64,
    pub published_at: String,
    pub providers: Vec<ByokCatalogEntryV2>,
}

/// The request protocol of a provider endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProviderProtocol {
    OpenAiCompatible,
    AnthropicCompatible,
}

impl ProviderProtocol {
    /// Wire name (`compat`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "openai",
            Self::AnthropicCompatible => "anthropic",
        }
    }
}

/// Where the key of a direct provider goes: the only source of endpoint, key slot and protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByokAdapter {
    pub id: &'static str,
    pub protocol: ProviderProtocol,
    pub base_url: &'static str,
    /// Name of the key slot in the BYOK key table.
    pub key_env: &'static str,
}

/// The built-in adapter table (`byok-adapters.ts`). Adding a provider is a release.
pub const BYOK_ADAPTERS: [ByokAdapter; 5] = [
    ByokAdapter {
        id: "deepseek",
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: "https://api.deepseek.com/v1",
        key_env: "DEEPSEEK_API_KEY",
    },
    ByokAdapter {
        id: "zhipuai",
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        key_env: "ZHIPU_API_KEY",
    },
    ByokAdapter {
        id: "minimax",
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: "https://api.minimaxi.com/v1",
        key_env: "MINIMAX_API_KEY",
    },
    ByokAdapter {
        id: "alibaba",
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        key_env: "DASHSCOPE_API_KEY",
    },
    ByokAdapter {
        id: "moonshot",
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: "https://api.moonshot.cn/v1",
        key_env: "MOONSHOT_API_KEY",
    },
];

/// The adapter of a BYOK display id.
pub fn byok_adapter(id: &str) -> Option<&'static ByokAdapter> {
    BYOK_ADAPTERS.iter().find(|adapter| adapter.id == id)
}

/// Per-model facts the picker shows next to a model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelTraits {
    /// The vendor whose mark it has, as the catalog names it.
    pub brand: Option<String>,
    /// The reasoning badge.
    pub reasoning: bool,
    pub image_input: bool,
    /// `None` when the source declares no limits (custom endpoints).
    pub limits: Option<ModelLimits>,
}

impl ModelTraits {
    /// The inputs this model accepts.
    pub fn modalities(&self) -> Vec<Modality> {
        if self.image_input { vec![Modality::Text, Modality::Image] } else { vec![Modality::Text] }
    }
}

/// Picker facts of catalog models: platform models by model id, BYOK models by display provider id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelTraitsIndex {
    pub platform: BTreeMap<ModelId, ModelTraits>,
    pub byok: BTreeMap<(ProviderId, ModelId), ModelTraits>,
}

// ── wire shapes ─────────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct WireV4 {
    object: String,
    edition: String,
    pricing_basis_model_id: String,
    data: Vec<WireV4Model>,
}

#[derive(Deserialize)]
struct WireV4Model {
    id: String,
    object: String,
    provider: String,
    min_plan: String,
    pricing_multiplier: WireMultiplier,
    limits: WireLimits,
    capabilities: WireCapabilities,
    display: WireDisplay,
}

#[derive(Deserialize)]
struct WireMultiplier {
    input: f64,
    output: f64,
}

#[derive(Deserialize)]
struct WireLimits {
    context_window: u64,
    max_output_tokens: u64,
}

#[derive(Deserialize)]
struct WireCapabilities {
    reasoning: bool,
    image_input: bool,
    tool_call: bool,
    web_search: bool,
}

#[derive(Deserialize)]
struct WireDisplay {
    name: String,
    brand: String,
    reasoning: Option<bool>,
    web: Option<bool>,
    variants: Option<VariantTable>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedPlatform {
    fetched_at: String,
    edition: String,
    pricing_basis_model_id: String,
    models: Vec<AppliedModel>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedModel {
    id: String,
    provider: String,
    min_plan: &'static str,
    pricing: Option<AppliedPricing>,
    display: AppliedDisplay,
    limits: AppliedLimits,
    image_input: bool,
}

#[derive(Serialize)]
struct AppliedPricing {
    input: f64,
    output: f64,
}

#[derive(Serialize)]
struct AppliedDisplay {
    name: String,
    brand: String,
    reasoning: bool,
    web: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    variants: Option<VariantTable>,
}

#[derive(Serialize)]
struct AppliedLimits {
    context: u64,
    output: u64,
}

/// Only the generation, read before the shape so an older document is named as such.
#[derive(Deserialize)]
struct WireGeneration {
    schema_version: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireByok {
    #[serde(rename = "schema_version")]
    _schema_version: Value,
    catalog_version: u64,
    published_at: String,
    providers: Vec<WireByokProvider>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireByokProvider {
    id: String,
    name: String,
    brand: String,
    preset: bool,
    models: Vec<WireByokModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireByokModel {
    id: String,
    name: String,
    reasoning: Option<bool>,
    variants: Option<VariantTable>,
    image_input: bool,
    max_output_tokens: u64,
    context_window: u64,
}

// ── field checks ────────────────────────────────────────────────────────────────────────────

fn chars_within(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.chars().count())
}

fn bounded(field: &str, text: String, max: usize) -> Result<String, CatalogWireError> {
    if chars_within(&text, max) { Ok(text) } else { Err(invalid(field, "must be non-empty and within its length")) }
}

/// `^[a-z0-9][a-z0-9-]*$`, at most 64 characters.
fn slug(field: &str, text: String) -> Result<String, CatalogWireError> {
    let mut chars = text.chars();
    let lead = chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if lead && rest && chars_within(&text, MAX_SLUG_CHARS) {
        Ok(text)
    } else {
        Err(invalid(field, "must be a lowercase slug"))
    }
}

fn model_id(field: &str, text: String) -> Result<ModelId, CatalogWireError> {
    if !chars_within(&text, MAX_MODEL_ID_CHARS) {
        return Err(invalid(field, "must be 1 to 256 characters"));
    }
    ModelId::new(text).map_err(|_| invalid(field, "is not a model id"))
}

fn limits(field: &str, context_window: u64, max_output_tokens: u64) -> Result<ModelLimits, CatalogWireError> {
    let ok = |value: u64| (1..=MAX_TOKENS).contains(&value);
    if ok(context_window) && ok(max_output_tokens) {
        Ok(ModelLimits { context_window, max_output_tokens })
    } else {
        Err(invalid(field, "token limits must be positive safe integers"))
    }
}

fn tenths(model: &str, value: f64) -> Result<u32, CatalogWireError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(invalid(format!("{model}.pricing_multiplier"), "must be a positive number"));
    }
    let scaled = (value * 10.0).round();
    // Same test as `isTrustedPair`: the value survives rounding to one decimal unchanged.
    if scaled / 10.0 != value || scaled < 1.0 || scaled > MAX_MULTIPLIER_TENTHS {
        return Err(CatalogWireError::UntrustedPricing { model: model.to_owned() });
    }
    // A whole number from 1 to 1e6, so the conversion is exact.
    Ok(scaled as u32)
}

/// Reads `text` as `T` after checking its generation. The document is read straight from the text
/// (never through `serde_json::Value`) so variant tables keep their order.
fn read_document<T: DeserializeOwned>(text: &str, expected: u64) -> Result<T, CatalogWireError> {
    let classify = |error: serde_json::Error| match error.classify() {
        Category::Syntax | Category::Eof | Category::Io => CatalogWireError::Syntax(error.to_string()),
        Category::Data => CatalogWireError::Shape(error.to_string()),
    };
    let generation: WireGeneration = serde_json::from_str(text).map_err(classify)?;
    let found = generation.schema_version;
    if !found.as_ref().and_then(Value::as_f64).is_some_and(|version| version == expected as f64) {
        let found = found.map_or_else(|| String::from("missing"), |found| found.to_string());
        return Err(CatalogWireError::SchemaVersion { expected, found });
    }
    serde_json::from_str(text).map_err(classify)
}

/// `YYYY-MM-DDTHH:MM[:SS[.fraction]]Z` with a real calendar date.
fn is_utc_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = text.get(range)?;
        if part.bytes().all(|b| b.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let sep = |index: usize, byte: u8| bytes.get(index) == Some(&byte);
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute)) =
        (digits(0..4), digits(5..7), digits(8..10), digits(11..13), digits(14..16))
    else {
        return false;
    };
    if !(sep(4, b'-') && sep(7, b'-') && sep(10, b'T') && sep(13, b':')) || hour > 23 || minute > 59 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days {
        return false;
    }
    let rest = text.get(16..).unwrap_or_default();
    let rest = match rest.strip_prefix(':') {
        Some(seconds) => {
            let Some(second) = seconds.get(0..2).filter(|s| s.bytes().all(|b| b.is_ascii_digit())) else {
                return false;
            };
            if second.parse::<u32>().ok().is_none_or(|second| second > 59) {
                return false;
            }
            let after = seconds.get(2..).unwrap_or_default();
            match after.strip_prefix('.') {
                Some(fraction) => {
                    let digits_len = fraction.bytes().take_while(u8::is_ascii_digit).count();
                    if digits_len == 0 {
                        return false;
                    }
                    fraction.get(digits_len..).unwrap_or_default()
                }
                None => after,
            }
        }
        None => rest,
    };
    rest == "Z"
}

// ── decoders ────────────────────────────────────────────────────────────────────────────────

/// The platform's part of the catalog an engine reads as it starts (`CatalogSnapshot` of
/// `codepuppy-live-allowlist.ts`): `catalog` as it was fetched at `fetched_at`, an ISO time.
pub fn applied_platform_catalog(catalog: &PlatformCatalogV4, fetched_at: &str) -> impl Serialize {
    let model = |model: &PlatformModelV4| AppliedModel {
        id: model.id.as_str().to_owned(),
        provider: model.vendor.clone(),
        min_plan: match model.min_plan {
            MinPlan::Free => "free",
            MinPlan::Member => "member",
        },
        // The decoder has a multiplier for every model.
        pricing: catalog.pricing.multipliers.get(&model.id).map(|pair| AppliedPricing {
            input: f64::from(pair.input_tenths) / 10.0,
            output: f64::from(pair.output_tenths) / 10.0,
        }),
        display: AppliedDisplay {
            name: model.display_name.clone(),
            brand: model.brand.clone(),
            reasoning: model.reasoning_badge,
            web: model.web_badge,
            variants: (!model.variants.is_empty()).then(|| VariantTable::of(&model.variants)),
        },
        limits: AppliedLimits { context: model.limits.context_window, output: model.limits.max_output_tokens },
        image_input: model.capabilities.image_input,
    };
    AppliedPlatform {
        fetched_at: fetched_at.to_owned(),
        edition: catalog.edition.clone(),
        pricing_basis_model_id: catalog.pricing.basis_model_id.as_str().to_owned(),
        models: catalog.models.iter().map(model).collect(),
    }
}

/// Decodes a `ModelCatalogV4` response body (Postel read).
pub fn decode_model_catalog_v4(text: &str) -> Result<PlatformCatalogV4, CatalogWireError> {
    let wire: WireV4 = read_document(text, MODEL_CATALOG_SCHEMA_VERSION)?;
    if wire.object != "list" {
        return Err(invalid("object", "must be `list`"));
    }
    if wire.data.is_empty() || wire.data.len() > MAX_PLATFORM_MODELS {
        return Err(invalid("data", "must list 1 to 512 models"));
    }
    let edition = bounded("edition", wire.edition, MAX_SLUG_CHARS)?;
    let basis_model_id = model_id("pricing_basis_model_id", wire.pricing_basis_model_id)?;
    let mut models = Vec::with_capacity(wire.data.len());
    let mut multipliers = BTreeMap::new();
    for row in wire.data {
        let id = model_id("data.id", row.id)?;
        let field = |name: &str| format!("{}.{name}", id.as_str());
        if row.object != "model" {
            return Err(invalid(field("object"), "must be `model`"));
        }
        let min_plan = match row.min_plan.as_str() {
            "free" => MinPlan::Free,
            "member" => MinPlan::Member,
            _ => return Err(invalid(field("min_plan"), "must be `free` or `member`")),
        };
        let multiplier = PricingMultiplier {
            input_tenths: tenths(id.as_str(), row.pricing_multiplier.input)?,
            output_tenths: tenths(id.as_str(), row.pricing_multiplier.output)?,
        };
        let variants = match &row.display.variants {
            Some(raw) => decode_variants(raw, VariantRead::Postel)?,
            None => Vec::new(),
        };
        models.push(PlatformModelV4 {
            vendor: slug(&field("provider"), row.provider)?,
            min_plan,
            limits: limits(&field("limits"), row.limits.context_window, row.limits.max_output_tokens)?,
            capabilities: ModelCapabilities {
                reasoning: row.capabilities.reasoning,
                image_input: row.capabilities.image_input,
                tool_call: row.capabilities.tool_call,
                web_search: row.capabilities.web_search,
            },
            display_name: bounded(&field("display.name"), row.display.name, MAX_NAME_CHARS)?,
            brand: slug(&field("display.brand"), row.display.brand)?,
            reasoning_badge: row.display.reasoning.unwrap_or(false),
            web_badge: row.display.web.unwrap_or(false),
            variants,
            id: id.clone(),
        });
        multipliers.insert(id, multiplier);
    }
    Ok(PlatformCatalogV4 { edition, models, pricing: PricingDisplay { basis_model_id, multipliers } })
}

/// Decodes a `ByokCatalogV2` document (strict-closed: any unknown key refuses it).
pub fn decode_byok_catalog_v2(text: &str) -> Result<ByokCatalogV2, CatalogWireError> {
    let wire: WireByok = read_document(text, BYOK_CATALOG_SCHEMA_VERSION)?;
    if wire.catalog_version == 0 || wire.catalog_version > MAX_TOKENS {
        return Err(invalid("catalog_version", "must be a positive safe integer"));
    }
    if !is_utc_timestamp(&wire.published_at) {
        return Err(invalid("published_at", "must be a UTC timestamp"));
    }
    if wire.providers.len() > MAX_BYOK_PROVIDERS {
        return Err(invalid("providers", "must list at most 64 providers"));
    }
    let mut providers = Vec::with_capacity(wire.providers.len());
    for provider in wire.providers {
        if !chars_within(&provider.id, MAX_SLUG_CHARS) {
            return Err(invalid("providers.id", "must be 1 to 64 characters"));
        }
        let id = ProviderId::new(provider.id).map_err(|_| invalid("providers.id", "is not a provider id"))?;
        let field = |name: &str| format!("{}.{name}", id.as_str());
        if provider.models.is_empty() || provider.models.len() > MAX_BYOK_MODELS {
            return Err(invalid(field("models"), "must list 1 to 256 models"));
        }
        let mut models = Vec::with_capacity(provider.models.len());
        for model in provider.models {
            let id_of_model = model_id(&field("models.id"), model.id)?;
            let variants = match &model.variants {
                Some(raw) => decode_variants(raw, VariantRead::Strict)?,
                None => Vec::new(),
            };
            models.push(ByokModelV2 {
                name: bounded(&field("models.name"), model.name, MAX_NAME_CHARS)?,
                reasoning: model.reasoning.unwrap_or(false),
                variants,
                image_input: model.image_input,
                limits: limits(&field("models.limits"), model.context_window, model.max_output_tokens)?,
                id: id_of_model,
            });
        }
        providers.push(ByokCatalogEntryV2 {
            name: bounded(&field("name"), provider.name, MAX_NAME_CHARS)?,
            brand: slug(&field("brand"), provider.brand)?,
            preset: provider.preset,
            models,
            id,
        });
    }
    Ok(ByokCatalogV2 { catalog_version: wire.catalog_version, published_at: wire.published_at, providers })
}

/// The list of direct providers this build comes with, for the time before a newer one was fetched.
pub fn packaged_byok_catalog() -> Option<ByokCatalogV2> {
    decode_byok_catalog_v2(include_str!("../assets/byok-catalog.json")).ok().map(ByokCatalogV2::with_adapters_only)
}

impl PlatformCatalogV4 {
    /// The model that is called `id`.
    pub fn model(&self, id: &str) -> Option<&PlatformModelV4> {
        self.models.iter().find(|model| model.id.as_str() == id)
    }

    /// What the model is called the others are priced by. It need not be one of the list.
    pub fn price_basis(&self) -> &str {
        let id = self.pricing.basis_model_id.as_str();
        self.model(id).map_or(id, |model| &model.display_name)
    }
}

impl ByokCatalogEntryV2 {
    /// The model that is called `id`.
    pub fn model(&self, id: &str) -> Option<&ByokModelV2> {
        self.models.iter().find(|model| model.id.as_str() == id)
    }

    /// The one a test of the provider asks.
    pub fn tested(&self) -> Option<&ModelId> {
        self.models.first().map(|model| &model.id)
    }
}

impl ByokCatalogV2 {
    /// The provider that is called `id`.
    pub fn provider(&self, id: &str) -> Option<&ByokCatalogEntryV2> {
        self.providers.iter().find(|provider| provider.id.as_str() == id)
    }

    /// Without the providers this build has no adapter for: no key of theirs could go anywhere.
    fn with_adapters_only(mut self) -> Self {
        self.providers.retain(|provider| byok_adapter(provider.id.as_str()).is_some());
        self
    }

    /// This list as it is taken in the place of `current`; `None` when it is not newer than that one.
    pub fn in_place_of(self, current: Option<&Self>) -> Option<Self> {
        let is_newer = current.is_none_or(|current| self.catalog_version > current.catalog_version);
        is_newer.then(|| self.with_adapters_only())
    }
}

// ── projection onto the resolution inputs ───────────────────────────────────────────────────

/// BYOK catalog providers that have a built-in adapter, with their per-model variant names.
pub fn project_byok_providers(catalog: &ByokCatalogV2) -> Vec<ByokCatalogProvider> {
    catalog
        .providers
        .iter()
        .filter(|provider| byok_adapter(provider.id.as_str()).is_some())
        .map(|provider| ByokCatalogProvider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            model_meta: provider
                .models
                .iter()
                .map(|model| {
                    let name = (model.name != model.id.as_str()).then(|| model.name.clone());
                    (model.id.clone(), ByokModelMeta { name, variants: variant_ids(&model.variants) })
                })
                .collect(),
        })
        .collect()
}

/// The catalog the resolution chain reads. `default_platform_model` is the bundled default
/// (`defaultPlatformModel`); the pricing basis is never used for it.
pub fn assemble_model_catalog(
    default_platform_model: Option<ModelId>,
    platform: Option<&PlatformCatalogV4>,
    byok: Option<&ByokCatalogV2>,
) -> ModelCatalog {
    ModelCatalog {
        default_platform_model,
        platform_models: platform
            .map(|platform| {
                platform
                    .models
                    .iter()
                    .map(|model| CatalogModel {
                        id: model.id.clone(),
                        name: model.display_name.clone(),
                        variants: variant_ids(&model.variants),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        byok_providers: byok.map(project_byok_providers).unwrap_or_default(),
    }
}

/// Picker facts of the catalog models, under the same adapter filter as the projection.
pub fn model_traits_index(platform: Option<&PlatformCatalogV4>, byok: Option<&ByokCatalogV2>) -> ModelTraitsIndex {
    let mut index = ModelTraitsIndex::default();
    for model in platform.map(|platform| platform.models.as_slice()).unwrap_or_default() {
        let traits = ModelTraits {
            brand: Some(model.brand.clone()),
            reasoning: model.reasoning_badge,
            image_input: model.capabilities.image_input,
            limits: Some(model.limits),
        };
        index.platform.insert(model.id.clone(), traits);
    }
    let providers = byok.map(|byok| byok.providers.as_slice()).unwrap_or_default();
    for provider in providers.iter().filter(|provider| byok_adapter(provider.id.as_str()).is_some()) {
        for model in &provider.models {
            let traits = ModelTraits {
                brand: Some(provider.brand.clone()),
                reasoning: model.reasoning,
                image_input: model.image_input,
                limits: Some(model.limits),
            };
            index.byok.insert((provider.id.clone(), model.id.clone()), traits);
        }
    }
    index
}
