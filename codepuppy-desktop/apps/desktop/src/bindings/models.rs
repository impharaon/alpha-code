//! Models binding: projects the models and session domains into the picker/composer page and
//! forwards its actions. A send runs only on the models domain's published executable target;
//! without one it stops with the domain's block reason. Only a send with a target reaches the
//! session domain, which submits once and never resends on its own.

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, SessionId};
use codepuppy_contracts::models::{EngineModelFacts, ModelId, PreflightBlockReason, ProviderId, SendBlockReason};
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_models::Snapshot as ModelsSnapshot;
use codepuppy_models::catalog_wire::ProviderProtocol;
use codepuppy_models::custom_providers::{
    CustomModelEntryV1, CustomProviderEntryV1, CustomProviderError, CustomProvidersV1,
};
use codepuppy_session::{
    Command as SessionCommand, DomainError, DraftKey, PromptOrigin, ReconcileOutcome, SessionService,
    Snapshot as SessionSnapshot, SubmissionState, SubmitOutcome,
};
use codepuppy_storage::{CustomProviderCompat, CustomProviderRecordV1, CustomProvidersDocumentV1};
use feature_models::{ModelRow, Readiness, SendNotice, ViewProps};

pub fn readiness(models: &ModelsSnapshot) -> Readiness {
    match models.engine.facts {
        EngineModelFacts::NotReady => Readiness::Loading,
        EngineModelFacts::Ready(_) => Readiness::Ready,
    }
}

/// The notice the session domain holds for `key`: a refused or unconfirmed last submission.
pub fn submission_notice(session: &SessionSnapshot, key: &DraftKey) -> Option<SendNotice> {
    session.latest_submission(key).map(|record| match record.state {
        SubmissionState::Rejected { error } => SendNotice::Rejected(error),
        SubmissionState::Unconfirmed { cause } => SendNotice::Unconfirmed(cause),
    })
}

/// The draft of `key`, verbatim, or empty.
pub fn draft_text<'a>(session: &'a SessionSnapshot, key: &DraftKey) -> &'a str {
    session.drafts.get(key).map_or("", |draft| draft.text.as_str())
}

/// Page props. `transient` is the window's notice for a send that never reached the session
/// domain (blocked by preflight, or no engine); otherwise the session domain's notice shows. A
/// window without a chat workspace (`key` absent) shows an empty draft.
pub fn props(
    models: &ModelsSnapshot,
    session: &SessionSnapshot,
    key: Option<&DraftKey>,
    followup: PromptDelivery,
    picker_open: bool,
    preedit: Option<String>,
    transient: Option<SendNotice>,
) -> ViewProps {
    ViewProps {
        readiness: readiness(models),
        rows: models
            .choices
            .iter()
            .map(|choice| ModelRow {
                key: choice.key.clone(),
                name: choice.name.clone(),
                selectable: choice.selectable,
            })
            .collect(),
        selected: models.selected.clone(),
        selected_invalid: models.selected_invalid,
        preflight: models.preflight,
        picker_open,
        draft: key.map_or("", |key| draft_text(session, key)).to_owned(),
        preedit,
        followup,
        notice: transient.or_else(|| key.and_then(|key| submission_notice(session, key))),
        // The picker searches with the window's query; the shell adds it while it is open.
        picker: None,
    }
}

/// Where a send goes and how it is delivered.
#[derive(Clone, Copy, Debug)]
pub struct SendTarget<'a> {
    pub key: &'a DraftKey,
    pub directory: &'a CanonicalDirectory,
    pub delivery: PromptDelivery,
}

/// What a send did, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendResult {
    /// The draft is empty; nothing happened.
    Nothing,
    /// Stopped before the session domain; the draft and the selection are untouched.
    Stopped(SendNotice),
    /// The session domain handled it; its snapshot carries any refusal or open question.
    Submitted {
        /// The session of an admitted submission (minted with it when the draft had none);
        /// `None` when it was refused or is unconfirmed.
        admitted: Option<SessionId>,
    },
}

