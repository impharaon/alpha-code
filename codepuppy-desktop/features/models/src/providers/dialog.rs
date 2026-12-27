//! The dialog that adds a provider, takes a new key of one or changes an endpoint of the user.

use codepuppy_contracts::models::ProviderId;
use codepuppy_ui::components::{
    Button, Checkbox, Checked, Dialog, Form, FormField, InlineNotice, Item, Select, Stack, TextField,
};
use codepuppy_ui::{ChoiceLabel, Message, Node, Tone, UiIntent, nodes};

use super::ProvidersAction;
use crate::form::{CustomProviderField, CustomProviderForm, EndpointProtocol, FormProblem};
use crate::form::{DIALOG_PROTOCOL_KEY as PROTOCOL_KEY, IMAGES_KEY};

/// Key of the choice of the provider a key is of.
const PROVIDER_KEY: &str = "models/provider-choice";
const CLOSE_COMMAND: &str = "models.providers.close";
const TEST_COMMAND: &str = "models.providers.test-typed";
const SAVE_COMMAND: &str = "models.providers.save";
const IMAGES_COMMAND: &str = "models.providers.images";

/// The address of the example, which is no words of any language.
const ADDRESS_EXAMPLE: &str = "https://llm.example.com/v1";

/// How a provider answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestView {
    /// It did not yet.
    Running,
    /// With how long it took.
    Passed(String),
    Failed(ChoiceLabel),
}

/// A provider a key can be of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderName {
    pub id: ProviderId,
    pub name: String,
}

/// The dialog a window has open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderDialog {
    pub form: CustomProviderForm,
    pub title: ChoiceLabel,
    /// Those that can be added.
    pub providers: Vec<ProviderName>,
    /// How the provider answered to what is typed now.
    pub test: Option<TestView>,
    /// The keys of the fields that were changed elsewhere as well, and what each says of it.
    pub elsewhere: Vec<(&'static str, String)>,
}

impl ProviderDialog {
    /// What the field `key` says of a change that was made elsewhere.
    fn changed_elsewhere(&self, key: &str) -> Option<ChoiceLabel> {
        self.elsewhere.iter().find(|(field, _)| *field == key).map(|(_, words)| ChoiceLabel::Text(words.clone()))
    }

    fn field(&self, field: CustomProviderField) -> TextField {
        let (label, example) = match field {
            CustomProviderField::Id | CustomProviderField::Name => {
                (Message::ProvidersName, Message::ProvidersNameExample.into())
            }
            CustomProviderField::BaseUrl => (Message::ProvidersAddress, ChoiceLabel::from(ADDRESS_EXAMPLE.to_owned())),
            CustomProviderField::Model => (Message::ProvidersModels, Message::ProvidersModelsExample.into()),
            CustomProviderField::ApiKey if self.form.editing.is_some() => {
                (Message::ProvidersKey, Message::ProvidersKeyKept.into())
            }
            CustomProviderField::ApiKey => (Message::ProvidersKey, Message::ProvidersKeyExample.into()),
        };
        // An id is made from the name, so what is wrong with it is said there.
        let is_refused = match &self.form.problem {
            Some(FormProblem::Refused(CustomProviderField::Id)) => field == CustomProviderField::Name,
            Some(FormProblem::Refused(refused)) => field == *refused,
            _ => false,
        };
        let refused = is_refused.then(|| Message::SettingsErrorInvalidInput.into());
        TextField::new(field.key(), label, self.form.shown(field))
            .placeholder(example)
            .label_aside()
            .error(refused.or_else(|| self.changed_elsewhere(field.key())))
    }

