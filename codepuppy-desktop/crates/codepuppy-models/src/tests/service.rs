//! The service merges inputs and publishes one snapshot (AC-04, AC-07): settings, picker and
//! preflight all read the same decision; a kept selection is explained, never revoked.

use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, ModelSource, PreflightBlockReason, ResolvedModel,
    SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;

use super::catalog_wire::{BYOK_PRODUCER, V4_PRODUCER, fixture_text};
use super::{Chat, PLATFORM, catalog, engine_with_ds, engine_with_proxy, mid, mref, pid, var};
use crate::KeptOffer;
use crate::catalog_wire::{ProviderProtocol, byok_adapter, decode_model_catalog_v4};
use crate::custom_providers::{CustomModelEntryV1, CustomProviderEntryV1, CustomProvidersV1};
use crate::recovery::ModelRecoveryAction;
use crate::refresh::{Event, FetchFailure, ListFailure};
use crate::resolve::send_verdict;
use crate::service::{AccountFacts, CatalogFacts, PlatformAccess, StoredModels};
use crate::{
    CatalogError, ChatChoice, ChoiceSource, Command, DomainError, EngineModelsSnapshot, ModelChoice, Ports,
    RegistrationSource, SavedDefault, SessionBinding, Snapshot,
};

/// Registration source whose recorded answer the test can change between reads.
#[derive(Clone)]
struct Recorded(Arc<Mutex<Result<EngineModelsSnapshot, CatalogError>>>);

impl Recorded {
    fn new(answer: Result<EngineModelsSnapshot, CatalogError>) -> Self {
        Self(Arc::new(Mutex::new(answer)))
    }

    fn set(&self, answer: Result<EngineModelsSnapshot, CatalogError>) {
        *self.0.lock().unwrap() = answer;
    }
}

impl RegistrationSource for Recorded {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.0.lock().unwrap().clone()
    }
}

fn facts(generation: u64, models: Vec<EngineModelRef>) -> EngineModelsSnapshot {
    EngineModelsSnapshot { generation: EngineGeneration::new(generation), facts: EngineModelFacts::Ready(models) }
}

fn account(epoch: u64, logged_in: bool, account_usable: bool, verified: bool) -> AccountFacts {
    AccountFacts { epoch: AccountEpoch::new(epoch), account: None, logged_in, account_usable, verified }
}

fn catalog_facts(configured: &[&str], local_keyed: &[&str]) -> CatalogFacts {
    CatalogFacts {
        platform_provider_id: Some(pid(PLATFORM)),
        catalog: Some(catalog()),
        configured_providers: configured.iter().map(|p| pid(p)).collect(),
        local_keyed_byok_providers: local_keyed.iter().map(|p| pid(p)).collect(),
        ..CatalogFacts::default()
    }
}

fn key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
    ModelKey { source, provider_id: pid(provider), model_id: mid(model) }
}

fn service(answer: Result<EngineModelsSnapshot, CatalogError>) -> (Chat, Recorded) {
    let source = Recorded::new(answer);
    (Chat::new(Box::new(source.clone()), AccountEpoch::new(1)), source)
}

fn default_id(snapshot: &Snapshot) -> Option<&str> {
    match &snapshot.default {
        DefaultResolution::Model(model) => Some(model.model_id.as_str()),
        DefaultResolution::Wait | DefaultResolution::None => None,
    }
}

#[test]
fn initial_snapshot_is_not_ready_rather_than_empty() {
    let snapshot = Snapshot::initial(AccountEpoch::new(1));
    assert_eq!(snapshot.engine.facts, EngineModelFacts::NotReady);
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
    assert_eq!(snapshot.default, DefaultResolution::Wait);
    assert_eq!(snapshot.preflight_recovery(), Some(ModelRecoveryAction::WaitForEngineFacts));
}

/// The models of an earlier run are offered at once. An engine that has none said so, and nobody waits for it any more.
#[test]
fn models_are_waited_for_until_there_are_some_or_an_engine_said_that_it_has_none() {
    let nothing = Snapshot::initial(AccountEpoch::new(1));
    assert!(nothing.is_loading());
    let kept = ModelChoice {
        key: key(ModelSource::Platform, PLATFORM, "deepseek-v4-flash"),
        name: String::from("DeepSeek V4 Flash"),
        supplier: None,
        selectable: true,
        unavailable: None,
        traits: None,
    };
    assert!(!Snapshot { choices: vec![kept], ..nothing.clone() }.is_loading());
    assert!(!Snapshot { engine: facts(1, Vec::new()), ..nothing }.is_loading());
}

#[test]
fn any_registration_source_serves_as_ports() {
    fn facts_of(ports: &dyn Ports) -> EngineModelFacts {
        ports.snapshot().unwrap().facts
    }
    let source = Recorded::new(Ok(facts(3, Vec::new())));
    assert_eq!(facts_of(&source), EngineModelFacts::Ready(Vec::new()));
}

#[test]
fn account_facts_pending_decide_nothing_account_dependent() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let snapshot = models.pick(key(ModelSource::Platform, PLATFORM, "claude-sonnet-5"));
    assert_eq!(snapshot.default, DefaultResolution::Wait);
    assert_eq!(snapshot.selected_invalid, None, "a platform selection is not suspended before the account is known");
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
    // A vanished custom provider does not depend on the account and is still reported.
    let snapshot = models.pick(key(ModelSource::Custom, "my-endpoint", "x"));
    assert_eq!(snapshot.selected_invalid, Some(SelectedInvalidReason::ProviderGone));
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
}

#[test]
fn ac07_account_waiting_keeps_platform_selection_and_waits_for_preference() {
    let (mut models, _) = service(Ok(facts(1, [engine_with_proxy(), engine_with_ds()].concat())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&["deepseek"], &[]))).unwrap();
    models.apply(Command::PreferenceChanged(Some(mref(PLATFORM, "claude-fable-5")))).unwrap();
    // Logged in, summary not fetched yet: the platform preference waits instead of defaulting to BYOK.
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, false))).unwrap();
    assert_eq!(snapshot.default, DefaultResolution::Wait);
    // The account value arrives usable: the preference applies.
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_eq!(default_id(snapshot), Some("claude-fable-5"));
    assert_eq!(snapshot.preflight, None);
    // An explicit platform selection under an unverified account is kept, not suspended.
    models.apply(Command::AccountFactsArrived(account(1, true, false, false))).unwrap();
    let snapshot = models.pick(key(ModelSource::Platform, PLATFORM, "claude-sonnet-5"));
    assert_eq!(snapshot.selected_invalid, None);
    // Once the value is verified as unusable, the selection stays and is explained.
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, true))).unwrap();
    assert_eq!(snapshot.selected, Some(key(ModelSource::Platform, PLATFORM, "claude-sonnet-5")));
    assert_eq!(snapshot.selected_invalid, Some(SelectedInvalidReason::NeedsCredit));
    assert_eq!(snapshot.selected_recovery(), Some(ModelRecoveryAction::ShowExistingBillingEntry));
}

/// An account nobody has read the balance of yet may be able to pay: the picker offers what a send
/// would take, until the balance is known to be negative and no plan is active. Which balance that
/// is, the host's account facts decide.
#[test]
fn a_platform_model_is_offered_until_the_account_is_known_to_be_unable_to_pay() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let sonnet = key(ModelSource::Platform, PLATFORM, "claude-sonnet-5");
    let offered = |snapshot: &Snapshot| {
        let choice = snapshot.choices.iter().find(|choice| choice.key == sonnet).unwrap();
        (choice.selectable, choice.unavailable)
    };
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, false))).unwrap();
    assert_eq!(offered(snapshot), (true, None));
    let snapshot = models.pick(sonnet.clone());
    assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&sonnet), None));
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, true))).unwrap();
    assert_eq!(offered(snapshot), (false, Some(SelectedInvalidReason::NeedsCredit)));
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    assert_eq!(offered(snapshot), (false, Some(SelectedInvalidReason::NeedsLogin)));
}

