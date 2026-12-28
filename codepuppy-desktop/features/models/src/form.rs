//! The form a custom endpoint is added or edited with, and the one that takes the key of a built-in
//! provider (T14). A window has one of them open at a time and owns what was typed. The models domain
//! decides whether it is an endpoint, and the host saves it. A key is only ever shown as dots: no node of
//! this page holds it.

use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_ui::components::Checked;
use codepuppy_ui::{Choice, Message, Node, UiIntent};

use crate::picker::PickerAction;

/// Command ids of the form's own buttons. They belong to this page and have no keybind.
pub const SAVE_CUSTOM_PROVIDER_COMMAND: &str = "models.custom.save";
pub const CANCEL_CUSTOM_PROVIDER_COMMAND: &str = "models.custom.cancel";
pub const SAVE_BYOK_KEY_COMMAND: &str = "models.byok.save";

const FORM_KEY: &str = "models/custom-form";
const PROTOCOL_KEY: &str = "models/custom-protocol";
/// Keys of two fields of the dialog: which interface the endpoint has, and whether its models read images.
pub(crate) const DIALOG_PROTOCOL_KEY: &str = "models/provider-protocol";
pub(crate) const IMAGES_KEY: &str = "models/custom-images-field";
const PROTOCOL_OPTION_KEY: &str = "models/custom-protocol-option";
const PROBLEM_KEY: &str = "models/custom-problem";
const BUTTONS_KEY: &str = "models/custom-buttons";
const SAVE_KEY: &str = "models/custom-save";
const CANCEL_KEY: &str = "models/custom-cancel";
const BYOK_FORM_KEY: &str = "models/byok-form";
const BYOK_PROVIDER_KEY: &str = "models/byok-provider";
const BYOK_BUTTONS_KEY: &str = "models/byok-buttons";
const BYOK_SAVE_KEY: &str = "models/byok-save";
const BYOK_CANCEL_KEY: &str = "models/byok-cancel";

/// What stands for one character of a typed key.
const KEY_DOT: &str = "•";

/// A text field of the custom endpoint form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CustomProviderField {
    Id,
    Name,
    BaseUrl,
    /// The model ids the endpoint serves, separated by commas or spaces.
    Model,
    ApiKey,
}

impl CustomProviderField {
    pub const ALL: [CustomProviderField; 5] = [Self::Id, Self::Name, Self::BaseUrl, Self::Model, Self::ApiKey];

    /// Accessibility key of the field; the shell routes typed text to it while focused.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Id => "models/custom-id",
            Self::Name => "models/custom-name",
            Self::BaseUrl => "models/custom-url",
            Self::Model => "models/custom-model",
            Self::ApiKey => "models/custom-key",
        }
    }

    /// The field keyed `key`.
    pub fn from_key(key: &str) -> Option<CustomProviderField> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    pub const fn label(self) -> Message {
        match self {
            Self::Id => Message::ModelsCustomIdLabel,
            Self::Name => Message::ModelsCustomNameLabel,
            Self::BaseUrl => Message::ModelsCustomUrlLabel,
            Self::Model => Message::ModelsCustomModelLabel,
            Self::ApiKey => Message::ModelsCustomKeyLabel,
        }
    }
}

/// The request protocol the endpoint speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EndpointProtocol {
    #[default]
    OpenAi,
    Anthropic,
}

impl EndpointProtocol {
    pub const ALL: [EndpointProtocol; 2] = [Self::OpenAi, Self::Anthropic];

    pub const fn label(self) -> Message {
        match self {
            Self::OpenAi => Message::ModelsCustomProtocolOpenAi,
            Self::Anthropic => Message::ModelsCustomProtocolAnthropic,
        }
    }
}

/// What is stored of a part of the form that was changed elsewhere as well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredPart {
    Name(String),
    Protocol(EndpointProtocol),
    BaseUrl(String),
    Models(String),
    /// Those of the models that read images.
    Images(String),
}

