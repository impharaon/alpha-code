//! Unit tests of the models domain. `resolve` ports `model-default-core.test.ts` case by case.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod catalog_wire;
mod custom_providers;
mod recovery;
mod resolve;
mod service;
mod variants;

use std::collections::BTreeMap;

use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};

use crate::resolve::{ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog};

pub(crate) const PLATFORM: &str = "codepuppy";

pub(crate) fn pid(value: &str) -> ProviderId {
    ProviderId::new(value).unwrap()
}

pub(crate) fn mid(value: &str) -> ModelId {
    ModelId::new(value).unwrap()
}

pub(crate) fn var(value: &str) -> ReasoningVariantId {
    ReasoningVariantId::new(value).unwrap()
}

pub(crate) fn mref(provider: &str, model: &str) -> EngineModelRef {
    EngineModelRef { provider_id: pid(provider), model_id: mid(model) }
}

fn platform_model(id: &str, name: &str, variants: &[&str]) -> CatalogModel {
    CatalogModel { id: mid(id), name: name.to_owned(), variants: variants.iter().map(|v| var(v)).collect() }
}

/// `CATALOG` of the TS suite: three platform models, one BYOK provider with variant metadata.
pub(crate) fn catalog() -> ModelCatalog {
    ModelCatalog {
        default_platform_model: Some(mid("deepseek-v4-flash")),
        platform_models: vec![
            platform_model("claude-fable-5", "Claude Fable 5", &["高"]),
            platform_model("claude-sonnet-5", "Claude Sonnet 5", &["低", "中", "高"]),
            platform_model("deepseek-v4-flash", "DeepSeek V4 Flash", &[]),
        ],
        byok_providers: vec![ByokCatalogProvider {
            id: pid("zhipuai"),
            model_meta: BTreeMap::from([(mid("glm-4.5-air"), ByokModelMeta { variants: vec![var("开"), var("关")] })]),
        }],
    }
}

pub(crate) fn engine_with_proxy() -> Vec<EngineModelRef> {
    vec![mref(PLATFORM, "claude-sonnet-5"), mref(PLATFORM, "claude-fable-5"), mref(PLATFORM, "deepseek-v4-flash")]
}

pub(crate) fn engine_with_ds() -> Vec<EngineModelRef> {
    vec![mref("deepseek", "deepseek-chat")]
}