/// The picker rows, the kept selection and the send say the same while the account is on its way.
#[test]
fn ac07_a_pending_account_refuses_nothing_in_the_rows_the_selection_or_the_send() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let sonnet = key(ModelSource::Platform, PLATFORM, "claude-sonnet-5");
    let verdicts = |snapshot: &Snapshot| {
        let row = snapshot.choices.iter().find(|choice| choice.key == sonnet).unwrap().unavailable;
        (row, snapshot.selected_invalid, snapshot.send_block)
    };
    let waiting = Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
    // No facts of this epoch at all, then the start before the stored sign-in was read.
    assert_eq!(verdicts(models.pick(sonnet.clone())), (None, None, waiting));
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, false, false, false))).unwrap();
    assert_eq!(verdicts(snapshot), (None, None, waiting), "nobody is asked to sign in yet");
    // Signed in with a balance nobody read yet.
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, false))).unwrap();
    assert_eq!(verdicts(snapshot), (None, None, None));
    // Known: every reader names the same reason.
    for (signed_in, reason) in [(true, SelectedInvalidReason::NeedsCredit), (false, SelectedInvalidReason::NeedsLogin)]
    {
        let snapshot = models.apply(Command::AccountFactsArrived(account(1, signed_in, false, true))).unwrap();
        assert_eq!(verdicts(snapshot), (Some(reason), Some(reason), Some(SendBlockReason::Selected(reason))));
    }
}

#[test]
fn ac07_configured_byok_with_unready_engine_keeps_selection_and_reports_not_ready() {
    let (mut models, source) =
        service(Ok(EngineModelsSnapshot { generation: EngineGeneration::new(1), facts: EngineModelFacts::NotReady }));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &["deepseek-byok"]))).unwrap();
    let byok = key(ModelSource::Byok, "deepseek-byok", "deepseek-v4-flash");
    let snapshot = models.pick(byok.clone());
    assert_eq!(snapshot.selected_invalid, None);
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady), "#686: never a fabricated refusal");
    assert_eq!(snapshot.default, DefaultResolution::Wait);
    // The engine becomes ready without the node: selection survives (#595), sending is blocked.
    source.set(Ok(facts(1, engine_with_proxy())));
    let snapshot = models.refresh().unwrap();
    assert_eq!(snapshot.selected, Some(byok.clone()));
    assert_eq!(snapshot.selected_invalid, None);
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::ByokNotRegistered));
    assert_eq!(snapshot.preflight_recovery(), Some(ModelRecoveryAction::KeepSelectionExplainUnregistered));
    // The node registers: the send goes through.
    source.set(Ok(facts(2, vec![byok.engine_ref()])));
    assert_eq!(models.refresh().unwrap().preflight, None);
}

#[test]
fn ac07_catalog_refresh_invalidating_explicit_selection_keeps_and_explains_it() {
    let (mut models, source) = service(Ok(facts(1, engine_with_ds())));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&["deepseek"], &[]))).unwrap();
    let custom = key(ModelSource::Custom, "deepseek", "deepseek-chat");
    assert_eq!(models.pick(custom.clone()).selected_invalid, None);
    // A refreshed list without the provider: kept, explained.
    source.set(Ok(facts(2, engine_with_proxy())));
    let snapshot = models.refresh().unwrap();
    assert_eq!(snapshot.selected, Some(custom));
    assert_eq!(snapshot.selected_invalid, Some(SelectedInvalidReason::ProviderGone));
    assert_eq!(snapshot.selected_recovery(), Some(ModelRecoveryAction::KeepSelectionShowUnavailable));
}

#[test]
fn logged_out_without_keys_preflight_guides_login() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    assert_eq!(snapshot.default, DefaultResolution::None);
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NothingUsable));
    assert_eq!(snapshot.preflight_recovery(), Some(ModelRecoveryAction::GuideLoginOrByokSetup));
}

#[test]
fn preflight_judges_the_resolved_default_without_explicit_selection() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_eq!(default_id(snapshot), Some("deepseek-v4-flash"));
    assert_eq!(snapshot.preflight, None);
}

#[test]
fn account_epoch_bump_invalidates_account_facts_and_stale_epochs_are_refused() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_eq!(default_id(models.snapshot()), Some("deepseek-v4-flash"));
    let snapshot = models.apply(Command::AccountChanged(AccountEpoch::new(2))).unwrap();
    assert_eq!(snapshot.account_epoch, AccountEpoch::new(2));
    assert_eq!(snapshot.default, DefaultResolution::Wait, "the previous account's entitlement no longer counts");
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
    // A late receipt of the old account is dropped and changes nothing.
    let before = models.snapshot().clone();
    assert_eq!(
        models.apply(Command::AccountFactsArrived(account(1, true, true, true))),
        Err(DomainError::StaleAccountEpoch)
    );
    assert_eq!(models.apply(Command::AccountChanged(AccountEpoch::new(1))), Err(DomainError::StaleAccountEpoch));
    assert_eq!(models.snapshot(), &before);
    // Facts of a newer epoch advance the epoch themselves.
    let snapshot = models.apply(Command::AccountFactsArrived(account(3, false, false, true))).unwrap();
    assert_eq!(snapshot.account_epoch, AccountEpoch::new(3));
    assert_eq!(snapshot.default, DefaultResolution::None);
}

#[test]
fn stale_engine_generation_is_refused_without_change() {
    let (mut models, _) = service(Ok(facts(5, engine_with_proxy())));
    models.refresh().unwrap();
    let before = models.snapshot().clone();
    assert_eq!(models.apply(Command::EngineFactsArrived(facts(4, Vec::new()))), Err(DomainError::StaleGeneration));
    assert_eq!(models.snapshot(), &before);
    let snapshot = models.apply(Command::EngineFactsArrived(facts(6, engine_with_ds()))).unwrap();
    assert_eq!(snapshot.engine, facts(6, engine_with_ds()));
}

#[test]
fn catalog_failure_makes_facts_unknown_instead_of_empty() {
    let (mut models, source) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    source.set(Err(CatalogError::Unavailable));
    assert_eq!(models.refresh(), Err(DomainError::Catalog(CatalogError::Unavailable)));
    assert_eq!(models.snapshot().engine.facts, EngineModelFacts::NotReady);
    assert_eq!(models.snapshot().preflight, Some(PreflightBlockReason::NotReady));
}

#[test]
fn registration_source_can_be_swapped_at_runtime() {
    let (mut models, _) = service(Ok(facts(2, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    // A replay source of a newer generation replaces the live one.
    let replay = Recorded::new(Ok(facts(3, engine_with_ds())));
    let snapshot = models.models.replace_source(Box::new(replay)).unwrap();
    assert_eq!(snapshot.engine, facts(3, engine_with_ds()));
    // A source reporting an older generation is refused and leaves facts unknown, not stale.
    let older = Recorded::new(Ok(facts(1, engine_with_proxy())));
    assert_eq!(models.models.replace_source(Box::new(older)), Err(DomainError::StaleGeneration));
    assert_eq!(models.models.snapshot().engine.facts, EngineModelFacts::NotReady);
    assert_eq!(models.models.snapshot().preflight, Some(PreflightBlockReason::NotReady));
}

#[test]
fn choices_list_platform_then_local_keyed_byok_then_registered_models_with_selection_verdicts() {
    let registered = vec![
        mref(PLATFORM, "claude-sonnet-5"),
        mref(PLATFORM, "uncatalogued-paid"),
        mref("zhipuai-byok", "glm-4.5-air"),
        mref("openrouter-byok", "anthropic/claude"),
        mref("my-endpoint", "qwen-local"),
    ];
    let (mut models, _) = service(Ok(facts(1, registered)));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &["zhipuai-byok"]))).unwrap();
    let signed_out = models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap().clone();
    let listed: Vec<(ModelSource, &str, &str, bool)> = signed_out
        .choices
        .iter()
        .map(|c| (c.key.source, c.key.provider_id.as_str(), c.key.model_id.as_str(), c.selectable))
        .collect();
    assert_eq!(
        listed,
        [
            (ModelSource::Platform, PLATFORM, "claude-fable-5", false),
            (ModelSource::Platform, PLATFORM, "claude-sonnet-5", false),
            (ModelSource::Platform, PLATFORM, "deepseek-v4-flash", false),
            (ModelSource::Byok, "zhipuai-byok", "glm-4.5-air", true),
            (ModelSource::Byok, "openrouter-byok", "anthropic/claude", true),
            (ModelSource::Custom, "my-endpoint", "qwen-local", true),
        ],
        "an uncatalogued platform model is never offered; a registered BYOK model is listed once"
    );
    assert_eq!(signed_out.choices[0].name, "Claude Fable 5");
    // Signing in with a usable account makes the platform models selectable; nothing else moves.
    let signed_in = models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert!(signed_in.choices.iter().all(|choice| choice.selectable));
    assert_eq!(signed_in.choices.len(), 6);
}

