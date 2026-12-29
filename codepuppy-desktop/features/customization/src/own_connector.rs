//! The form for a connector of the user's own: what it is called, the command that starts it or the address it is at,
//! its settings and its keys. The extensions domain decides whether that makes a connector. A key is only ever shown as
//! dots: no node of this page holds it.

use codepuppy_ui::components::{Button, Dialog, Segmented, TextArea, TextField};

use super::*;

/// The choice between a command and an address.
pub const OWN_CONNECTOR_KIND: &str = "customization/own-kind";
/// The button that adds it.
pub const OWN_CONNECTOR_ADD: &str = "customization/own-add";
pub(crate) const OPEN: &str = "customization.own.open";
const ADD: &str = "customization.own.add";

/// A text field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OwnConnectorField {
    Name,
    Command,
    Address,
    Settings,
    Secrets,
}

impl OwnConnectorField {
    pub const ALL: [OwnConnectorField; 5] = [Self::Name, Self::Command, Self::Address, Self::Settings, Self::Secrets];

    /// Accessibility key of the field; the shell routes typed text to it while focused.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Name => "customization/own-name",
            Self::Command => "customization/own-command",
            Self::Address => "customization/own-address",
            Self::Settings => "customization/own-settings",
            Self::Secrets => "customization/own-secrets",
        }
    }

    /// The field keyed `key`.
    pub fn from_key(key: &str) -> Option<OwnConnectorField> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    const fn label(self) -> Message {
        match self {
            Self::Name => Message::CustomizationOwnName,
            Self::Command => Message::CustomizationOwnCommand,
            Self::Address => Message::CustomizationOwnAddress,
            Self::Settings => Message::CustomizationOwnSettings,
            Self::Secrets => Message::CustomizationOwnSecrets,
        }
    }

    const fn example(self) -> Option<&'static str> {
        match self {
            Self::Name => Some("my-connector"),
            Self::Command => Some("npx -y @some/mcp-server@1.0.0"),
            Self::Address => Some("https://mcp.example.com/sse"),
            Self::Settings | Self::Secrets => None,
        }
    }

    /// Whether it takes several lines.
    pub const fn is_multiline(self) -> bool {
        matches!(self, Self::Settings | Self::Secrets)
    }
}

/// What the form shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnConnectorView {
    /// It is a service at an address, and no program on this computer.
    pub is_remote: bool,
    pub name: String,
    pub command: String,
    pub address: String,
    pub settings: String,
    /// With a dot for every character of a key.
    pub secrets: String,
    /// The field that kept it from being added, and why.
    pub refused: Option<(OwnConnectorField, Message)>,
    /// It is being added.
    pub is_busy: bool,
}

impl OwnConnectorView {
    fn text(&self, field: OwnConnectorField) -> &str {
        match field {
            OwnConnectorField::Name => &self.name,
            OwnConnectorField::Command => &self.command,
            OwnConnectorField::Address => &self.address,
            OwnConnectorField::Settings => &self.settings,
            OwnConnectorField::Secrets => &self.secrets,
        }
    }

    fn can_be_added(&self) -> bool {
        !self.is_busy && !self.name.trim().is_empty()
    }

    fn field(&self, field: OwnConnectorField) -> Node {
        let error = self.refused.filter(|(refused, _)| *refused == field).map(|(_, why)| why);
        if field.is_multiline() {
            return TextArea::new(field.key(), field.label(), self.text(field)).rows(2).error(error).code().into();
        }
        let example = field.example().map(str::to_owned);
        let line = TextField::new(field.key(), field.label(), self.text(field)).placeholder(example);
        line.error(error).code().submit(ADD).into()
    }
}

pub(crate) fn dialog(form: &OwnConnectorView) -> Node {
    use OwnConnectorField::{Address, Command, Name, Secrets, Settings};
    let kinds = [Message::CustomizationOwnLocal, Message::CustomizationOwnRemote];
    let kind = Segmented::new(OWN_CONNECTOR_KIND, Message::CustomizationTransport, kinds, usize::from(form.is_remote));
    let place = if form.is_remote { Address } else { Command };
    let cancel = Button::ghost("customization/own-cancel", Message::CommonCancel).press(CLOSE_DIALOG);
    let add = Button::primary(OWN_CONNECTOR_ADD, Message::CustomizationOwnAdd);
    Dialog::new("customization/own", Message::CustomizationOwnTitle)
        .description(Message::CustomizationOwnHint)
        .close(CLOSE_DIALOG)
        .children(nodes![form.field(Name), kind, form.field(place), form.field(Settings), form.field(Secrets)])
        .footer(nodes![cancel, add.enabled(form.can_be_added()).busy(form.is_busy).press(ADD)])
        .into()
}

/// What a press on the form asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if props.dialog != Some(PageDialog::OwnConnector) {
        return None;
    }
    match intent {
        UiIntent::Choose { listbox: OWN_CONNECTOR_KIND, index } => {
            Some(FeatureAction::ChooseConnectorKind { is_remote: index == 1 })
        }
        UiIntent::Command(ADD) => props.own_connector.can_be_added().then_some(FeatureAction::AddConnector),
        _ => None,
    }
}
