//! Reasoning variants of a model: what a variant may carry into the engine request and which
//! variant a send uses.
//!
//! A catalog variant names a reasoning level (`低`, `高`, …) and carries options that reach the
//! provider request: `reasoningEffort` and the `reasoning` / `thinking` sub-objects. The producer
//! schemas leave those sub-objects open, so an unknown key there could smuggle routing or
//! credential fields (`apiKey`, `baseURL`, `headers`) into the request. Only the nine reasoning
//! scalars of [`VARIANT_REASONING_SCALARS`] (`contract-tiers.ts`) are ever kept. The strict
//! decoder (`ByokCatalogV2`) refuses anything else; the Postel read (`ModelCatalogV4`) drops it.
//!
//! The active variant follows the composer (`buildPromptRequest`): a requested variant is sent
//! only when the model lists it; otherwise no variant is sent and the model's own default runs.

use std::collections::BTreeMap;
use std::fmt;

use codepuppy_contracts::models::ReasoningVariantId;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde::ser::{Serialize, Serializer};
use serde_json::{Map, Value};

/// The JSON type a reasoning scalar must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReasoningScalarKind {
    /// A string of 1 to 32 characters.
    Text,
    Flag,
    /// An integer from 0 to 10 000 000.
    Count,
}

/// The only keys kept inside a variant's `reasoning` / `thinking` object, with their types.
/// Real catalogs use `thinking.type` and `reasoning.effort`; the rest are the documented
/// reasoning controls of the providers the catalogs name.
pub const VARIANT_REASONING_SCALARS: [(&str, ReasoningScalarKind); 9] = [
    ("type", ReasoningScalarKind::Text),
    ("effort", ReasoningScalarKind::Text),
    ("summary", ReasoningScalarKind::Text),
    ("enabled", ReasoningScalarKind::Flag),
    ("exclude", ReasoningScalarKind::Flag),
    ("budgetTokens", ReasoningScalarKind::Count),
    ("budget_tokens", ReasoningScalarKind::Count),
    ("maxTokens", ReasoningScalarKind::Count),
    ("max_tokens", ReasoningScalarKind::Count),
];

/// The variant sub-objects closed to [`VARIANT_REASONING_SCALARS`].
pub const VARIANT_REASONING_OBJECTS: [&str; 2] = ["reasoning", "thinking"];

const EFFORT_KEY: &str = "reasoningEffort";
const MAX_TEXT_CHARS: usize = 32;
const MAX_COUNT: u64 = 10_000_000;

/// A kept reasoning control value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReasoningScalar {
    Text(String),
    Flag(bool),
    Count(u64),
}

/// A `reasoning` / `thinking` object. Its keys come from [`VARIANT_REASONING_SCALARS`] only; an
/// empty object is the same as an absent one.
pub type ReasoningObject = BTreeMap<&'static str, ReasoningScalar>;

/// What a variant carries into the provider request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantOptions {
    pub reasoning_effort: Option<String>,
    pub reasoning: ReasoningObject,
    pub thinking: ReasoningObject,
}

/// One named reasoning variant of a model, in catalog order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasoningVariant {
    pub id: ReasoningVariantId,
    pub options: VariantOptions,
}

/// How unknown or mistyped variant content is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariantRead {
    /// Strict-closed contract: anything outside the allowlist refuses the document.
    Strict,
    /// Postel read: anything outside the allowlist is dropped. Declared fields keep their bounds.
    Postel,
}

/// A catalog `variants` object with its entries in document order. Order matters: it is the order
/// the picker shows and the engine's title call takes the first level. (`serde_json::Map` would
/// sort the names.) A name given twice is refused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariantTable(pub Vec<(String, Value)>);

impl<'de> Deserialize<'de> for VariantTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = VariantTable;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a variants object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<VariantTable, A::Error> {
                let mut entries: Vec<(String, Value)> = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, Value>()? {
                    if entries.iter().any(|(seen, _)| *seen == name) {
                        return Err(serde::de::Error::custom(format!("variant `{name}` is given twice")));
                    }
                    entries.push((name, value));
                }
                Ok(VariantTable(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

impl VariantTable {
    /// The table `variants` are decoded from: with what was kept of them, in their order.
    pub fn of(variants: &[ReasoningVariant]) -> Self {
        Self(
            variants.iter().map(|variant| (variant.id.as_str().to_owned(), options_object(&variant.options))).collect(),
        )
    }
}

impl Serialize for VariantTable {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(name, options)| (name, options)))
    }
}

/// `options` as a catalog writes them.
fn options_object(options: &VariantOptions) -> Value {
    let object = |kept: &ReasoningObject| -> Value {
        let value = |scalar: &ReasoningScalar| match scalar {
            ReasoningScalar::Text(text) => Value::from(text.as_str()),
            ReasoningScalar::Flag(flag) => Value::from(*flag),
            ReasoningScalar::Count(count) => Value::from(*count),
        };
        kept.iter().map(|(key, scalar)| ((*key).to_owned(), value(scalar))).collect::<Map<_, _>>().into()
    };
    let mut written = Map::new();
    if let Some(effort) = &options.reasoning_effort {
        written.insert(EFFORT_KEY.to_owned(), Value::from(effort.as_str()));
    }
    for (name, kept) in VARIANT_REASONING_OBJECTS.into_iter().zip([&options.reasoning, &options.thinking]) {
        if !kept.is_empty() {
            written.insert(name.to_owned(), object(kept));
        }
    }
    written.into()
}