#[test]
fn choices_keep_a_local_keyed_byok_model_the_engine_has_not_registered() {
    let (mut models, source) = service(Ok(facts(1, engine_with_ds())));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    let snapshot = models.apply(Command::CatalogChanged(catalog_facts(&[], &["zhipuai-byok"]))).unwrap();
    let byok = key(ModelSource::Byok, "zhipuai-byok", "glm-4.5-air");
    assert!(snapshot.choices.iter().any(|choice| choice.key == byok && choice.selectable), "#595");
    source.set(Ok(facts(2, Vec::new())));
    let snapshot = models.refresh().unwrap();
    assert!(snapshot.choices.iter().any(|choice| choice.key == byok), "an empty registration keeps it listed");
}

/// The published target and block are two views of one verdict: exactly one of them is set.
fn assert_one_verdict(snapshot: &Snapshot) {
    assert_ne!(snapshot.executable_target.is_some(), snapshot.send_block.is_some(), "{snapshot:?}");
}

#[test]
fn the_initial_snapshot_has_no_target_and_waits() {
    let snapshot = Snapshot::initial(AccountEpoch::new(1));
    assert_eq!(snapshot.executable_target, None);
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady)));
}

#[test]
fn a_directory_refresh_that_removes_the_provider_blocks_the_kept_selection() {
    let (mut models, source) = service(Ok(facts(1, engine_with_ds())));
    models.refresh().unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&["deepseek"], &[]))).unwrap();
    let custom = key(ModelSource::Custom, "deepseek", "deepseek-chat");
    let snapshot = models.pick(custom.clone());
    assert_one_verdict(snapshot);
    assert_eq!(snapshot.executable_target, Some(custom.clone()));
    source.set(Ok(facts(2, engine_with_proxy())));
    let snapshot = models.refresh().unwrap();
    assert_one_verdict(snapshot);
    // The preflight alone would let it through; the kept selection must still block.
    assert_eq!(snapshot.preflight, None);
    assert_eq!(snapshot.selected, Some(custom));
    assert_eq!(snapshot.executable_target, None);
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
}

#[test]
fn an_account_change_that_loses_credit_blocks_the_kept_platform_selection() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    let platform = key(ModelSource::Platform, PLATFORM, "claude-sonnet-5");
    let snapshot = models.pick(platform.clone());
    assert_eq!(snapshot.executable_target, Some(platform.clone()));
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, false, true))).unwrap();
    assert_one_verdict(snapshot);
    assert_eq!(snapshot.preflight, None);
    assert_eq!(snapshot.selected, Some(platform));
    assert_eq!(snapshot.executable_target, None);
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::NeedsCredit)));
}

#[test]
fn without_a_selection_the_target_is_the_default_with_its_source() {
    let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_one_verdict(snapshot);
    assert_eq!(snapshot.executable_target, Some(key(ModelSource::Platform, PLATFORM, "deepseek-v4-flash")));
    // Logged out with no keys: the preflight blocks and there is no target.
    let snapshot = models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    assert_one_verdict(snapshot);
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::NothingUsable)));
}

#[test]
fn a_default_still_waiting_is_not_a_refusal_and_no_default_is_no_model() {
    let resolved = |provider: &str| {
        DefaultResolution::Model(ResolvedModel {
            provider_id: super::pid(provider),
            model_id: super::mid("m"),
            name: "m".to_owned(),
            variants: Vec::new(),
        })
    };
    let platform = super::pid(PLATFORM);
    assert_eq!(
        send_verdict(None, None, None, &DefaultResolution::Wait, Some(&platform), None),
        Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady))
    );
    assert_eq!(
        send_verdict(None, None, None, &DefaultResolution::None, Some(&platform), None),
        Err(SendBlockReason::NoModel)
    );
    assert_eq!(
        send_verdict(None, None, None, &resolved("deepseek-byok"), Some(&platform), None).map(|key| key.source),
        Ok(ModelSource::Byok)
    );
    assert_eq!(
        send_verdict(None, None, None, &resolved("my-endpoint"), Some(&platform), None).map(|key| key.source),
        Ok(ModelSource::Custom)
    );
    // Both an unusable selection and a preflight block: the selection explains first.
    let kept = key(ModelSource::Platform, PLATFORM, "claude-sonnet-5");
    assert_eq!(
        send_verdict(
            Some(&kept),
            Some(SelectedInvalidReason::NeedsLogin),
            Some(PreflightBlockReason::PlatformNeedsLogin),
            &DefaultResolution::None,
            Some(&platform),
            None,
        ),
        Err(SendBlockReason::Selected(SelectedInvalidReason::NeedsLogin))
    );
}

// ── the keys of the built-in direct providers (EP-06, #595) ─────────────────────────────────

/// What the key table holds keys of.
fn keys(providers: &[&str]) -> Command {
    Command::ConfiguredByokChanged(providers.iter().map(|provider| pid(provider)).collect())
}

/// A signed-in account that can pay, on an engine that registers `models`: whatever is refused below
/// could have run on the platform's default model.
fn paid_service(models: Vec<EngineModelRef>) -> (Chat, Recorded) {
    let (mut service, source) = service(Ok(facts(1, models)));
    service.refresh().unwrap();
    service.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    service.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_eq!(default_id(service.snapshot()), Some("deepseek-v4-flash"));
    (service, source)
}

fn offers(snapshot: &Snapshot, key: &ModelKey) -> bool {
    snapshot.choices.iter().any(|choice| &choice.key == key && choice.selectable)
}

#[test]
fn ep06_a_saved_key_frees_the_selection_and_a_removed_one_blocks_it_at_once() {
    let (mut models, source) = paid_service(engine_with_proxy());
    let own = key(ModelSource::Byok, "zhipuai-byok", "glm-4.5-air");
    let gone = Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone));
    let missing = |snapshot: &Snapshot| snapshot.missing_key.as_ref().map(|provider| provider.as_str().to_owned());

    models.apply(keys(&[])).unwrap();
    let snapshot = models.pick(own.clone());
    assert_one_verdict(snapshot);
    assert_eq!((snapshot.selected.as_ref(), snapshot.send_block), (Some(&own), gone));
    assert_eq!(missing(snapshot).as_deref(), Some("zhipuai"), "the reason names whose key it is");
    assert_eq!(snapshot.executable_target, None, "never the platform's default instead");

    // The key is saved. The engine does not know the provider yet, which is another reason.
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    assert_eq!((snapshot.selected_invalid, missing(snapshot)), (None, None));
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)));
    source.set(Ok(facts(2, [engine_with_proxy(), vec![own.engine_ref()]].concat())));
    let snapshot = models.refresh().unwrap();
    assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&own), None));
    assert!(offers(snapshot, &own));

    // The key is removed while an engine that was started with it still runs.
    let snapshot = models.apply(keys(&[])).unwrap();
    assert_one_verdict(snapshot);
    assert_eq!((snapshot.selected.as_ref(), snapshot.send_block), (Some(&own), gone));
    assert_eq!((missing(snapshot).as_deref(), &snapshot.executable_target), (Some("zhipuai"), &None));
    assert!(!offers(snapshot, &own), "a model without its key is not offered");

    // It is saved again: the same choice runs without being made again.
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&own), None));
}

#[test]
fn ep06_a_key_is_only_missing_once_the_key_table_was_read_and_the_engine_has_no_say_in_it() {
    let unread = EngineModelsSnapshot { generation: EngineGeneration::new(1), facts: EngineModelFacts::NotReady };
    let (mut models, _) = service(Ok(unread));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    let waiting = Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
    let own = key(ModelSource::Byok, "zhipuai-byok", "glm-4.5-air");
    let snapshot = models.pick(own.clone());
    assert_eq!((&snapshot.missing_key, snapshot.send_block), (&None, waiting), "nobody read the keys yet");

    let snapshot = models.apply(keys(&["deepseek"])).unwrap();
    assert_eq!(snapshot.missing_key, Some(pid("zhipuai")), "no engine is needed to know that");
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    assert_eq!((&snapshot.missing_key, snapshot.send_block), (&None, waiting), "#686: waiting is no refusal");
    assert!(offers(snapshot, &own), "#595: offered before any engine registered it");

    // What is no built-in provider is not judged by its keys.
    for other in ["openrouter-byok", "my-endpoint", PLATFORM] {
        let snapshot = models.pick(key(ModelSource::Custom, other, "x"));
        assert_eq!(snapshot.missing_key, None, "{other}");
    }
}

