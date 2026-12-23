//! The service merges inputs and publishes one snapshot (AC-04, AC-07): settings, picker and
//! preflight all read the same decision; a kept selection is explained, never revoked.

use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, ModelSource, PreflightBlockReason, ResolvedModel,
    SelectedInvalidReason, SendBlockReason,
};

use super::{PLATFORM, catalog, engine_with_ds, engine_with_proxy, mid, mref, pid};
use crate::recovery::ModelRecoveryAction;
use crate::resolve::send_verdict;
use crate::service::{AccountFacts, CatalogFacts, ModelsService};
use crate::{CatalogError, Command, DomainError, EngineModelsSnapshot, Ports, RegistrationSource, Snapshot};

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
    AccountFacts { epoch: AccountEpoch::new(epoch), logged_in, account_usable, verified }
}

fn catalog_facts(configured: &[&str], local_keyed: &[&str]) -> CatalogFacts {
    CatalogFacts {
        platform_provider_id: Some(pid(PLATFORM)),
        catalog: Some(catalog()),
        configured_providers: configured.iter().map(|p| pid(p)).collect(),
        local_keyed_byok_providers: local_keyed.iter().map(|p| pid(p)).collect(),
    }
}

fn key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
    ModelKey { source, provider_id: pid(provider), model_id: mid(model) }
}

fn service(answer: Result<EngineModelsSnapshot, CatalogError>) -> (ModelsService, Recorded) {
    let source = Recorded::new(answer);
    (ModelsService::new(Box::new(source.clone()), AccountEpoch::new(1)), source)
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
    let snapshot = models.apply(Command::Select(key(ModelSource::Platform, PLATFORM, "claude-sonnet-5"))).unwrap();
    assert_eq!(snapshot.default, DefaultResolution::Wait);
    assert_eq!(snapshot.selected_invalid, None, "a platform selection is not suspended before the account is known");
    assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
    // A vanished custom provider does not depend on the account and is still reported.
    let snapshot = models.apply(Command::Select(key(ModelSource::Custom, "my-endpoint", "x"))).unwrap();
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
    let snapshot = models.apply(Command::Select(key(ModelSource::Platform, PLATFORM, "claude-sonnet-5"))).unwrap();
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
    let snapshot = models.apply(Command::Select(sonnet.clone())).unwrap();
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
    assert_eq!(verdicts(models.apply(Command::Select(sonnet.clone())).unwrap()), (None, None, waiting));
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
    let snapshot = models.apply(Command::Select(byok.clone())).unwrap();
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
    assert_eq!(models.apply(Command::Select(custom.clone())).unwrap().selected_invalid, None);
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
    let snapshot = models.replace_source(Box::new(replay)).unwrap();
    assert_eq!(snapshot.engine, facts(3, engine_with_ds()));
    // A source reporting an older generation is refused and leaves facts unknown, not stale.
    let older = Recorded::new(Ok(facts(1, engine_with_proxy())));
    assert_eq!(models.replace_source(Box::new(older)), Err(DomainError::StaleGeneration));
    assert_eq!(models.snapshot().engine.facts, EngineModelFacts::NotReady);
    assert_eq!(models.snapshot().preflight, Some(PreflightBlockReason::NotReady));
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
    let snapshot = models.apply(Command::Select(custom.clone())).unwrap();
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
    let snapshot = models.apply(Command::Select(platform.clone())).unwrap();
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
fn paid_service(models: Vec<EngineModelRef>) -> (ModelsService, Recorded) {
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
    let snapshot = models.apply(Command::Select(own.clone())).unwrap();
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
    let snapshot = models.apply(Command::Select(own.clone())).unwrap();
    assert_eq!((&snapshot.missing_key, snapshot.send_block), (&None, waiting), "nobody read the keys yet");

    let snapshot = models.apply(keys(&["deepseek"])).unwrap();
    assert_eq!(snapshot.missing_key, Some(pid("zhipuai")), "no engine is needed to know that");
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));
    let snapshot = models.apply(keys(&["zhipuai"])).unwrap();
    assert_eq!((&snapshot.missing_key, snapshot.send_block), (&None, waiting), "#686: waiting is no refusal");
    assert!(offers(snapshot, &own), "#595: offered before any engine registered it");

    // What is no built-in provider is not judged by its keys.
    for other in ["openrouter-byok", "my-endpoint", PLATFORM] {
        let snapshot = models.apply(Command::Select(key(ModelSource::Custom, other, "x"))).unwrap();
        assert_eq!(snapshot.missing_key, None, "{other}");
    }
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
    // Not even the user's own default runs on a key that is gone.
    let preferred = Some(mref("deepseek-byok", "deepseek-chat"));
    let snapshot = models.apply(Command::PreferenceChanged(preferred)).unwrap();
    assert_eq!(default_id(snapshot), Some("glm-4.5-air"));
    let snapshot = models.apply(keys(&[])).unwrap();
    assert_eq!(snapshot.default, DefaultResolution::Wait, "all the engine registered needs a key that is gone");
    assert_eq!(snapshot.preflight_recovery(), Some(ModelRecoveryAction::GuideLoginOrByokSetup));
    // With a key there is something to use, whether or not the engine heard of it.
    source.set(Ok(facts(2, Vec::new())));
    models.refresh().unwrap();
    let snapshot = models.apply(keys(&["minimax"])).unwrap();
    assert_eq!(snapshot.send_block, Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady)));
}