/// Why a variant table is not acceptable.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VariantError {
    #[error("variant name `{0}` is not 1 to 32 characters")]
    Name(String),
    #[error("variant `{0}` is not an object")]
    NotObject(String),
    #[error("variant `{variant}` has `{key}`, which is not a reasoning control")]
    UnknownKey { variant: String, key: String },
    #[error("variant `{variant}` has `{key}` of the wrong type or out of range")]
    BadValue { variant: String, key: String },
}

fn text_in_bounds(text: &str) -> bool {
    let chars = text.chars().count();
    (1..=MAX_TEXT_CHARS).contains(&chars)
}

fn scalar_kind(key: &str) -> Option<(&'static str, ReasoningScalarKind)> {
    VARIANT_REASONING_SCALARS.iter().copied().find(|(allowed, _)| *allowed == key)
}

fn scalar_of(kind: ReasoningScalarKind, value: &Value) -> Option<ReasoningScalar> {
    match (kind, value) {
        (ReasoningScalarKind::Text, Value::String(text)) if text_in_bounds(text) => {
            Some(ReasoningScalar::Text(text.clone()))
        }
        (ReasoningScalarKind::Flag, Value::Bool(flag)) => Some(ReasoningScalar::Flag(*flag)),
        (ReasoningScalarKind::Count, Value::Number(number)) => {
            number.as_u64().filter(|count| *count <= MAX_COUNT).map(ReasoningScalar::Count)
        }
        _ => None,
    }
}

/// Keeps the allowlisted reasoning scalars of one `reasoning` / `thinking` object.
fn reasoning_object(
    variant: &str,
    raw: &Map<String, Value>,
    read: VariantRead,
) -> Result<ReasoningObject, VariantError> {
    let mut kept = ReasoningObject::new();
    for (key, value) in raw {
        let scalar = scalar_kind(key).and_then(|(allowed, kind)| Some((allowed, scalar_of(kind, value)?)));
        match (scalar, read) {
            (Some((allowed, scalar)), _) => {
                kept.insert(allowed, scalar);
            }
            (None, VariantRead::Postel) => {}
            (None, VariantRead::Strict) => {
                let error = if scalar_kind(key).is_some() {
                    VariantError::BadValue { variant: variant.to_owned(), key: key.clone() }
                } else {
                    VariantError::UnknownKey { variant: variant.to_owned(), key: key.clone() }
                };
                return Err(error);
            }
        }
    }
    Ok(kept)
}

/// The options of one variant object. `reasoningEffort` and the two sub-objects are declared by
/// both contracts, so their own shape is checked in either read; other keys follow `read`.
pub fn variant_options(
    variant: &str,
    raw: &Map<String, Value>,
    read: VariantRead,
) -> Result<VariantOptions, VariantError> {
    let mut options = VariantOptions::default();
    let bad = |key: &str| VariantError::BadValue { variant: variant.to_owned(), key: key.to_owned() };
    for (key, value) in raw {
        match key.as_str() {
            EFFORT_KEY => match value {
                Value::String(effort) if text_in_bounds(effort) => options.reasoning_effort = Some(effort.clone()),
                _ => return Err(bad(key)),
            },
            "reasoning" | "thinking" => {
                let Value::Object(object) = value else { return Err(bad(key)) };
                let kept = reasoning_object(variant, object, read)?;
                if key == "reasoning" {
                    options.reasoning = kept;
                } else {
                    options.thinking = kept;
                }
            }
            _ if read == VariantRead::Strict => {
                return Err(VariantError::UnknownKey { variant: variant.to_owned(), key: key.clone() });
            }
            _ => {}
        }
    }
    Ok(options)
}

/// A catalog `variants` table, in document order.
pub fn decode_variants(raw: &VariantTable, read: VariantRead) -> Result<Vec<ReasoningVariant>, VariantError> {
    raw.0
        .iter()
        .map(|(name, value)| {
            if !text_in_bounds(name) {
                return Err(VariantError::Name(name.clone()));
            }
            let id = ReasoningVariantId::new(name.as_str()).map_err(|_| VariantError::Name(name.clone()))?;
            let Value::Object(object) = value else { return Err(VariantError::NotObject(name.clone())) };
            Ok(ReasoningVariant { id, options: variant_options(name, object, read)? })
        })
        .collect()
}

/// Postel sanitizer for one variant's options: only `reasoningEffort` and the allowlisted
/// reasoning scalars survive; an ill-formed declared field is dropped rather than kept.
pub fn sanitize_variant_options(raw: &Map<String, Value>) -> VariantOptions {
    let mut options = VariantOptions::default();
    if let Some(Value::String(effort)) = raw.get(EFFORT_KEY)
        && text_in_bounds(effort)
    {
        options.reasoning_effort = Some(effort.clone());
    }
    for name in VARIANT_REASONING_OBJECTS {
        let Some(Value::Object(object)) = raw.get(name) else { continue };
        let kept = reasoning_object(name, object, VariantRead::Postel).unwrap_or_default();
        if name == "reasoning" {
            options.reasoning = kept;
        } else {
            options.thinking = kept;
        }
    }
    options
}

/// The names of `variants`, in catalog order.
pub fn variant_ids(variants: &[ReasoningVariant]) -> Vec<ReasoningVariantId> {
    variants.iter().map(|variant| variant.id.clone()).collect()
}

/// The variant a send on a model with `available` variants uses: the requested one when the
/// model lists it, otherwise none (the model's default level).
pub fn resolve_active_variant(
    requested: Option<&ReasoningVariantId>,
    available: &[ReasoningVariantId],
) -> Option<ReasoningVariantId> {
    requested.filter(|variant| available.contains(variant)).cloned()
}