/// An endpoint of the user's own is told from one that is gone: all it lacks is its key. One that is switched off does
/// not wait for a key, and nothing is said of a key while nobody could read the keys.
#[test]
fn ep06_an_own_endpoint_without_its_key_says_so() {
    let own = key(ModelSource::Custom, "no-key", "gpt-5.4");
    let judged = |custom: CustomProvidersV1, configured_byok| {
        let mut models = Chat::new(Box::new(Asleep), AccountEpoch::new(1));
        models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
        let stored = StoredModels { custom: Some(custom), configured_byok, ..stored() };
        models.apply(Command::StoredModelsArrived(stored)).unwrap();
        let snapshot = models.pick(own.clone());
        assert_eq!((snapshot.selected.as_ref(), &snapshot.executable_target), (Some(&own), &None));
        assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
        snapshot.missing_key.clone()
    };
    let read = || Some([pid("deepseek")].into());
    assert_eq!(judged(endpoints(), read()), Some(pid("no-key")));
    assert_eq!(judged(endpoints(), None), None, "nobody read the keys");
    assert_eq!(judged(endpoints().switched(&[pid("no-key")].into()), read()), None, "it is off");
}

#[test]
fn ep06_the_automatic_default_runs_only_on_a_provider_whose_key_is_there() {
    let registered = vec![mref("deepseek-byok", "deepseek-chat"), mref("zhipuai-byok", "glm-4.5-air")];
    let (mut models, source) = service(Ok(facts(1, registered)));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    let snapshot = models.apply(keys(&["deepseek", "zhipuai"])).unwrap();
    assert_eq!((default_id(snapshot), snapshot.send_block), (Some("deepseek-chat"), None));
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    assert_eq!((default_id(snapshot), snapshot.send_block), (Some("glm-4.5-air"), None));
    let snapshot = models.apply(keys(&[])).unwrap();
    assert_eq!(snapshot.default, DefaultResolution::Wait, "all the engine registered needs a key that is gone");
    assert_eq!(snapshot.preflight_recovery(), Some(ModelRecoveryAction::GuideLoginOrByokSetup));
    // With a key there is something to use, whether or not the engine heard of it.
    source.set(Ok(facts(2, Vec::new())));
    models.refresh().unwrap();
    let snapshot = models.apply(keys(&["minimax"])).unwrap();
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady)));
}

/// Who asks brings the default of the settings it goes by. The one that was published last counts for nobody
/// else.
#[test]
fn a_choice_is_resolved_by_the_default_it_brings() {
    let registered = vec![mref("deepseek-byok", "deepseek-chat"), mref("zhipuai-byok", "glm-4.5-air")];
    let (mut models, _) = service(Ok(facts(1, registered)));
    models.refresh().unwrap();
    models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    models.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    models.apply(keys(&["deepseek", "zhipuai"])).unwrap();
    models.apply(Command::PreferenceChanged(Some(mref("deepseek-byok", "deepseek-chat")))).unwrap();
    let on = |saved: Option<SavedDefault>| {
        let resolved = models.models.snapshot_for(&ChatChoice { saved, ..ChatChoice::default() });
        (resolved.executable_target.map(|target| target.model_id.as_str().to_owned()), resolved.source)
    };
    let saved = |model: &str| (Some(model.to_owned()), Some(ChoiceSource::SavedDefault));
    assert_eq!(on(None), saved("deepseek-chat"));
    assert_eq!(on(Some(Some(mref("zhipuai-byok", "glm-4.5-air")))), saved("glm-4.5-air"));
    assert_eq!(on(Some(None)), (Some(String::from("deepseek-chat")), Some(ChoiceSource::PlatformDefault)));
}

// ── a start without an engine (RT-01, AC-07) ────────────────────────────────────────────────

/// An engine nobody may start: whoever reads its registration fails the test.
struct Asleep;

impl RegistrationSource for Asleep {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        panic!("the start asked an engine")
    }
}

/// The user's own endpoints: `my-openai` with a key and `no-key` without one.
fn endpoints() -> CustomProvidersV1 {
    let entry = |id: &str, has_credential| CustomProviderEntryV1 {
        provider_id: pid(id),
        display_name: id.to_owned(),
        protocol: ProviderProtocol::OpenAiCompatible,
        base_url: String::from("https://api.openai.com/v1"),
        models: vec![CustomModelEntryV1 { id: mid("gpt-5.4"), image_input: false }],
        enabled: true,
        has_credential,
    };
    CustomProvidersV1::new(vec![entry("my-openai", true), entry("no-key", false)]).unwrap()
}

/// What an earlier run left: both catalogs as their producers write them, the endpoints and one key.
fn stored() -> StoredModels {
    let platform = KeptOffer::file(None, Some(fixture_text(V4_PRODUCER).as_bytes())).unwrap();
    let catalogs = StoredModels::of_catalogs(Some(&platform), Some(fixture_text(BYOK_PRODUCER).as_bytes()));
    assert!(catalogs.platform.is_some() && catalogs.byok.is_some());
    let configured_byok = Some([pid("deepseek"), pid("my-openai")].into());
    StoredModels { custom: Some(endpoints()), configured_byok, ..catalogs }
}

#[test]
fn rt01_ac07_the_stored_models_are_offered_and_judged_while_no_engine_runs() {
    let platform = key(ModelSource::Platform, PLATFORM, "deepseek-v4-pro");
    let direct = key(ModelSource::Byok, "deepseek-byok", "deepseek-v4-pro");
    let custom = key(ModelSource::Custom, "my-openai", "gpt-5.4");
    let waiting = SendBlockReason::Preflight(PreflightBlockReason::NotReady);
    let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
    let needs_login = SendBlockReason::Selected(SelectedInvalidReason::NeedsLogin);
    for (logged_in, of_the_platform) in [(true, waiting), (false, needs_login)] {
        let mut models = Chat::new(Box::new(Asleep), AccountEpoch::new(1));
        models.apply(Command::AccountFactsArrived(account(1, logged_in, logged_in, true))).unwrap();
        let snapshot = models.apply(Command::StoredModelsArrived(stored())).unwrap();
        assert_eq!(snapshot.engine.facts, EngineModelFacts::NotReady);
        assert_eq!(offers(snapshot, &platform), logged_in);
        for own in [&direct, &custom] {
            assert!(offers(snapshot, own), "{own:?}");
        }
        let listed: std::collections::BTreeSet<_> =
            snapshot.choices.iter().map(|choice| choice.key.provider_id.as_str()).collect();
        assert_eq!(listed, [PLATFORM, "deepseek-byok", "my-openai"].into(), "what has no key is not listed");
        let shown = snapshot.choices.iter().find(|choice| choice.key == direct).unwrap();
        assert_eq!(shown.traits.as_ref().map(|traits| traits.reasoning), Some(true), "with its picker facts");

        // Each pick is kept, and a refusal says what is wrong with it.
        let cases = [
            (&platform, of_the_platform, None),
            (&key(ModelSource::Platform, PLATFORM, "taken-down"), if logged_in { gone } else { needs_login }, None),
            (&direct, waiting, None),
            (&key(ModelSource::Byok, "zhipuai-byok", "glm-5.3"), gone, Some("zhipuai")),
            (&custom, waiting, None),
            (&key(ModelSource::Custom, "no-key", "gpt-5.4"), gone, Some("no-key")),
            (&key(ModelSource::Custom, "no-key", "taken-down"), gone, None),
        ];
        for (pick, block, missing) in cases {
            let snapshot = models.pick(pick.clone());
            assert_eq!((snapshot.selected.as_ref(), snapshot.send_block), (Some(pick), Some(block)), "{pick:?}");
            assert_eq!(snapshot.missing_key, missing.map(pid), "{pick:?}");
            assert_eq!(snapshot.executable_target, None);
        }
    }

    // The engine a send started registers them: the pick made before it runs as it was made.
    let mut models = Chat::new(Box::new(Asleep), AccountEpoch::new(1));
    models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    models.apply(Command::StoredModelsArrived(stored())).unwrap();
    let snapshot = models.pick(direct.clone());
    assert_eq!(snapshot.variant_choices, ["低", "中", "高", "最高"].map(var), "from the stored catalog");
    let registered = vec![platform.engine_ref(), direct.engine_ref(), custom.engine_ref()];
    models.apply(Command::EngineFactsArrived(facts(1, registered))).unwrap();
    for pick in [direct, custom, platform] {
        let snapshot = models.pick(pick.clone());
        assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&pick), None));
    }
}

