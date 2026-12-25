//! Models binding: projects the models and session domains into the picker/composer page and
//! checks its sends. A send runs only on the executable target the models domain resolved for the
//! chat; what blocks it is the domain's reason. Only a send with a target
//! reaches the session domain, which submits once and never resends on its own.

use std::collections::BTreeSet;

use codepuppy_account::ServiceAt;
use codepuppy_contracts::entities::IdError;
use codepuppy_contracts::models::{
    EngineModelFacts, EngineModelRef, ModelId, ModelKey, ProviderId, ReasoningVariantId, SendBlockReason,
};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_models::Snapshot as ModelsSnapshot;
use codepuppy_models::catalog_wire::ProviderProtocol;
use codepuppy_models::custom_providers::{
    CustomModelEntryV1, CustomProviderEntryV1, CustomProviderError, CustomProvidersV1, EndpointClash, EndpointPart,
    validate_entry,
};
use codepuppy_models::recovery::RecoveryPage;
use codepuppy_models::{BYOK_ADAPTERS, keyed_byok_providers};
use codepuppy_session::{
    Command as SessionCommand, DomainError, DraftKey, SessionService, Snapshot as SessionSnapshot, SubmissionState,
};
use codepuppy_storage::{CustomProviderCompat, CustomProviderRecordV1, CustomProvidersDocumentV1};
use codepuppy_ui::components::Checked;
use feature_models::{
    ByokProviderRow, CustomProviderField, CustomProviderForm, EndpointProtocol, ModelRow, Readiness, RecoveryLink,
    SendNotice, StoredPart, ViewProps,
};

/// Whether there are models to show: those of an earlier run are, before any engine said what it has.
pub fn readiness(models: &ModelsSnapshot) -> Readiness {
    match models.engine.facts {
        EngineModelFacts::NotReady if models.choices.is_empty() => Readiness::Loading,
        EngineModelFacts::NotReady | EngineModelFacts::Ready(_) => Readiness::Ready,
    }
}

/// The notice the session domain holds for `key`: a refused or unconfirmed last submission. One
/// still on its way has nothing to report.
pub fn submission_notice(session: &SessionSnapshot, key: &DraftKey) -> Option<SendNotice> {
    session.latest_submission(key).and_then(|record| match record.state {
        SubmissionState::Sending => None,
        SubmissionState::Rejected { error } => Some(SendNotice::Rejected(error)),
        SubmissionState::Unconfirmed { cause } => Some(SendNotice::Unconfirmed(cause)),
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
        selected: models.chat_model().cloned(),
        selected_invalid: models.selected_invalid,
        misses_key: models.missing_key.is_some(),
        preflight: models.preflight,
        picker_open,
        draft: key.map_or("", |key| draft_text(session, key)).to_owned(),
        preedit,
        followup,
        notice: transient.or_else(|| key.and_then(|key| submission_notice(session, key))),
        recovery: recovery(models),
        // The picker searches with the window's query; the shell adds it while it is open.
        picker: None,
    }
}

/// Whether a draft can go out now, decided before anything is queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendCheck {
    /// The draft is empty; nothing happens.
    Nothing,
    /// Stopped before the session domain; the draft and the selection are untouched.
    Blocked(SendBlockReason),
    /// It goes out on exactly this model and reasoning variant. Without a model it names none, and the
    /// engine goes on with the one the session has.
    Ready { model: Option<EngineModelRef>, variant: Option<ReasoningVariantId> },
}

/// Checks a send of `draft` from a chat whose model resolved to `models`. Without the models
/// domain's executable target it never reaches the session domain. The reasoning variant is the one
/// resolved for exactly this target: a variant the target does not list was already dropped there.
pub fn check_send(models: &ModelsSnapshot, draft: &str) -> SendCheck {
    if draft.trim().is_empty() {
        return SendCheck::Nothing;
    }
    match models.send_target() {
        Ok(model) => SendCheck::Ready { model: model.map(ModelKey::engine_ref), variant: models.variant.clone() },
        Err(reason) => SendCheck::Blocked(reason),
    }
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

/// The way to the page the models domain names for a blocked send.
fn recovery(models: &ModelsSnapshot) -> Option<RecoveryLink> {
    models.send_recovery_page().map(|page| match page {
        RecoveryPage::Account => RecoveryLink::OpenAccount,
        RecoveryPage::SignIn => RecoveryLink::SignIn,
    })
}

/// The model picker of the models domain's snapshot, filtered by the window's search text.
pub fn picker_props(models: &ModelsSnapshot, query: &str) -> feature_models::PickerProps {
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
        selected: models.chat_model().cloned(),
        query: query.to_owned(),
        variant_choices: models.variant_choices.clone(),
        variant: models.variant.clone(),
        send_block: models.send_block,
        misses_key: models.missing_key.is_some(),
        recovery: recovery(models),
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
        // Which of them have a key, and what the window typed; the shell adds both.
        byok_providers: Vec::new(),
        form: None,
        is_custom_damaged: false,
    }
}

