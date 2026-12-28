//! Unit tests of the models domain. `resolve` ports `model-default-core.test.ts` case by case.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod catalog_wire;
mod custom_providers;
mod payer;
mod recovery;
mod resolve;
mod service;
mod variants;

use std::collections::BTreeMap;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{EngineModelRef, ModelId, ModelKey, ProviderId, ReasoningVariantId};

use crate::resolve::{ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog};
use crate::{ChatChoice, Command, DomainError, ModelsService, RegistrationSource, Snapshot};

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
            name: String::from("智谱 GLM"),
            model_meta: BTreeMap::from([(
                mid("glm-4.5-air"),
                ByokModelMeta { name: None, variants: vec![var("开"), var("关")] },
            )]),
        }],
    }
}

pub(crate) fn engine_with_proxy() -> Vec<EngineModelRef> {
    vec![mref(PLATFORM, "claude-sonnet-5"), mref(PLATFORM, "claude-fable-5"), mref(PLATFORM, "deepseek-v4-flash")]
}

pub(crate) fn engine_with_ds() -> Vec<EngineModelRef> {
    vec![mref("deepseek", "deepseek-chat")]
}

/// The models domain with one chat over it, as the host has them: the chat keeps what was picked in it and
/// is resolved anew after every fact.
pub(crate) struct Chat {
    pub models: ModelsService,
    pub choice: ChatChoice,
    seen: Snapshot,
}

impl Chat {
    pub fn new(source: Box<dyn RegistrationSource>, epoch: AccountEpoch) -> Self {
        let models = ModelsService::new(source, epoch);
        Self { seen: models.snapshot().clone(), choice: ChatChoice::default(), models }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.seen
    }

    fn resolve(&mut self) -> &Snapshot {
        self.seen = self.models.snapshot_for(&self.choice);
        &self.seen
    }

    pub fn refresh(&mut self) -> Result<&Snapshot, DomainError> {
        let read = self.models.refresh().map(|_| ());
        let seen = self.resolve();
        read.map(|()| seen)
    }

    pub fn apply(&mut self, command: Command) -> Result<&Snapshot, DomainError> {
        self.models.apply(command)?;
        Ok(self.resolve())
    }

    /// The user picks `model` for the chat. A variant asked for before stays only if the model lists it.
    pub fn pick(&mut self, model: ModelKey) -> &Snapshot {
        self.choice.explicit = Some(model);
        self.choice.variant = self.models.snapshot_for(&self.choice).variant;
        self.resolve()
    }

    pub fn ask_variant(&mut self, variant: &str) -> &Snapshot {
        self.choice.variant = Some(var(variant));
        self.resolve()
    }
}