#[test]
fn ac07_damaged_stored_catalogs_stay_unknown_and_never_move_a_pick_to_the_platform() {
    let (platform, byok) = (fixture_text(V4_PRODUCER), fixture_text(BYOK_PRODUCER));
    let other = |text: &str, from: &str, to: &str| {
        assert!(text.contains(from), "{from}");
        text.replacen(from, to, 1).into_bytes()
    };
    let kept = |catalog: &[u8]| KeptOffer::file(Some("a"), Some(catalog)).unwrap();
    let mut damaged: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (Vec::new(), Vec::new()),
        (b"{}".to_vec(), b"[]".to_vec()),
        (kept(b"{}"), b"[]".to_vec()),
        (vec![0xff, 0xfe, 0x00], vec![0x80; 64]),
        // Another generation is none of this build's (ADR-039#catalog).
        (
            kept(&other(platform, "\"schema_version\": 4", "\"schema_version\": 3")),
            other(byok, "\"schema_version\": 2", "\"schema_version\": 1"),
        ),
        (kept(byok.as_bytes()), platform.as_bytes().to_vec()),
    ];
    let platform = &String::from_utf8(kept(platform.as_bytes())).unwrap();
    assert!(StoredModels::of_catalogs(Some(platform.as_bytes()), None).platform.is_some());
    let cut = |text: &str, tenth: usize| text.as_bytes()[..text.len() * tenth / 10].to_vec();
    damaged.extend((1..10).map(|tenth| (cut(platform, tenth), cut(byok, tenth))));

    let pick = key(ModelSource::Byok, "deepseek-byok", "deepseek-v4-pro");
    for (platform, byok) in &damaged {
        let read = StoredModels::of_catalogs(Some(platform), Some(byok));
        assert_eq!(read, StoredModels::default());
        let (mut models, _) = service(Ok(facts(1, engine_with_proxy())));
        models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
        models.pick(pick.clone());
        let read = StoredModels { configured_byok: Some([pid("deepseek")].into()), ..read };
        let snapshot = models.apply(Command::StoredModelsArrived(read)).unwrap();
        assert_eq!((snapshot.selected.as_ref(), snapshot.selected_invalid), (Some(&pick), None));
        // Not even with an engine that could run the platform's models at once.
        let snapshot = models.refresh().unwrap();
        assert_eq!((snapshot.selected.as_ref(), &snapshot.executable_target), (Some(&pick), &None));
        assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)));
    }

    // One changed byte: read or not, it adds no provider this build has no address for.
    for at in (0..byok.len()).step_by(17) {
        let mut changed = byok.as_bytes().to_vec();
        changed[at] ^= 0x01;
        let mut models = Chat::new(Box::new(Asleep), AccountEpoch::new(1));
        let read = StoredModels::of_catalogs(None, Some(&changed));
        let configured_byok = read.byok.iter().flat_map(|byok| &byok.providers).map(|provider| provider.id.clone());
        let configured_byok = Some(configured_byok.collect());
        let read = StoredModels { configured_byok, ..read };
        let snapshot = models.apply(Command::StoredModelsArrived(read)).unwrap();
        for choice in &snapshot.choices {
            let display = choice.key.provider_id.as_str().strip_suffix("-byok");
            assert!(display.and_then(byok_adapter).is_some(), "{choice:?} after a change at {at}");
        }
    }
}

#[test]
fn what_this_run_learned_is_not_replaced_by_what_an_earlier_one_stored() {
    let mut models = Chat::new(Box::new(Asleep), AccountEpoch::new(1));
    let mut fetched = decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap();
    fetched.models.truncate(1);
    let only = fetched.models[0].id.clone();
    models.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    models.apply(Command::PlatformCatalogArrived(fetched)).unwrap();
    models.apply(keys(&["moonshot"])).unwrap();
    let own = CustomProvidersV1::new(Vec::new()).unwrap();
    models.apply(Command::CustomProvidersChanged(own.clone())).unwrap();
    let snapshot = models.apply(Command::StoredModelsArrived(stored())).unwrap();
    let of = |provider: &str| {
        let choices = snapshot.choices.iter().filter(|choice| choice.key.provider_id.as_str() == provider);
        choices.map(|choice| choice.key.model_id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(of(PLATFORM), [only]);
    assert_eq!(snapshot.custom_providers, Some(own));
    assert_eq!((of("deepseek-byok"), of("moonshot-byok")), (vec![], vec![mid("kimi-k3.1-pro")]));

    // What is not stored takes nothing away either.
    let before = models.snapshot().clone();
    assert_eq!(models.apply(Command::StoredModelsArrived(StoredModels::default())).unwrap(), &before);
}

/// The cases of `model-default-core.test.ts` that decide what a user sees, over the inputs the product
/// has: the key table instead of prepared provider lists. `resolve` replays every case one by one.
#[test]
fn ac19_the_default_model_rules_hold_over_the_key_table() {
    let (own, engine_ref) =
        (key(ModelSource::Byok, "zhipuai-byok", "glm-4.5-air"), mref("zhipuai-byok", "glm-4.5-air"));
    let everything = [engine_with_proxy(), vec![engine_ref.clone()]].concat();
    let start = |registered: Vec<EngineModelRef>, facts_of_account| {
        let (mut models, _) = service(Ok(facts(1, registered)));
        models.refresh().unwrap();
        models.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
        models.apply(keys(&["zhipuai"])).unwrap();
        models.apply(Command::AccountFactsArrived(facts_of_account)).unwrap();
        models
    };
    let (paid, pending, signed_out) =
        (account(1, true, true, true), account(1, true, false, false), account(1, false, false, true));

    // "设的是平台模型而账户现值还没回来 → 先等": a paid preference waits for the account.
    let mut models = start(everything.clone(), pending);
    let preferred = Command::PreferenceChanged(Some(mref(PLATFORM, "claude-fable-5")));
    assert_eq!(models.apply(preferred.clone()).unwrap().default, DefaultResolution::Wait);
    // "设了平台模型且能用 → 用它", "没设 → 与原来一样落到目录声明的平台默认".
    models.apply(Command::AccountFactsArrived(paid.clone())).unwrap();
    assert_eq!(default_id(models.snapshot()), Some("claude-fable-5"));
    let snapshot = models.apply(Command::PreferenceChanged(None)).unwrap();
    assert_eq!(default_id(snapshot), Some("deepseek-v4-flash"), "what the platform declares");
    // "设了自带密钥的模型且引擎已注册 → 用它".
    let snapshot = models.apply(Command::PreferenceChanged(Some(engine_ref))).unwrap();
    assert_eq!(snapshot.executable_target.as_ref(), Some(&own));
    // "未登录 → 绝不默认平台模型;有已配 KEY 的 BYOK → 降级第③级".
    let mut models = start(everything, signed_out);
    let snapshot = models.apply(preferred).unwrap();
    assert_eq!((snapshot.executable_target.as_ref(), snapshot.send_block), (Some(&own), None));

    // "#595:本地目录 BYOK(KEY 已配置)+ 引擎表非空且查无此 provider → 仍 ok", and it is said to be unregistered.
    let mut models = start(engine_with_proxy(), paid);
    let snapshot = models.pick(own.clone());
    assert_eq!((snapshot.selected_invalid, snapshot.executable_target.as_ref()), (None, None));
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::ByokNotRegistered));
    assert!(offers(snapshot, &own));
    // "BYOK 模型 + 引擎表已加载且查无此 provider → provider-gone": the pick stays, with its reason.
    let unknown = key(ModelSource::Custom, "removed-endpoint", "x");
    let snapshot = models.pick(unknown.clone());
    assert_eq!((snapshot.selected.as_ref(), &snapshot.executable_target), (Some(&unknown), &None));
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
}

/// What the user picked for a chat goes before the model its session works with, and that before the
/// saved default. A pick or a session's model that cannot run any more is kept with its reason; the
/// default never takes its place.
#[test]
fn a_pick_goes_before_the_session_and_the_session_before_the_saved_default() {
    let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
    chat.refresh().unwrap();
    chat.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    chat.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    let of = |snapshot: &Snapshot| (snapshot.source, snapshot.chat_model().cloned());
    let platform = |model: &str| Some(key(ModelSource::Platform, PLATFORM, model));
    let (fable, sonnet, flash) = ("claude-fable-5", "claude-sonnet-5", "deepseek-v4-flash");
    assert_eq!(of(chat.snapshot()), (Some(ChoiceSource::PlatformDefault), platform(flash)), "nothing is saved");
    let snapshot = chat.apply(Command::PreferenceChanged(Some(mref(PLATFORM, fable)))).unwrap();
    assert_eq!(of(snapshot), (Some(ChoiceSource::SavedDefault), platform(fable)));

    chat.choice.session = Some(SessionBinding::Model(mref(PLATFORM, sonnet)));
    let snapshot = chat.apply(Command::PreferenceChanged(Some(mref(PLATFORM, flash)))).unwrap();
    assert_eq!(of(snapshot), (Some(ChoiceSource::Session), platform(sonnet)), "a new default is for new chats");
    assert_eq!(of(chat.pick(platform(fable).unwrap())), (Some(ChoiceSource::Explicit), platform(fable)));
    let elsewhere = chat.models.snapshot();
    assert_eq!(of(elsewhere), (Some(ChoiceSource::SavedDefault), platform(flash)), "no pick is another chat's");

    let without = |models: &[&str]| {
        let mut left = catalog_facts(&[], &[]);
        left.catalog.as_mut().unwrap().platform_models.retain(|model| models.contains(&model.id.as_str()));
        left
    };
    let gone = Err(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone));
    let snapshot = chat.apply(Command::CatalogChanged(without(&[flash]))).unwrap();
    assert_eq!((of(snapshot), snapshot.send_target()), ((Some(ChoiceSource::Explicit), platform(fable)), gone));
    chat.choice.explicit = None;
    let snapshot = chat.apply(Command::CatalogChanged(without(&[flash]))).unwrap();
    assert_eq!((of(snapshot), snapshot.send_target()), ((Some(ChoiceSource::Session), platform(sonnet)), gone));
}