/// Every built-in provider, by whether `keyed` (the engine's ids of the direct providers with a key) has
/// it.
pub fn byok_rows(keyed: &[ProviderId]) -> Vec<ByokProviderRow> {
    let providers = BYOK_ADAPTERS.iter().filter_map(|adapter| ProviderId::new(adapter.id).ok());
    let row = |provider_id: ProviderId| {
        let engine_ids = keyed_byok_providers(&[provider_id.clone()].into(), None);
        ByokProviderRow { configured: engine_ids.iter().any(|id| keyed.contains(id)), provider_id }
    };
    providers.map(row).collect()
}

/// The form that edits `entry`. Its stored key is not part of it: a blank key keeps that one.
pub fn form_of(entry: &CustomProviderEntryV1) -> CustomProviderForm {
    let models: Vec<&str> = entry.models.iter().map(|model| model.id.as_str()).collect();
    CustomProviderForm {
        editing: Some(entry.provider_id.clone()),
        id: entry.provider_id.as_str().to_owned(),
        name: entry.display_name.clone(),
        protocol: typed_protocol(entry.protocol),
        base_url: entry.base_url.clone(),
        model: models.join(", "),
        images: match entry.models.iter().filter(|model| model.image_input).count() {
            0 => Checked::Off,
            seeing if seeing == entry.models.len() => Checked::On,
            _ => Checked::Mixed,
        },
        ..CustomProviderForm::default()
    }
}

/// Gives an open `form`, which is typed over `read`, what its endpoint is `now` wherever nothing else is typed. There it
/// is typed over what is there now; what was typed stays a change of what the user had read.
pub fn follow(form: &mut CustomProviderForm, read: &mut CustomProviderEntryV1, now: &CustomProviderEntryV1) {
    let (was, is) = (form_of(read), form_of(now));
    if form.name == was.name {
        (form.name, read.display_name) = (is.name, now.display_name.clone());
    }
    if form.protocol == was.protocol {
        (form.protocol, read.protocol) = (is.protocol, now.protocol);
    }
    if form.base_url == was.base_url {
        (form.base_url, read.base_url) = (is.base_url, now.base_url.clone());
    }
    if (&form.model, form.images) == (&was.model, was.images) {
        (form.model, form.images, read.models) = (is.model, is.images, now.models.clone());
    }
}

/// `entry` as its key knows it.
pub fn place_of(entry: &CustomProviderEntryV1) -> ServiceAt {
    ServiceAt { provider: entry.provider_id.clone(), address: entry.base_url.clone() }
}

/// The key typed into `form`, if there is one.
pub fn typed_key(form: &CustomProviderForm) -> Option<Redacted<String>> {
    let typed = form.api_key.expose_secret().trim();
    (!typed.is_empty()).then(|| Redacted::new(typed.to_owned()))
}

/// The field a refusal of the models domain is about.
const fn refused_field(error: &CustomProviderError) -> CustomProviderField {
    match error {
        CustomProviderError::InvalidId
        | CustomProviderError::ReservedId(_)
        | CustomProviderError::DuplicateProvider(_)
        | CustomProviderError::UnknownProvider(_)
        | CustomProviderError::NotLoaded
        | CustomProviderError::Unreadable
        | CustomProviderError::Damaged
        | CustomProviderError::Changed(_) => CustomProviderField::Id,
        CustomProviderError::MissingName => CustomProviderField::Name,
        CustomProviderError::BaseUrl(_) => CustomProviderField::BaseUrl,
        CustomProviderError::NoModels | CustomProviderError::DuplicateModel(_) => CustomProviderField::Model,
    }
}

/// The model ids typed into `form`, separated like in the published editor.
pub fn typed_models(form: &CustomProviderForm) -> impl Iterator<Item = &str> {
    form.model.split(|c: char| matches!(c, ',' | '，') || c.is_whitespace()).filter(|id| !id.is_empty())
}