impl StoredPart {
    /// Key of the field it is in.
    pub const fn field(&self) -> &'static str {
        match self {
            Self::Name(_) => CustomProviderField::Name.key(),
            Self::Protocol(_) => DIALOG_PROTOCOL_KEY,
            Self::BaseUrl(_) => CustomProviderField::BaseUrl.key(),
            Self::Models(_) => CustomProviderField::Model.key(),
            Self::Images(_) => IMAGES_KEY,
        }
    }
}

/// Why the last save of the form did not work. What was typed stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormProblem {
    /// The models domain does not admit what this field holds.
    Refused(CustomProviderField),
    /// The endpoint or its key could not be stored, for this reason.
    NotSaved(Message),
    /// The endpoint may be stored; the list shows whether it is.
    Unconfirmed,
    /// These parts were changed elsewhere as well, so nothing was stored; none of them when the endpoint was removed.
    /// The next save is of what the form says.
    Changed(Vec<StoredPart>),
}

impl FormProblem {
    /// What is said of a change that was made elsewhere.
    pub(crate) const fn changed(elsewhere: &[StoredPart]) -> Message {
        if elsewhere.is_empty() { Message::ModelsCustomGone } else { Message::ModelsCustomClash }
    }
}

/// Revision of the address and key shown when the form was drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FormSeen {
    pub address: u64,
    pub key: u64,
}

/// What a window typed into the open form and has not saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomProviderForm {
    /// It adds a provider and asks which one, instead of taking a key of one or changing an endpoint.
    pub is_adding: bool,
    /// The provider whose key the form takes, and nothing else; `None` for a custom endpoint.
    pub built_in: Option<ProviderId>,
    /// The endpoint being edited; `None` adds a new one. Its id stays: the key and the engine know it
    /// by that.
    pub editing: Option<ProviderId>,
    pub id: String,
    pub name: String,
    pub protocol: EndpointProtocol,
    pub base_url: String,
    pub model: String,
    /// Whether the models read images: the stored ones, and [`Checked::Mixed`] says it of some of them.
    pub images: Checked,
    /// A new key. Blank keeps the one that is stored, which goes along to another address.
    pub api_key: Redacted<String>,
    /// The endpoint got another key since the form was opened. That one was not given for an address typed here.
    pub is_behind: bool,
    /// The revision of address and key shown when this form was drawn.
    pub seen: FormSeen,
    /// The save that has exactly this text on its way; none once the text changed since.
    pub saving: Option<u64>,
    pub problem: Option<FormProblem>,
}

impl CustomProviderForm {
    /// The form that adds a key of `provider`, or a custom endpoint while there is no such provider.
    pub fn adding(provider: Option<ProviderId>) -> Self {
        Self { is_adding: true, built_in: provider, ..Self::default() }
    }

    /// The form that takes the key of the built-in provider `provider`.
    pub fn for_key_of(provider: ProviderId) -> Self {
        Self { built_in: Some(provider), ..Self::default() }
    }

    pub fn text(&self, field: CustomProviderField) -> &str {
        match field {
            CustomProviderField::Id => &self.id,
            CustomProviderField::Name => &self.name,
            CustomProviderField::BaseUrl => &self.base_url,
            CustomProviderField::Model => &self.model,
            CustomProviderField::ApiKey => self.api_key.expose_secret(),
        }
    }

    /// Takes what the user typed. The id of an endpoint that exists does not change, and a built-in
    /// provider has nothing but its key.
    pub fn set_text(&mut self, field: CustomProviderField, text: String) {
        match field {
            field if self.built_in.is_some() && field != CustomProviderField::ApiKey => return,
            CustomProviderField::Id if self.editing.is_some() => return,
            CustomProviderField::Id => self.id = text,
            CustomProviderField::Name => self.name = text,
            CustomProviderField::BaseUrl => self.base_url = text,
            CustomProviderField::Model => self.model = text,
            CustomProviderField::ApiKey => self.api_key = Redacted::new(text),
        }
        self.changed();
    }

