//! Models binding: projects the models and session domains into the picker/composer page and
//! forwards its actions. A send runs only on the models domain's published executable target;
//! without one it stops with the domain's block reason. Only a send with a target reaches the
//! session domain, which submits once and never resends on its own.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::models::{EngineModelFacts, PreflightBlockReason, SendBlockReason};
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_models::Snapshot as ModelsSnapshot;
use codepuppy_session::{
    Command as SessionCommand, DomainError, DraftKey, PromptOrigin, ReconcileOutcome, SessionService,
    Snapshot as SessionSnapshot, SubmissionState, SubmitOutcome,
};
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendResult {
    /// The draft is empty; nothing happened.
    Nothing,
    /// Stopped before the session domain; the draft and the selection are untouched.
    Stopped(SendNotice),
    /// The session domain handled it; its snapshot carries any refusal or open question.
    Submitted { admitted: bool },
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
    session.apply(SessionCommand::SetDraftModel {
        key: target.key.clone(),
        model: Some(model.engine_ref()),
        variant: None,
    })?;
    let origin = PromptOrigin::for_followup(target.delivery);
    let outcome = session.submit_prompt(target.key, target.directory.clone(), origin, prompts, ids)?;
    Ok(SendResult::Submitted { admitted: matches!(outcome, SubmitOutcome::Admitted { .. }) })
}

/// Read-only check of the last unconfirmed submission of `key`. Never resends.
pub fn reconcile(
    session: &mut SessionService,
    key: &DraftKey,
    prompts: Option<&dyn codepuppy_session::Ports>,
) -> Result<Option<ReconcileOutcome>, DomainError> {
    let Some(prompts) = prompts else { return Ok(None) };
    let Some(message_id) = session.snapshot().latest.get(key).cloned() else { return Ok(None) };
    let upcast: &dyn codepuppy_session::PromptReconcilePort = prompts;
    session.reconcile(&message_id, upcast).map(Some)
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