/// The endpoint `form` holds, typed over `read` or as a new one; or the field that is not admitted. A new one without
/// an id gets one from its name that nothing in `list` has and that is none of `taken`, and keeps it. What the form does
/// not say stays as it was read: the switch, the key and, while only some of the models take images, which of them do.
pub fn endpoint_in(
    list: &CustomProvidersV1,
    taken: &BTreeSet<ProviderId>,
    read: Option<&CustomProviderEntryV1>,
    form: &CustomProviderForm,
) -> Result<CustomProviderEntryV1, CustomProviderField> {
    let provider_id = match (&form.editing, form.id.trim()) {
        (Some(editing), _) => editing.clone(),
        (None, "") => ProviderId::new(list.new_id(&form.name, taken)).map_err(|_| CustomProviderField::Id)?,
        (None, id) => ProviderId::new(id).map_err(|_| CustomProviderField::Id)?,
    };
    if form.editing.is_none() && list.contains(&provider_id) {
        return Err(CustomProviderField::Id);
    }
    let mut models = Vec::new();
    for id in typed_models(form) {
        let id = ModelId::new(id).map_err(|_| CustomProviderField::Model)?;
        let image_input = match form.images {
            Checked::On => true,
            Checked::Off => false,
            Checked::Mixed => read.and_then(|entry| entry.model(&id)).is_some_and(|model| model.image_input),
        };
        models.push(CustomModelEntryV1 { id, image_input });
    }
    let entry = CustomProviderEntryV1 {
        provider_id,
        display_name: form.name.trim().to_owned(),
        protocol: match form.protocol {
            EndpointProtocol::OpenAi => ProviderProtocol::OpenAiCompatible,
            EndpointProtocol::Anthropic => ProviderProtocol::AnthropicCompatible,
        },
        base_url: form.base_url.trim().to_owned(),
        models,
        enabled: read.is_none_or(|entry| entry.enabled),
        has_credential: read.is_some_and(|entry| entry.has_credential),
    };
    validate_entry(&entry).map_err(|error| refused_field(&error))?;
    Ok(entry)
}

const fn typed_protocol(protocol: ProviderProtocol) -> EndpointProtocol {
    match protocol {
        ProviderProtocol::OpenAiCompatible => EndpointProtocol::OpenAi,
        ProviderProtocol::AnthropicCompatible => EndpointProtocol::Anthropic,
    }
}