/// Sends the draft of `target.key`. The models domain's executable target decides first; without
/// one the send never reaches the transport. A send with a target is submitted once by the session
/// domain, on exactly that model.
pub fn send(
    models: &ModelsSnapshot,
    session: &mut SessionService,
    target: SendTarget<'_>,
    prompts: Option<&dyn codepuppy_session::Ports>,
    ids: &dyn IdMintPort,
) -> Result<SendResult, DomainError> {
    if draft_text(session.snapshot(), target.key).trim().is_empty() {
        return Ok(SendResult::Nothing);
    }
    let Some(model) = models.executable_target.as_ref() else {
        // The domain publishes a block with every missing target; a missing one is "not known yet".
        let reason = models.send_block.unwrap_or(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
        return Ok(SendResult::Stopped(SendNotice::Blocked(reason)));
    };
    let Some(prompts) = prompts else { return Ok(SendResult::Stopped(SendNotice::EngineOffline)) };
    // The reasoning variant the models domain resolved for exactly this target goes with it; a
    // variant the target does not list was already dropped there.
    session.apply(SessionCommand::SetDraftModel {
        key: target.key.clone(),
        model: Some(model.engine_ref()),
        variant: models.variant.clone(),
    })?;
    let origin = PromptOrigin::for_followup(target.delivery);
    let outcome = session.submit_prompt(target.key, target.directory.clone(), origin, prompts, ids)?;
    let admitted = match outcome {
        SubmitOutcome::Admitted { session_id, .. } => session_id,
        SubmitOutcome::Rejected { .. } | SubmitOutcome::Unconfirmed { .. } => None,
    };
    Ok(SendResult::Submitted { admitted })
}

/// What a read-only reconciliation found, and the session the submission was sent to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reconciled {
    pub outcome: ReconcileOutcome,
    /// The session the reconciled submission addressed (minted with it for a new chat).
    pub session: Option<SessionId>,
}

/// Read-only check of the last unconfirmed submission of `key`. Never resends.
pub fn reconcile(
    session: &mut SessionService,
    key: &DraftKey,
    prompts: Option<&dyn codepuppy_session::Ports>,
) -> Result<Option<Reconciled>, DomainError> {
    let Some(prompts) = prompts else { return Ok(None) };
    let Some(message_id) = session.snapshot().latest.get(key).cloned() else { return Ok(None) };
    let addressed =
        session.snapshot().submissions.get(&message_id).and_then(|record| record.submission.session_id.clone());
    let upcast: &dyn codepuppy_session::PromptReconcilePort = prompts;
    let outcome = session.reconcile(&message_id, upcast)?;
    Ok(Some(Reconciled { outcome, session: addressed }))
}

/// Appends typed text to the draft of `key`.
pub fn append_draft(session: &mut SessionService, key: &DraftKey, typed: &str) -> Result<(), DomainError> {
    let text = format!("{}{typed}", draft_text(session.snapshot(), key));
    session.apply(SessionCommand::EditDraft { key: key.clone(), text }).map(|_| ())
}

/// Removes the last character of the draft of `key`.
pub fn delete_backward(session: &mut SessionService, key: &DraftKey) -> Result<(), DomainError> {
    let mut text = draft_text(session.snapshot(), key).to_owned();
    if text.pop().is_none() {
        return Ok(());
    }
    session.apply(SessionCommand::EditDraft { key: key.clone(), text }).map(|_| ())
}