/// The saved default of a service of the user's own is theirs like a pick: without its key, its model or the
/// service it stays, says why, and never becomes a model of the platform, which costs money. It runs as soon as it
/// can.
#[test]
fn a_saved_default_of_the_users_own_never_becomes_a_paid_model() {
    let own = key(ModelSource::Byok, "zhipuai-byok", "glm-4.5-air");
    let (mut models, source) = paid_service(engine_with_proxy());
    models.apply(keys(&[])).unwrap();
    let kept = |snapshot: &Snapshot, model: &ModelKey| {
        assert_one_verdict(snapshot);
        assert_eq!((snapshot.source, snapshot.chat_model()), (Some(ChoiceSource::SavedDefault), Some(model)));
        assert_eq!(snapshot.executable_target, None, "never the platform's default instead");
    };
    let gone = Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone));

    let snapshot = models.apply(Command::PreferenceChanged(Some(own.engine_ref()))).unwrap();
    kept(snapshot, &own);
    assert_eq!((snapshot.send_block, &snapshot.missing_key), (gone, &Some(pid("zhipuai"))), "and whose key is missing");

    // The key is there and the engine does not list the model yet, or not any more.
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    kept(snapshot, &own);
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)));
    source.set(Ok(facts(2, [engine_with_proxy(), vec![own.engine_ref()]].concat())));
    let snapshot = models.refresh().unwrap();
    assert_eq!((snapshot.source, snapshot.executable_target.as_ref()), (Some(ChoiceSource::SavedDefault), Some(&own)));
    assert_eq!(snapshot.send_block, None);

    // The key goes while the engine that was started with it runs on.
    let snapshot = models.apply(keys(&["deepseek"])).unwrap();
    kept(snapshot, &own);
    assert_eq!(snapshot.send_block, gone);

    // A service they removed, or that has no key.
    models.apply(Command::CustomProvidersChanged(endpoints())).unwrap();
    for (service, model) in [("removed", "x"), ("no-key", "gpt-5.4")] {
        let theirs = key(ModelSource::Custom, service, model);
        let snapshot = models.apply(Command::PreferenceChanged(Some(theirs.engine_ref()))).unwrap();
        kept(snapshot, &theirs);
        assert_eq!(snapshot.send_block, gone, "{service}");
    }

    // A pick goes before it, and so does the model of a session. Without a saved one the platform's counts.
    let fable = key(ModelSource::Platform, PLATFORM, "claude-fable-5");
    let snapshot = models.pick(fable.clone());
    assert_eq!((snapshot.source, snapshot.executable_target.as_ref()), (Some(ChoiceSource::Explicit), Some(&fable)));
    models.choice.explicit = None;
    let snapshot = models.apply(Command::PreferenceChanged(None)).unwrap();
    assert_eq!(
        (snapshot.source, default_id(snapshot)),
        (Some(ChoiceSource::PlatformDefault), Some("deepseek-v4-flash"))
    );
}

/// A saved default of the platform that cannot run now is passed over for what the user has set up, and the source
/// says so. It counts again as soon as it can run.
#[test]
fn a_saved_default_of_the_platform_is_passed_over_until_it_can_run() {
    let registered = [engine_with_proxy(), vec![mref("zhipuai-byok", "glm-4.5-air")]].concat();
    let (mut chat, _) = service(Ok(facts(1, registered)));
    chat.refresh().unwrap();
    chat.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    chat.apply(keys(&["zhipuai"])).unwrap();
    chat.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    let snapshot = chat.apply(Command::PreferenceChanged(Some(mref(PLATFORM, "claude-fable-5")))).unwrap();
    assert_eq!((snapshot.source, default_id(snapshot)), (Some(ChoiceSource::PlatformDefault), Some("glm-4.5-air")));
    let snapshot = chat.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    assert_eq!((snapshot.source, default_id(snapshot)), (Some(ChoiceSource::SavedDefault), Some("claude-fable-5")));
}

/// A session of an earlier run whose model nobody read yet: a prompt names none, and the engine goes on
/// with the one it has. The default would move the session to another model.
#[test]
fn a_session_whose_model_is_unknown_is_sent_to_without_naming_one() {
    let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
    chat.choice.session = Some(SessionBinding::Unknown);
    chat.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let snapshot = chat.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    let waiting = Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
    assert_eq!(snapshot.send_target(), waiting, "no engine said yet what it has");
    let snapshot = chat.refresh().unwrap();
    assert_eq!((snapshot.source, snapshot.chat_model()), (Some(ChoiceSource::Session), None));
    assert_eq!((snapshot.send_target(), &snapshot.variant_choices), (Ok(None), &Vec::new()));
    let snapshot = chat.apply(Command::AccountFactsArrived(account(2, false, false, true))).unwrap();
    assert_eq!(snapshot.send_target(), Err(SendBlockReason::Preflight(PreflightBlockReason::NothingUsable)));
}

/// The model an earlier run used last leads the list and is nobody's choice.
#[test]
fn the_last_used_model_orders_the_list_and_decides_nothing() {
    let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
    chat.refresh().unwrap();
    chat.apply(Command::CatalogChanged(catalog_facts(&[], &[]))).unwrap();
    let before = chat.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap().clone();
    let ids = |snapshot: &Snapshot| -> Vec<String> {
        snapshot.choices.iter().map(|choice| choice.key.model_id.as_str().to_owned()).collect()
    };
    assert_eq!(ids(&before), ["claude-fable-5", "claude-sonnet-5", "deepseek-v4-flash"]);
    let sonnet = key(ModelSource::Platform, PLATFORM, "claude-sonnet-5");
    let after = chat.apply(Command::LastUsed(sonnet)).unwrap();
    assert_eq!(ids(after), ["claude-sonnet-5", "claude-fable-5", "deepseek-v4-flash"]);
    assert_eq!(Snapshot { choices: before.choices.clone(), ..after.clone() }, before);
}