/// What is stored of the parts of an endpoint that were changed elsewhere as well; nothing of one that is gone.
pub fn changed_elsewhere(clash: &EndpointClash) -> Vec<StoredPart> {
    let Some(stored) = &clash.stored else { return Vec::new() };
    let form = form_of(stored);
    let seeing = stored.models.iter().filter(|model| model.image_input).map(|model| model.id.as_str());
    let part = |part: &EndpointPart| match part {
        EndpointPart::Name => StoredPart::Name(form.name.clone()),
        EndpointPart::Protocol => StoredPart::Protocol(form.protocol),
        EndpointPart::BaseUrl => StoredPart::BaseUrl(form.base_url.clone()),
        EndpointPart::Models => StoredPart::Models(form.model.clone()),
        EndpointPart::Images => StoredPart::Images(seeing.clone().collect::<Vec<_>>().join(", ")),
    };
    clash.parts.iter().map(part).collect()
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
/// document has no switch for it) and has a key exactly when `keyed` names it with its address. An
/// endpoint the domain does not admit refuses the whole list: it is never silently dropped.
pub fn custom_list_of(
    document: &CustomProvidersDocumentV1,
    keyed: &BTreeSet<ServiceAt>,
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
        let mut entry = CustomProviderEntryV1 {
            provider_id,
            display_name: record.name.clone(),
            protocol: protocol_of(record.compat),
            base_url: record.base_url.clone(),
            models,
            enabled: true,
            has_credential: false,
        };
        entry.has_credential = keyed.contains(&place_of(&entry));
        entries.push(entry);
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
    use codepuppy_models::custom_providers::CustomProviderEdit;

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

    /// The list of [`stored`] without any key.
    fn unkeyed() -> CustomProvidersV1 {
        custom_list_of(&stored(), &BTreeSet::new()).unwrap()
    }

    /// `list` once `form` is saved while nobody else adds an endpoint, and the endpoint it is about.
    fn list_with(
        list: &CustomProvidersV1,
        form: &CustomProviderForm,
    ) -> Result<(ProviderId, CustomProvidersV1), CustomProviderField> {
        list_beside(list, form, &BTreeSet::new())
    }

    fn list_beside(
        list: &CustomProvidersV1,
        form: &CustomProviderForm,
        taken: &BTreeSet<ProviderId>,
    ) -> Result<(ProviderId, CustomProvidersV1), CustomProviderField> {
        let read = form.editing.as_ref().and_then(|editing| list.get(editing));
        let typed = endpoint_in(list, taken, read, form)?;
        Ok((typed.provider_id.clone(), list.with(read, typed).unwrap()))
    }

    #[test]
    fn a_stored_document_round_trips_through_the_models_list_with_its_keys_from_the_key_table() {
        let mut elsewhere = place_of(&unkeyed().entries()[0]);
        let keyed = [elsewhere.clone()].into();
        let list = custom_list_of(&stored(), &keyed).unwrap();
        let entry = &list.entries()[0];
        assert!(entry.enabled && entry.has_credential && entry.usable());
        assert_eq!(entry.protocol, ProviderProtocol::AnthropicCompatible);
        assert_eq!(entry.models.iter().filter(|model| model.image_input).count(), 1);
        assert_eq!(document_of(&list), stored(), "writing the list back stores the same document");
        assert!(!unkeyed().entries()[0].has_credential, "no key in the table, no key on the endpoint");
        elsewhere.address = String::from("https://moved.example.com/v1");
        let moved = custom_list_of(&stored(), &[elsewhere].into()).unwrap();
        assert!(!moved.entries()[0].has_credential, "a key for another address is none for this one");
    }

    #[test]
    fn an_endpoint_the_models_domain_does_not_admit_refuses_the_whole_list() {
        let mut document = stored();
        document.providers[0].base_url = String::from("http://localhost:11434/v1");
        assert!(matches!(custom_list_of(&document, &BTreeSet::new()), Err(CustomListRefusal::Endpoint(_))));
    }

    #[test]
    fn a_form_changes_what_it_shows_and_nothing_else_of_a_stored_endpoint() {
        let relay = ProviderId::new("relay").unwrap();
        let list = custom_list_of(&stored(), &[place_of(&unkeyed().entries()[0])].into()).unwrap();
        let list = list.apply(CustomProviderEdit::SetEnabled { provider_id: relay.clone(), enabled: false }).unwrap();
        let mut form = form_of(&list.entries()[0]);
        assert_eq!(list_with(&list, &form), Ok((relay.clone(), list.clone())), "an untouched form changes nothing");
        assert_eq!((form.api_key.expose_secret().as_str(), typed_key(&form)), ("", None));

        form.set_text(CustomProviderField::Name, String::from(" 中继 "));
        form.set_text(CustomProviderField::Model, String::from("vision，opus next"));
        form.set_text(CustomProviderField::ApiKey, String::from(" sk-relay "));
        let (provider, next) = list_with(&list, &form).unwrap();
        let entry = next.get(&relay).unwrap();
        assert_eq!((provider, next.entries().len(), entry.display_name.as_str()), (relay, 1, "中继"));
        let models: Vec<_> = entry.models.iter().map(|model| (model.id.as_str(), model.image_input)).collect();
        assert_eq!(models, [("vision", true), ("opus", false), ("next", false)]);
        assert!(!entry.enabled && entry.has_credential, "the switch and the key are not the form's");
        assert_eq!(typed_key(&form).unwrap().expose_secret(), "sk-relay");
        assert!(!format!("{form:?}{:?}", document_of(&next)).contains("sk-relay"), "the key goes nowhere else");
    }

    #[test]
    fn an_open_form_follows_its_endpoint_except_where_something_is_typed() {
        let before = unkeyed().entries()[0].clone();
        let mut now = before.clone();
        (now.display_name, now.base_url) = (String::from("Theirs"), String::from("https://moved.example.com/v1"));
        now.models.truncate(1);
        let (mut form, mut typed) = (form_of(&before), form_of(&before));
        let mut read = before.clone();
        follow(&mut form, &mut read, &now);
        assert_eq!(read, now, "it is typed over what is there now");
        assert_eq!(form, form_of(&now));
        typed.set_text(CustomProviderField::Name, String::from("Mine"));
        typed.set_text(CustomProviderField::ApiKey, String::from("sk-mine"));
        let mut read = before.clone();
        follow(&mut typed, &mut read, &now);
        assert_eq!((&read.display_name, &read.base_url), (&before.display_name, &now.base_url), "a name both changed");
        let mine = CustomProviderForm { name: String::from("Mine"), api_key: typed.api_key.clone(), ..form };
        assert_eq!((typed.api_key.expose_secret().as_str(), &typed), ("sk-mine", &mine));
    }

    #[test]
    fn what_the_models_of_an_endpoint_can_do_is_said_of_all_of_them_or_left_as_it_is() {
        let list = unkeyed();
        let mut form = form_of(&list.entries()[0]);
        assert_eq!(form.images, Checked::Mixed, "one of the two reads images");
        let seeing = |form: &CustomProviderForm| -> Vec<bool> {
            let (provider, next) = list_with(&list, form).unwrap();
            next.get(&provider).unwrap().models.iter().map(|model| model.image_input).collect()
        };
        form.set_images(true);
        assert_eq!(seeing(&form), [true, true]);
        form.set_images(false);
        assert_eq!(seeing(&form), [false, false]);
    }

    #[test]
    fn a_new_endpoint_without_an_id_gets_one_from_its_name() {
        let list = unkeyed();
        let mut form = CustomProviderForm { name: String::from("Relay"), ..form_of(&list.entries()[0]) };
        (form.editing, form.id) = (None, String::new());
        let (provider, next) = list_with(&list, &form).unwrap();
        assert_eq!((provider.as_str(), next.entries().len()), ("relay-2", 2));
        form.id = String::from("mine");
        assert_eq!(list_with(&list, &form).unwrap().0.as_str(), "mine", "one that was typed is the user's");
        form.id = String::new();
        let taken = [ProviderId::new("relay-2").unwrap()].into();
        let given = list_beside(&list, &form, &taken).unwrap().0;
        assert_eq!(given.as_str(), "relay-3", "another window is adding relay-2");
        form.editing = Some(given.clone());
        assert_eq!(list_with(&list, &form).unwrap().0, given, "it keeps the one it was given");
    }

    #[test]
    fn a_refused_form_names_the_field_that_has_to_change() {
        use CustomProviderField::{BaseUrl, Id, Model, Name};
        let list = unkeyed();
        let mut form = CustomProviderForm::default();
        for (field, text) in
            [(Id, "lab"), (Name, "Lab"), (BaseUrl, "https://lab.example.com/v1"), (Model, "large, small")]
        {
            form.set_text(field, text.to_owned());
        }
        assert_eq!(list_with(&list, &form).unwrap().1.entries().len(), 2);
        for (field, text) in [
            (Id, "relay"),
            (Id, "codepuppy"),
            (Name, " "),
            (BaseUrl, "not a url"),
            (BaseUrl, "http://lab.example.com/v1"),
            (Model, " , "),
            (Model, "large large"),
        ] {
            let mut refused = form.clone();
            refused.set_text(field, text.to_owned());
            assert_eq!(list_with(&list, &refused), Err(field), "{field:?} {text:?}");
        }
    }

    #[test]
    fn only_a_block_the_account_page_can_lift_offers_the_way_there() {
        use SendBlockReason::{NoModel, Preflight, Selected};
        use codepuppy_contracts::models::PreflightBlockReason::{
            ByokNotRegistered, NotReady, NothingUsable, PlatformNeedsLogin,
        };
        use codepuppy_contracts::models::SelectedInvalidReason::{NeedsCredit, NeedsLogin, ProviderGone};
        let mut models = ModelsSnapshot::initial(codepuppy_contracts::entities::AccountEpoch::new(1));
        for (block, offered) in [
            (None, None),
            (Some(NoModel), None),
            (Some(Selected(NeedsLogin)), Some(RecoveryLink::OpenAccount)),
            (Some(Selected(NeedsCredit)), Some(RecoveryLink::OpenAccount)),
            (Some(Selected(ProviderGone)), None),
            (Some(Preflight(PlatformNeedsLogin)), Some(RecoveryLink::SignIn)),
            (Some(Preflight(NothingUsable)), Some(RecoveryLink::SignIn)),
            (Some(Preflight(NotReady)), None),
            (Some(Preflight(ByokNotRegistered)), None),
        ] {
            models.send_block = block;
            assert_eq!((recovery(&models), picker_props(&models, "").recovery), (offered, offered), "{block:?}");
        }
    }
}