    /// Whether the form still has exactly what save `seq` stores: of the key of `built_in`, or of a
    /// custom endpoint without one.
    pub fn is_saving(&self, built_in: Option<&ProviderId>, seq: u64) -> bool {
        self.built_in.as_ref() == built_in && self.saving == Some(seq)
    }

    pub fn set_protocol(&mut self, protocol: EndpointProtocol) {
        self.protocol = protocol;
        self.changed();
    }

    /// The models read images, or none of them does.
    pub fn set_images(&mut self, on: bool) {
        self.images = if on { Checked::On } else { Checked::Off };
        self.changed();
    }

    /// What is added is a key of `provider`, or a custom endpoint. A key that was typed for another one goes.
    pub fn choose(&mut self, provider: Option<ProviderId>) {
        self.built_in = provider;
        self.api_key = Redacted::default();
        self.changed();
    }

    /// Whether `field` differs from `baseline` (or is non-empty when `baseline` is absent or `ApiKey`).
    pub fn differs_from(&self, baseline: Option<&Self>, field: CustomProviderField) -> bool {
        match (baseline, field) {
            (_, CustomProviderField::ApiKey) => !self.api_key.expose_secret().is_empty(),
            (Some(was), _) => self.text(field) != was.text(field),
            (None, _) => !self.text(field).is_empty(),
        }
    }

    /// Dirty flags `[Id, Name, BaseUrl, Models, ApiKey, Protocol, Images]` relative to `baseline`.
    pub fn dirty_flags(&self, baseline: Option<&Self>) -> [bool; 7] {
        [
            self.differs_from(baseline, CustomProviderField::Id),
            self.differs_from(baseline, CustomProviderField::Name),
            self.differs_from(baseline, CustomProviderField::BaseUrl),
            self.differs_from(baseline, CustomProviderField::Model),
            self.differs_from(baseline, CustomProviderField::ApiKey),
            baseline.is_none_or(|w| w.protocol != self.protocol),
            baseline.is_none_or(|w| w.images != self.images),
        ]
    }

    /// Merges allowed `[Name, Protocol, BaseUrl, Models, Images]` parts from `is`, bumping `seen.address` on URL change.
    pub fn apply_parts_from(
        &mut self,
        is: Self,
        [name, protocol, base_url, models, images]: [bool; 5],
    ) -> (bool, bool) {
        let mut next = self.clone();
        if name {
            next.name = is.name;
        }
        if protocol {
            next.protocol = is.protocol;
        }
        if base_url {
            next.base_url = is.base_url;
        }
        if models {
            next.model = is.model;
        }
        if images {
            next.images = is.images;
        }
        if *self == next {
            return (false, false);
        }
        let probe_stale = (&self.base_url, self.protocol, &self.model) != (&next.base_url, next.protocol, &next.model);
        if self.base_url != next.base_url {
            next.seen.address += 1;
        }
        *self = next;
        (true, probe_stale)
    }

    /// Updates form fields after a concurrent clash while preserving typed key, `is_behind` and advancing `seen.address`.
    pub fn apply_clash(&mut self, clashed: Self) {
        let mut seen = self.seen;
        if clashed.base_url != self.base_url {
            seen.address += 1;
        }
        let (api_key, is_behind) = (std::mem::take(&mut self.api_key), self.is_behind);
        *self = Self { api_key, is_behind, seen, ..clashed };
    }

    /// Takes what the user typed and returns `Some(differs_from_baseline)` when `field` is editable.
    pub fn accept_text_edit(
        &mut self,
        field: CustomProviderField,
        text: String,
        baseline: Option<&Self>,
    ) -> Option<bool> {
        if (self.built_in.is_some() && field != CustomProviderField::ApiKey)
            || (field == CustomProviderField::Id && self.editing.is_some())
        {
            return None;
        }
        self.set_text(field, text);
        Some(self.differs_from(baseline, field))
    }

    /// Marks that an external key change arrived for the service edited by this form.
    pub const fn note_key_behind(&mut self) {
        self.is_behind = true;
        self.seen.key += 1;
    }