/// The model picker of the models domain's snapshot, filtered by the window's search text.
pub fn picker_props(models: &ModelsSnapshot, query: &str) -> feature_models::PickerProps {
    use codepuppy_models::recovery::{ModelRecoveryAction, selected_recovery};
    let recovery = models.selected_invalid.map(selected_recovery).and_then(|action| match action {
        ModelRecoveryAction::ShowAccountState | ModelRecoveryAction::ShowExistingBillingEntry => {
            Some(feature_models::RecoveryLink::OpenAccount)
        }
        ModelRecoveryAction::PromptLoginKeepInput | ModelRecoveryAction::GuideLoginOrByokSetup => {
            Some(feature_models::RecoveryLink::SignIn)
        }
        _ => None,
    });
    feature_models::PickerProps {
        readiness: readiness(models),
        rows: models
            .choices
            .iter()
            .map(|choice| feature_models::PickerRow {
                key: choice.key.clone(),
                name: choice.name.clone(),
                unavailable: choice.unavailable,
                image_input: choice.traits.as_ref().is_some_and(|traits| traits.image_input),
                reasoning: choice.traits.as_ref().is_some_and(|traits| traits.reasoning),
            })
            .collect(),
        selected: models.selected.clone(),
        query: query.to_owned(),
        variant_choices: models.variant_choices.clone(),
        variant: models.variant.clone(),
        send_block: models.send_block,
        recovery,
        custom_providers: models
            .custom_providers
            .as_ref()
            .map(|providers| {
                providers
                    .entries()
                    .iter()
                    .map(|entry| feature_models::CustomProviderRow {
                        provider_id: entry.provider_id.clone(),
                        display_name: entry.display_name.clone(),
                        enabled: entry.enabled,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Why a stored custom endpoint document cannot become the models domain's list.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomListRefusal {
    #[error("a stored provider or model id is not an id")]
    Id(#[from] IdError),
    #[error(transparent)]
    Endpoint(#[from] CustomProviderError),
}

const fn protocol_of(compat: CustomProviderCompat) -> ProviderProtocol {
    match compat {
        CustomProviderCompat::Openai => ProviderProtocol::OpenAiCompatible,
        CustomProviderCompat::Anthropic => ProviderProtocol::AnthropicCompatible,
    }
}

const fn compat_of(protocol: ProviderProtocol) -> CustomProviderCompat {
    match protocol {
        ProviderProtocol::OpenAiCompatible => CustomProviderCompat::Openai,
        ProviderProtocol::AnthropicCompatible => CustomProviderCompat::Anthropic,
    }
}

/// The models domain's list of the stored document. Every stored endpoint starts enabled (the
/// document has no switch for it) and has a key exactly when the BYOK key table holds one for its
/// id. An endpoint the domain does not admit refuses the whole list: it is never silently dropped.
pub fn custom_list_of(
    document: &CustomProvidersDocumentV1,
    keyed: &[ProviderId],
) -> Result<CustomProvidersV1, CustomListRefusal> {
    let mut entries = Vec::with_capacity(document.providers.len());
    for record in &document.providers {
        let provider_id = ProviderId::new(record.id.clone())?;
        let mut models = Vec::with_capacity(record.models.len());
        for model in &record.models {
            models.push(CustomModelEntryV1 {
                id: ModelId::new(model.clone())?,
                image_input: record.image_input.contains(model),
            });
        }
        entries.push(CustomProviderEntryV1 {
            has_credential: keyed.contains(&provider_id),
            provider_id,
            display_name: record.name.clone(),
            protocol: protocol_of(record.compat),
            base_url: record.base_url.clone(),
            models,
            enabled: true,
        });
    }
    Ok(CustomProvidersV1::new(entries)?)
}

/// The document the published writer stores for `list`, in the user's order. Whether an endpoint
/// is switched off and whether it has a key are not part of the document: the key lives in the
/// BYOK key table and the published format has no switch.
pub fn document_of(list: &CustomProvidersV1) -> CustomProvidersDocumentV1 {
    CustomProvidersDocumentV1 {
        providers: list
            .entries()
            .iter()
            .map(|entry| CustomProviderRecordV1 {
                id: entry.provider_id.as_str().to_owned(),
                name: entry.display_name.clone(),
                compat: compat_of(entry.protocol),
                base_url: entry.base_url.clone(),
                models: entry.models.iter().map(|model| model.id.as_str().to_owned()).collect(),
                image_input: entry
                    .models
                    .iter()
                    .filter(|model| model.image_input)
                    .map(|model| model.id.as_str().to_owned())
                    .collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn stored() -> CustomProvidersDocumentV1 {
        CustomProvidersDocumentV1 {
            providers: vec![CustomProviderRecordV1 {
                id: String::from("relay"),
                name: String::from("Relay"),
                compat: CustomProviderCompat::Anthropic,
                base_url: String::from("https://relay.example.com/v1"),
                models: vec![String::from("opus"), String::from("vision")],
                image_input: vec![String::from("vision")],
            }],
        }
    }

    #[test]
    fn a_stored_document_round_trips_through_the_models_list_with_its_keys_from_the_key_table() {
        let keyed = [ProviderId::new("relay").unwrap()];
        let list = custom_list_of(&stored(), &keyed).unwrap();
        let entry = &list.entries()[0];
        assert!(entry.enabled && entry.has_credential && entry.usable());
        assert_eq!(entry.protocol, ProviderProtocol::AnthropicCompatible);
        assert_eq!(entry.models.iter().filter(|model| model.image_input).count(), 1);
        assert_eq!(document_of(&list), stored(), "writing the list back stores the same document");
        let unkeyed = custom_list_of(&stored(), &[]).unwrap();
        assert!(!unkeyed.entries()[0].has_credential, "no key in the table, no key on the endpoint");
    }

    #[test]
    fn an_endpoint_the_models_domain_does_not_admit_refuses_the_whole_list() {
        let mut document = stored();
        document.providers[0].base_url = String::from("http://localhost:11434/v1");
        assert!(matches!(custom_list_of(&document, &[]), Err(CustomListRefusal::Endpoint(_))));
    }
}