    /// What is asked of the user, one under another.
    fn fields(&self) -> Vec<Node> {
        let mut fields = Vec::new();
        if self.form.is_adding {
            let names = self.providers.iter().map(|provider| Item::new(provider.name.clone()));
            let items: Vec<Item> = names.chain([Item::new(Message::ProvidersOther)]).collect();
            let of = |id: &ProviderId| self.providers.iter().position(|provider| provider.id == *id);
            let chosen = self.form.built_in.as_ref().map_or(self.providers.len(), |id| of(id).unwrap_or_default());
            fields.push(Select::new(PROVIDER_KEY, Message::ProvidersProvider, items, chosen).label_aside().into());
        }
        if self.form.built_in.is_none() {
            let protocols = EndpointProtocol::ALL.map(|protocol| Item::new(protocol.label()));
            let chosen = EndpointProtocol::ALL.iter().position(|protocol| *protocol == self.form.protocol);
            let protocol = Select::new(PROTOCOL_KEY, Message::ProvidersApi, protocols, chosen).label_aside();
            let protocol = protocol.error(self.changed_elsewhere(PROTOCOL_KEY));
            let images = Checkbox::new("models/custom-images", Message::ProvidersSeesImages, self.form.images);
            let images = images.press(IMAGES_COMMAND);
            let images = FormField::new(IMAGES_KEY, Message::ProvidersVision, images).label_aside();
            let images = images.error(self.changed_elsewhere(IMAGES_KEY));
            fields.extend(nodes![
                self.field(CustomProviderField::Name),
                protocol,
                self.field(CustomProviderField::BaseUrl),
                self.field(CustomProviderField::Model),
                images,
            ]);
        }
        fields.push(self.field(CustomProviderField::ApiKey).into());
        fields
    }

    /// What became of the last test, or of the last save when it failed.
    fn outcome(&self) -> Option<Node> {
        let (tone, words) = match (&self.form.problem, &self.test) {
            (Some(FormProblem::NotSaved(why)), _) => (Tone::Danger, (*why).into()),
            (Some(FormProblem::Unconfirmed), _) if self.form.built_in.is_some() => {
                (Tone::Danger, Message::AppOperationUnconfirmed.into())
            }
            (Some(FormProblem::Unconfirmed), _) => (Tone::Danger, Message::ModelsCustomUnconfirmed.into()),
            (Some(FormProblem::Changed(parts)), _) => (Tone::Danger, FormProblem::changed(parts).into()),
            (_, Some(TestView::Passed(says))) => (Tone::Success, ChoiceLabel::Text(says.clone())),
            (_, Some(TestView::Failed(why))) => (Tone::Danger, why.clone()),
            (_, Some(TestView::Running) | None) => return None,
        };
        Some(InlineNotice::new("models/provider-outcome", tone, words).into())
    }

    pub(super) fn view(&self) -> Node {
        let missing = self.form.missing();
        let test = Button::new("models/provider-test", Message::ProvidersTest)
            .busy(self.test == Some(TestView::Running))
            .blocked(missing)
            .press(TEST_COMMAND);
        let save = Button::primary("models/provider-save", Message::ShellSave)
            .busy(self.form.saving.is_some())
            .blocked(missing)
            .press(SAVE_COMMAND);
        let fields = Form::new("models/provider-form", self.fields());
        // Its place is there before anything is said.
        let outcome = Stack::column("models/provider-outcome-place").children(self.outcome().into_iter().collect());
        Dialog::new("models/provider-dialog", self.title.clone())
            .children(nodes![fields, outcome])
            .footer(nodes![test, save])
            .close(CLOSE_COMMAND)
            .into()
    }

    /// What a press in the dialog asks for.
    pub(super) fn action(&self, intent: UiIntent) -> Option<ProvidersAction> {
        let is_ready = self.form.missing().is_none();
        match intent {
            UiIntent::Command(CLOSE_COMMAND) => Some(ProvidersAction::Close),
            UiIntent::Command(TEST_COMMAND) => {
                (is_ready && self.test != Some(TestView::Running)).then_some(ProvidersAction::TestTyped(self.form.seen))
            }
            UiIntent::Command(SAVE_COMMAND) => {
                (is_ready && self.form.saving.is_none()).then_some(ProvidersAction::Save(self.form.seen))
            }
            UiIntent::Command(IMAGES_COMMAND) => Some(ProvidersAction::SetImages(self.form.images != Checked::On)),
            UiIntent::Choose { listbox: PROVIDER_KEY, index } => {
                Some(ProvidersAction::Choose(self.providers.get(index).map(|provider| provider.id.clone())))
            }
            UiIntent::Choose { listbox: PROTOCOL_KEY, index } => {
                EndpointProtocol::ALL.get(index).copied().map(ProvidersAction::SetProtocol)
            }
            _ => None,
        }
    }
}