    /// Invalidates drawn key revision for a built-in provider and returns `true` when dialog test state is stale.
    pub fn forget_provider_test(&mut self, provider: &ProviderId) -> bool {
        if self.built_in.as_ref() == Some(provider) {
            self.seen.key += 1;
            true
        } else {
            self.editing.as_ref() == Some(provider) && self.api_key.expose_secret().trim().is_empty()
        }
    }

    /// Settles a failed custom-form save (`seq`), applying any clash and returning `true` when an auto-generated id collided.
    pub fn fail_custom_save(
        &mut self,
        seq: u64,
        problem: FormProblem,
        clashed: Option<Self>,
        is_duplicate_id: bool,
        has_read: bool,
        provider: &ProviderId,
    ) -> bool {
        let mut retry_auto_id = false;
        if self.is_saving(None, seq) {
            if let Some(clashed) = clashed {
                self.apply_clash(clashed);
            }
            retry_auto_id = self.id.trim().is_empty() && is_duplicate_id;
            self.saving = None;
            self.problem = self.problem.take().or(Some(problem));
        }
        if !has_read && self.editing.as_ref() == Some(provider) {
            self.editing = None;
        }
        retry_auto_id
    }

    /// Settles an in-flight built-in key save on `open`, closing on success or recording `problem` on failure.
    pub fn finish_key_save(
        open: Option<Self>,
        provider: &ProviderId,
        save: Option<u64>,
        problem: Option<FormProblem>,
    ) -> Option<Self> {
        match open {
            Some(f) if save.is_some_and(|seq| f.is_saving(Some(provider), seq)) => {
                problem.map(|p| Self { saving: None, problem: Some(p), ..f })
            }
            other => other,
        }
    }

    /// What has to be filled in before anything can be done with the form.
    pub fn missing(&self) -> Option<Message> {
        let is_blank = |field| self.text(field).trim().is_empty();
        let needed = [
            (CustomProviderField::Name, Message::ProvidersFillName),
            (CustomProviderField::BaseUrl, Message::ProvidersFillAddress),
            (CustomProviderField::Model, Message::ProvidersFillModels),
        ];
        let endpoint = needed.into_iter().filter(|_| self.built_in.is_none());
        let needs_key = self.editing.is_none();
        let key = needs_key.then_some((CustomProviderField::ApiKey, Message::ProvidersFillKey));
        endpoint.chain(key).find(|(field, _)| is_blank(*field)).map(|(_, words)| words)
    }

    fn changed(&mut self) {
        self.saving = None;
        self.problem = None;
    }

    /// What the field shows: its text, or a dot for each character of a key.
    pub(crate) fn shown(&self, field: CustomProviderField) -> String {
        match field {
            CustomProviderField::ApiKey => KEY_DOT.repeat(self.api_key.expose_secret().chars().count()),
            field => self.text(field).to_owned(),
        }
    }

    fn field_node(&self, field: CustomProviderField) -> Node {
        let (key, label, value) = (field.key(), field.label().key(), self.shown(field));
        if field == CustomProviderField::Id && self.editing.is_some() {
            return Node::TextInput { key, label_message: label, value, placeholder_message: label, editable: false };
        }
        Node::Textbox { key, message: label, value, preedit: None }
    }
}

const fn problem_node(message: Message) -> Node {
    Node::Alert { key: PROBLEM_KEY, message: message.key() }
}

fn protocol_node(chosen: EndpointProtocol) -> Node {
    let tab = |protocol: EndpointProtocol| {
        Choice::message(PROTOCOL_OPTION_KEY, protocol.label().key(), protocol == chosen, true)
    };
    let tabs = EndpointProtocol::ALL.into_iter().map(tab).collect();
    Node::Tabs { key: PROTOCOL_KEY, label_message: Message::ModelsCustomProtocolLabel.key(), tabs }
}

fn button(key: &'static str, message: Message, command: &'static str, enabled: bool) -> Node {
    Node::Button { key, message: message.key(), command, enabled }
}