#[test]
fn message_model_keeps_what_the_press_had_and_never_changes_payer() {
    let reasoner = mref("deepseek-byok", "deepseek-v4-pro");
    let chat_byok = mref("deepseek-byok", "deepseek-chat");
    let zhipu = mref("zhipuai-byok", "glm-4.5-air");
    let picked = key(ModelSource::Byok, "deepseek-byok", "deepseek-v4-pro");
    let high = var("高");

    // Before lists/registrations are read (`!is_known()`), the message keeps its pressed model & variant and waits.
    let mut unread = crate::ModelsService::started(
        Box::new(Asleep),
        AccountEpoch::new(1),
        &account(1, true, true, true),
        &catalog_facts(&[], &[]),
        false,
        true,
    );
    assert!(!unread.is_known());
    let asked_pick = ChatChoice::for_chat(Some((&picked, Some(&high))), None, false, None);
    assert_eq!(unread.message_model(&asked_pick, None), ((Some(reasoner.clone()), Some(high.clone())), None));
    let asked_own_default = ChatChoice::for_chat(None, None, false, Some(reasoner.clone()));
    assert_eq!(unread.message_model(&asked_own_default, None), ((Some(reasoner.clone()), None), None));

    // Once known, a chosen, bound or own-default message whose model is gone is held back with its reason.
    let _ = unread.handle(crate::Event::CustomEndpointsRestored {
        ticket: unread.endpoints_restore_ticket(),
        switches_off: None,
        document: Ok(None),
    });
    let reg_ticket = unread.begin_registration_lookup(AccountEpoch::new(1), true, true, 0).unwrap();
    let _ = unread.handle(crate::Event::RegistrationRead {
        ticket: reg_ticket,
        current_seen: 0,
        found: Ok(facts(1, [engine_with_proxy(), vec![chat_byok.clone(), zhipu.clone()]].concat())),
    });
    unread.apply(keys(&["deepseek", "zhipuai"])).unwrap();
    assert!(unread.is_known());

    let unregistered = Some(Err(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)));
    for asked in
        [asked_pick.clone(), ChatChoice::for_chat(None, Some((&reasoner, None)), false, None), asked_own_default]
    {
        let (_, verdict) = unread.message_model(&asked, Some((&reasoner, None)));
        assert_eq!(verdict, unregistered, "{asked:?}");
    }

    // An unchosen automatic default follows today's default only on the same provider, never to another payer/provider.
    let unchosen = ChatChoice::for_chat(None, None, false, None);
    unread.apply(Command::AccountFactsArrived(account(1, false, false, true))).unwrap();
    assert_eq!(unread.message_model(&unchosen, Some((&reasoner, None))), ((Some(chat_byok), None), Some(Ok(()))));

    // If `deepseek` loses its key while the platform or another BYOK provider could run, it holds back with ProviderGone.
    unread.apply(keys(&["zhipuai"])).unwrap();
    unread.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    let gone = Some(Err(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
    assert_eq!(unread.message_model(&unchosen, Some((&reasoner, None))), ((Some(reasoner), None), gone));
}

/// What stands over the models and among them: why the account can use none of the platform, which is also why one that
/// is chosen cannot run, and whose list did not come. Nothing is said of a list while it is on its way.
#[test]
fn the_list_says_why_the_platform_is_closed_and_whose_models_are_missing() {
    let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
    chat.models.configure_start(true, false, AccountEpoch::new(1));
    // As after another account signed in: which provider is the platform is known, no list of its models came yet.
    let known = CatalogFacts { platform_provider_id: Some(pid(PLATFORM)), ..CatalogFacts::shipped() };
    chat.apply(Command::CatalogChanged(known)).unwrap();
    let chosen = mref(PLATFORM, crate::service::DEFAULT_PLATFORM_MODEL);
    let chosen = ChatChoice::for_chat(None, Some((&chosen, None)), false, None);
    let needs_login = Some(SelectedInvalidReason::NeedsLogin);
    let accounts = [
        (account(1, false, false, false), None, None),
        (account(1, false, false, true), Some(PlatformAccess::NeedsLogin), needs_login),
        (account(1, true, false, false), Some(PlatformAccess::Open), None),
        (account(1, true, false, true), Some(PlatformAccess::NeedsCredit), Some(SelectedInvalidReason::NeedsCredit)),
        (account(1, true, true, true), Some(PlatformAccess::Open), None),
    ];
    for (who, access, why) in accounts {
        chat.apply(Command::AccountFactsArrived(who.clone())).unwrap();
        assert_eq!(chat.models.platform_access(), access, "{who:?}");
        let refused = chat.models.snapshot_for(&chosen).selected_invalid;
        assert_eq!(refused, why, "{who:?}: and so does the one that is chosen");
    }

    let epoch = AccountEpoch::new(1);
    let at = |seconds: u64| MonotonicInstant::from_nanos(seconds * 1_000_000_000);
    let hour = |hour: i64| UtcTimestamp::from_epoch_millis(hour * 3_600_000);
    let mut ask = |platform: Result<Vec<u8>, ListFailure>, providers: Result<Vec<u8>, ListFailure>, seconds| {
        let asked = chat.models.handle(Event::AskForLists { epoch, now: at(seconds) }).unwrap();
        assert_eq!(chat.models.unlisted(), [], "they are on their way");
        let failed = |failure| FetchFailure { failure, is_passing: false };
        let (now, ticket) = (at(seconds + 1), asked.fetch_platform.unwrap());
        let came = Event::PlatformCatalogFetched { ticket, now, now_utc: hour(0), result: platform.map_err(failed) };
        chat.models.handle(came).unwrap();
        let ticket = asked.fetch_providers.unwrap();
        let came = Event::ProvidersCatalogFetched { ticket, now, result: providers.map_err(failed) };
        assert!(chat.models.handle(came).unwrap().changed, "the pages say so");
        (chat.models.unlisted(), chat.models.outdated_platform(hour(1)))
    };
    let both = vec![ModelSource::Platform, ModelSource::Byok];
    assert_eq!(ask(Err(ListFailure::Network), Err(ListFailure::Network), 1), (both, None));
    let list = |fixture| Ok(fixture_text(fixture).as_bytes().to_vec());
    assert_eq!(ask(list(V4_PRODUCER), Err(ListFailure::Server), 10), (vec![ModelSource::Byok], None));
    let since = Some((hour(0), ListFailure::Server));
    assert_eq!(ask(Err(ListFailure::Server), list(BYOK_PRODUCER), 20), (Vec::new(), since), "an older one is there");
}

/// That the platform has no list here is said once nothing tries to get one by itself any more, for as long as there
/// never was one and to whoever is signed in. One that was asked for again is missed until it is there, and with an older
/// one nothing is.
#[test]
fn the_list_of_the_platform_is_missed_by_who_is_signed_in_until_the_first_one_is_there() {
    let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
    let epoch = AccountEpoch::new(1);
    chat.models.configure_start(true, false, epoch);
    chat.apply(Command::AccountFactsArrived(account(1, true, false, false))).unwrap();
    let at = |seconds: u64| MonotonicInstant::from_nanos(seconds * 1_000_000_000);
    let asks = |chat: &mut Chat, event: Event| chat.models.handle(event).unwrap().fetch_platform.unwrap();
    let comes = |chat: &mut Chat, ticket, seconds, result: Result<Vec<u8>, ListFailure>| {
        let result = result.map_err(|failure| FetchFailure { failure, is_passing: true });
        let (now, now_utc) = (at(seconds), UtcTimestamp::from_epoch_millis(0));
        let came = Event::PlatformCatalogFetched { ticket, now, now_utc, result };
        let is_told = chat.models.handle(came).unwrap().catalog_trouble_changed;
        (chat.models.without_catalog(), is_told)
    };
    let away = Some(ListFailure::Network);
    let mut next = Event::BeginPlatformList { epoch, now: at(10) };
    for (failed, again) in [(11, 14), (15, 25), (26, 56)] {
        let ticket = asks(&mut chat, next);
        assert_eq!(comes(&mut chat, ticket, failed, Err(ListFailure::Network)), (None, false), "{failed}");
        next = Event::FollowLists { epoch, now: at(again) };
    }
    let ticket = asks(&mut chat, next);
    assert_eq!(comes(&mut chat, ticket, 57, Err(ListFailure::Network)), (away, true), "that was the last time");

    for (who, missed) in [(account(1, false, false, true), None), (account(1, true, false, true), away)] {
        chat.apply(Command::AccountFactsArrived(who.clone())).unwrap();
        assert_eq!(chat.models.without_catalog(), missed, "{who:?}");
    }
    let ticket = asks(&mut chat, Event::AskForLists { epoch, now: at(60) });
    assert_eq!(chat.models.without_catalog(), away, "it is on its way");
    let list = fixture_text(V4_PRODUCER).as_bytes().to_vec();
    assert_eq!(comes(&mut chat, ticket, 61, Ok(list)), (None, true));
    let ticket = asks(&mut chat, Event::AskForLists { epoch, now: at(70) });
    assert_eq!(comes(&mut chat, ticket, 71, Err(ListFailure::Server)), (None, false), "there is one to go on with");
}

/// The models of the platform with their picker facts, whether there is a list with their prices, and its day.
fn platform_offer(chat: &Chat) -> (Vec<(String, bool)>, bool, Option<UtcTimestamp>) {
    let rows = chat.models.snapshot().choices.iter().filter(|choice| choice.key.source == ModelSource::Platform);
    let rows = rows.map(|choice| (choice.key.model_id.as_str().to_owned(), choice.traits.is_some())).collect();
    (rows, chat.models.catalog_facts().platform_list.is_some(), chat.models.platform_at())
}

/// The models, prices and picker facts of the platform and the day they are of are those of the account they were sent
/// for, whether they came in this run or an earlier one kept them. While nobody is signed in they stay to look at.
#[test]
fn what_the_platform_offered_one_account_is_never_shown_as_the_offer_of_the_next() {
    let of = |epoch, who: Option<&str>| {
        let facts = account(epoch, who.is_some(), who.is_some(), true);
        Command::AccountFactsArrived(AccountFacts { account: who.map(str::to_owned), ..facts })
    };
    let day = UtcTimestamp::from_epoch_millis(1_000);
    let nothing = (Vec::new(), false, None);
    let started = |kept_for: Option<&str>| {
        let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
        chat.apply(Command::CatalogChanged(CatalogFacts::shipped())).unwrap();
        chat.apply(Command::AccountFactsArrived(account(1, false, false, false))).unwrap();
        chat.apply(keys(&["moonshot"])).unwrap();
        chat.apply(Command::CustomProvidersChanged(CustomProvidersV1::new(Vec::new()).unwrap())).unwrap();
        read_kept(&mut chat, kept_for, day);
        chat
    };
    let offered = platform_offer(&started(Some("a")));
    assert!(!offered.0.is_empty() && offered.0.iter().all(|(_, has_facts)| *has_facts));
    assert_eq!((offered.1, offered.2), (true, Some(day)), "it is there before it is known who is signed in");

    let mut chat = started(Some("a"));
    let mut then = |epoch, who| {
        chat.apply(of(epoch, who)).unwrap();
        let direct = chat.snapshot().choices.iter().filter(|choice| choice.key.source == ModelSource::Byok).count();
        assert!(direct > 0, "what runs on a key of the user is there for every account");
        platform_offer(&chat)
    };
    assert_eq!(then(3, None), offered, "a sign-out takes nothing away");
    assert_eq!(then(4, Some("a")), offered, "whoever comes back has it again");
    assert_eq!(then(5, None), offered);
    assert_eq!(then(6, Some("b")), nothing, "the next account");
    assert_eq!(then(7, None), nothing);
    // The next start shows the file before it knows who is signed in: it is not to find what `a` was offered.
    let looks = |chat: &mut Chat| chat.models.handle(Event::EndPlatformList).unwrap().keep_platform_bytes;
    let mut chat = started(Some("a"));
    assert_eq!(looks(&mut chat), None);
    chat.apply(of(2, Some("b"))).unwrap();
    assert_eq!(looks(&mut chat), KeptOffer::file(Some("b"), None));
    assert_eq!(looks(&mut chat), None, "once");

    // The file is read, or read once more, when it is known who is signed in.
    for (who, sees) in [("a", &offered), ("b", &nothing)] {
        let mut chat = started(None);
        chat.apply(of(2, Some(who))).unwrap();
        assert_eq!(platform_offer(&chat), nothing, "a list that names nobody is of nobody");
        read_kept(&mut chat, Some("a"), day);
        assert_eq!(&platform_offer(&chat), sees, "{who}");
        let kept = KeptOffer::file(Some("a"), Some(fixture_text(V4_PRODUCER).as_bytes())).unwrap();
        let stored = StoredModels::of_catalogs(Some(&kept), None);
        chat.apply(Command::StoredModelsArrived(stored)).unwrap();
        assert_eq!(&platform_offer(&chat).0, &sees.0, "{who}");
    }

    let mut list = decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap();
    list.models.truncate(2);
    let mut chat = started(None);
    chat.apply(of(8, Some("a"))).unwrap();
    chat.apply(Command::PlatformCatalogArrived(list)).unwrap();
    chat.apply(of(8, Some("a"))).unwrap();
    assert_eq!(platform_offer(&chat).0.len(), 2, "its own stays with it");
    chat.apply(of(9, Some("b"))).unwrap();
    assert_eq!(platform_offer(&chat), nothing, "one account right after the other");
}

/// The start reads the file an earlier run kept for `account`, written on `day`.
fn read_kept(chat: &mut Chat, account: Option<&str>, day: UtcTimestamp) {
    let read = Event::StoredPlatformCatalogRead {
        ticket: chat.models.stored_catalog_ticket(),
        bytes: KeptOffer::file(account, Some(fixture_text(V4_PRODUCER).as_bytes())),
        written_at: Some(day),
    };
    chat.models.handle(read).unwrap();
}

/// The lists are looked after for the first time while what an earlier run kept is being read. That is no newer list, and
/// without a network there is no other: it is there then. It is not once the look is for another account.
#[test]
fn what_was_kept_outlives_the_first_look_at_the_lists() {
    let day = Some(UtcTimestamp::from_epoch_millis(0));
    for (looked_for, offered) in [(1, (true, day)), (2, (false, None))] {
        let (mut chat, _) = service(Ok(facts(1, engine_with_proxy())));
        let ticket = chat.models.stored_catalog_ticket();
        let (epoch, now) = (AccountEpoch::new(looked_for), MonotonicInstant::from_nanos(1));
        chat.models.handle(Event::FollowLists { epoch, now }).unwrap();
        let bytes = KeptOffer::file(None, Some(fixture_text(V4_PRODUCER).as_bytes()));
        chat.models.handle(Event::StoredPlatformCatalogRead { ticket, bytes, written_at: day }).unwrap();
        let has_list = chat.models.catalog_facts().platform_list.is_some();
        assert_eq!((has_list, chat.models.platform_at()), offered, "{looked_for}");
    }
}

/// Until the list of the account that just signed in is there, nobody knows whether the automatic default is one of the
/// platform. It is not taken for no model, and not for one the user pays a provider for.
#[test]
fn the_automatic_default_waits_for_the_list_of_who_signed_in() {
    let direct = mref("deepseek-byok", "deepseek-v4-pro");
    let platform = mref(PLATFORM, crate::service::DEFAULT_PLATFORM_MODEL);
    let (mut chat, _) = service(Ok(facts(1, vec![platform.clone(), direct.clone()])));
    chat.models.configure_start(false, false, AccountEpoch::new(1));
    chat.apply(Command::CatalogChanged(CatalogFacts::shipped())).unwrap();
    chat.apply(Command::CustomProvidersChanged(CustomProvidersV1::new(Vec::new()).unwrap())).unwrap();
    chat.apply(keys(&["deepseek"])).unwrap();
    chat.apply(Command::AccountFactsArrived(account(1, true, true, true))).unwrap();
    let list = fixture_text(V4_PRODUCER).as_bytes().to_vec();
    chat.apply(Command::PlatformCatalogArrived(decode_model_catalog_v4(fixture_text(V4_PRODUCER)).unwrap())).unwrap();
    chat.refresh().unwrap();
    let runs = |chat: &Chat, choice: &ChatChoice| {
        let ((model, _), verdict) = chat.models.message_model(choice, None);
        verdict.map(|verdict| verdict.map(|()| model))
    };
    let automatic = ChatChoice::default();
    assert_eq!(runs(&chat, &automatic), Some(Ok(Some(platform.clone()))));

    let next = AccountFacts { account: Some(String::from("b")), ..account(2, true, true, true) };
    chat.apply(Command::AccountFactsArrived(next)).unwrap();
    let at = |seconds: u64| MonotonicInstant::from_nanos(seconds * 1_000_000_000);
    let begun = Event::BeginPlatformList { epoch: AccountEpoch::new(2), now: at(1) };
    let ticket = chat.models.handle(begun).unwrap().fetch_platform.unwrap();
    assert_eq!(runs(&chat, &automatic), None, "it waits");
    let picked = ChatChoice { explicit: Some(key(ModelSource::Byok, "deepseek-byok", "deepseek-v4-pro")), ..automatic };
    assert_eq!(runs(&chat, &picked), Some(Ok(Some(direct.clone()))), "what was picked waits for nothing");
    let saved = ChatChoice { saved: Some(Some(direct.clone())), ..ChatChoice::default() };
    assert_eq!(runs(&chat, &saved), Some(Ok(Some(direct.clone()))), "nor does what was saved");
    assert!(matches!(chat.models.snapshot_for(&saved).default, DefaultResolution::Model(_)));

    let answer = |chat: &mut Chat, ticket, result| {
        let now_utc = UtcTimestamp::from_epoch_millis(5_000);
        chat.models.handle(Event::PlatformCatalogFetched { ticket, now: at(5), now_utc, result }).unwrap()
    };
    // It does not come: what else there is runs, as for an account that never had one.
    let failed = Err(FetchFailure { failure: ListFailure::Server, is_passing: false });
    assert!(answer(&mut chat, ticket, failed).changed);
    assert_eq!(runs(&chat, &ChatChoice::default()), Some(Ok(Some(direct))));
    let ticket = chat.models.ensure_platform_ticket(AccountEpoch::new(2));
    answer(&mut chat, ticket, Ok(list));
    assert_eq!(runs(&chat, &ChatChoice::default()), Some(Ok(Some(platform))));
}