/// The form that takes the key of the built-in provider `provider`.
fn view_key_form(form: &CustomProviderForm, provider: &ProviderId) -> Node {
    let mut children = vec![
        Node::Text { key: BYOK_PROVIDER_KEY, text: provider.as_str().to_owned() },
        Node::Textbox {
            key: CustomProviderField::ApiKey.key(),
            message: Message::ModelsByokKeyPlaceholder.key(),
            value: form.shown(CustomProviderField::ApiKey),
            preedit: None,
        },
    ];
    children.extend(form.problem.as_ref().map(|problem| match problem {
        FormProblem::Refused(_) => problem_node(Message::SettingsErrorInvalidInput),
        FormProblem::NotSaved(reason) => problem_node(*reason),
        FormProblem::Unconfirmed => problem_node(Message::AppOperationUnconfirmed),
        FormProblem::Changed(elsewhere) => problem_node(FormProblem::changed(elsewhere)),
    }));
    children.push(Node::Row {
        key: BYOK_BUTTONS_KEY,
        children: vec![
            button(BYOK_SAVE_KEY, Message::ModelsByokSave, SAVE_BYOK_KEY_COMMAND, form.saving.is_none()),
            button(BYOK_CANCEL_KEY, Message::ModelsCustomCancel, CANCEL_CUSTOM_PROVIDER_COMMAND, true),
        ],
    });
    Node::Section { key: BYOK_FORM_KEY, title_message: Message::ModelsByokLabel.key(), children }
}

/// The open form.
pub(crate) fn view_form(form: &CustomProviderForm) -> Node {
    if let Some(provider) = &form.built_in {
        return view_key_form(form, provider);
    }
    let mut children = Vec::new();
    for field in CustomProviderField::ALL {
        children.push(form.field_node(field));
        if form.problem == Some(FormProblem::Refused(field)) {
            children.push(problem_node(Message::SettingsErrorInvalidInput));
        }
        if field == CustomProviderField::Name {
            children.push(protocol_node(form.protocol));
        }
    }
    match &form.problem {
        Some(FormProblem::NotSaved(reason)) => children.push(problem_node(*reason)),
        Some(FormProblem::Unconfirmed) => children.push(problem_node(Message::ModelsCustomUnconfirmed)),
        Some(FormProblem::Changed(elsewhere)) => children.push(problem_node(FormProblem::changed(elsewhere))),
        Some(FormProblem::Refused(_)) | None => {}
    }
    children.push(Node::Row {
        key: BUTTONS_KEY,
        children: vec![
            button(SAVE_KEY, Message::ModelsCustomSave, SAVE_CUSTOM_PROVIDER_COMMAND, form.saving.is_none()),
            button(CANCEL_KEY, Message::ModelsCustomCancel, CANCEL_CUSTOM_PROVIDER_COMMAND, true),
        ],
    });
    let title = if form.editing.is_some() { Message::ModelsCustomEdit } else { Message::ModelsCustomAdd };
    Node::Section { key: FORM_KEY, title_message: title.key(), children }
}

/// The action a control of the open form asks for.
pub(crate) fn form_intent_action(form: &CustomProviderForm, intent: UiIntent) -> Option<PickerAction> {
    let (key_only, saving) = (form.built_in.is_some(), form.saving.is_some());
    match intent {
        UiIntent::Command(SAVE_BYOK_KEY_COMMAND) if key_only && !saving => Some(PickerAction::SaveByokKey),
        UiIntent::Command(SAVE_CUSTOM_PROVIDER_COMMAND) if !key_only && !saving => {
            Some(PickerAction::SaveCustomProvider)
        }
        UiIntent::Command(CANCEL_CUSTOM_PROVIDER_COMMAND) => Some(PickerAction::CancelCustomProvider),
        UiIntent::Choose { listbox: PROTOCOL_KEY, index } => {
            EndpointProtocol::ALL.get(index).copied().map(PickerAction::SetCustomProviderProtocol)
        }
        _ => None,
    }
}
