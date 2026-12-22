//! Customization Center (T19, 0.3.7 frame): four channels (skills, agents, connectors, packages), the
//! installed list of the chosen channel with a detail pane for the selected entry, the installable
//! catalog, the quarantine banner and the project trust prompt. The page only describes what the
//! extensions domain decided; every press becomes a [`FeatureAction`] the application carries out.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_ui::{ActionListButton, Choice, ChoiceLabel, Command, Message, Node, Tone, UiIntent};

const CHANNELS_KEY: &str = "customization/channels";
const INSTALLED_KEY: &str = "customization/installed-list";
const CATALOG_KEY: &str = "customization/catalog";
const QUARANTINE_KEY: &str = "customization/quarantine";
/// Command id of the enable switch of the selected entry.
pub const TOGGLE_COMMAND: &str = "customization.toggle";
/// Command id of the uninstall button of the selected entry.
pub const UNINSTALL_COMMAND: &str = "customization.uninstall";
/// Command id of the authorize button of a selected entry that needs authorization.
pub const AUTHORIZE_COMMAND: &str = "customization.authorize";
/// Command id of the re-enable button of a selected quarantined entry.
pub const RESET_QUARANTINE_COMMAND: &str = "customization.quarantine.reset";
/// Command id of the connection test of a selected connector.
pub const TEST_CONNECTION_COMMAND: &str = "customization.connector.test";
/// Command id of the button that allows the current project's own extensions.
pub const GRANT_PROJECT_TRUST_COMMAND: &str = "customization.project-trust.allow";
/// Command id of the button that agrees to install what the consent prompt shows.
pub const ALLOW_CONSENT_COMMAND: &str = "customization.consent.allow";
/// Command id of the button that closes the consent prompt and installs nothing.
pub const DISMISS_CONSENT_COMMAND: &str = "customization.consent.dismiss";

const INSTALL_BUTTONS: [ActionListButton; 1] =
    [ActionListButton { part: "install", message: Message::CustomizationInstall.key() }];
const RESET_BUTTONS: [ActionListButton; 1] =
    [ActionListButton { part: "reset", message: Message::CustomizationQuarantineReset.key() }];

/// The four Customization Center channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CustomizationChannel {
    #[default]
    Skills,
    Agents,
    Connectors,
    Packages,
}

impl CustomizationChannel {
    pub const ALL: [CustomizationChannel; 4] = [Self::Skills, Self::Agents, Self::Connectors, Self::Packages];

    pub const fn message(self) -> Message {
        match self {
            Self::Skills => Message::CustomizationSkills,
            Self::Agents => Message::CustomizationAgents,
            Self::Connectors => Message::CustomizationConnectors,
            Self::Packages => Message::CustomizationPackages,
        }
    }

    const fn tab_key(self) -> &'static str {
        match self {
            Self::Skills => "customization/tab-skills",
            Self::Agents => "customization/tab-agents",
            Self::Connectors => "customization/tab-connectors",
            Self::Packages => "customization/tab-packages",
        }
    }
}

/// The one effective state the extensions domain projected for an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeStatus {
    Enabled,
    Disabled,
    /// Committed, waiting for the engine to load it.
    PendingReload,
    NeedsAuth,
    /// The package asks to run something the user has not agreed to yet (ADR-040#host-code).
    NeedsConsent,
    /// The project the entry comes from is not trusted yet (ADR-049#project-trust).
    NeedsProjectTrust,
    Quarantined,
}

impl RuntimeStatus {
    /// The status badge every state shows, so a screen reader hears the state without the switch.
    const fn badge(self) -> (Message, Tone) {
        match self {
            Self::Enabled => (Message::CustomizationStatusEnabled, Tone::Success),
            Self::Disabled => (Message::CustomizationStatusDisabled, Tone::Neutral),
            Self::PendingReload => (Message::CustomizationStatusPendingReload, Tone::Info),
            Self::NeedsAuth => (Message::CustomizationNeedsAuth, Tone::Warning),
            Self::NeedsConsent => (Message::CustomizationNeedsConsent, Tone::Warning),
            Self::NeedsProjectTrust => (Message::CustomizationProjectTrust, Tone::Warning),
            Self::Quarantined => (Message::CustomizationQuarantined, Tone::Danger),
        }
    }

    /// Whether the entry is switched on (its switch shows on).
    const fn switched_on(self) -> bool {
        !matches!(self, Self::Disabled | Self::Quarantined)
    }
}

/// How a connector is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConnectorTransport {
    Stdio,
    Http,
    LocalAppBundle,
    DockerContainer,
}

impl ConnectorTransport {
    /// Technical identifier shown as is, like a protocol or product name.
    pub const fn identifier(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "HTTP",
            Self::LocalAppBundle => "App",
            Self::DockerContainer => "Docker",
        }
    }
}

/// One installed or installable entry: a package in a scope.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemRef {
    pub id: PackageId,
    pub scope: InstallScope,
}

/// An entry of the skills, agents or packages channel, or of the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogItemCard {
    pub item: ItemRef,
    pub name: String,
    /// One-line description; may be empty.
    pub description: String,
    pub status: RuntimeStatus,
}

/// An installed connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorRowView {
    pub item: ItemRef,
    pub name: String,
    pub description: String,
    pub transport: ConnectorTransport,
    pub status: RuntimeStatus,
}

/// One quarantined entry the user may turn back on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuarantinedEntry {
    pub item: ItemRef,
    pub name: String,
}

/// Entries the host-code supervisor turned off after repeated crashes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuarantineBannerView {
    pub entries: Vec<QuarantinedEntry>,
}

/// A package that waits for the user's agreement before anything of it is installed: it runs its own
/// code (ADR-040#host-code) or was converted from another ecosystem (ADR-023#import).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentPrompt {
    pub item: ItemRef,
    pub name: String,
    /// One-line description; may be empty.
    pub description: String,
    /// What of the original plugin did not survive the conversion, one line each.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewProps {
    pub channel: CustomizationChannel,
    /// Installed entries of the skills, agents or packages channel.
    pub installed: Vec<CatalogItemCard>,
    /// Installed connectors, read on the connectors channel instead of `installed`.
    pub connectors: Vec<ConnectorRowView>,
    /// Installable entries of the chosen channel.
    pub catalog: Vec<CatalogItemCard>,
    pub selected: Option<ItemRef>,
    pub quarantine: QuarantineBannerView,
    /// The open project whose own extensions wait for the user's trust.
    pub project_trust: Option<ProjectId>,
    /// What this window's last refresh, install, authorization or connection test is doing or
    /// ended in.
    pub notice: Option<Message>,
    /// The install this window was asked to agree to.
    pub consent: Option<ConsentPrompt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SelectChannel(CustomizationChannel),
    Select(ItemRef),
    Install(ItemRef),
    ToggleEnabled {
        item: ItemRef,
        enabled: bool,
    },
    Uninstall(ItemRef),
    GrantProjectTrust(ProjectId),
    AuthorizeConnector(ItemRef),
    TestConnection(ItemRef),
    ResetQuarantine(ItemRef),
    RefreshCatalog,
    /// Agrees to install exactly what the prompt for this entry shows.
    AllowConsent(ItemRef),
    DismissConsent,
}

/// What the detail pane needs of an installed entry, whichever channel it comes from.
struct InstalledEntry<'a> {
    item: &'a ItemRef,
    name: &'a str,
    description: &'a str,
    status: RuntimeStatus,
    transport: Option<ConnectorTransport>,
}

fn installed(props: &ViewProps) -> Vec<InstalledEntry<'_>> {
    if props.channel == CustomizationChannel::Connectors {
        props
            .connectors
            .iter()
            .map(|row| InstalledEntry {
                item: &row.item,
                name: &row.name,
                description: &row.description,
                status: row.status,
                transport: Some(row.transport),
            })
            .collect()
    } else {
        props
            .installed
            .iter()
            .map(|card| InstalledEntry {
                item: &card.item,
                name: &card.name,
                description: &card.description,
                status: card.status,
                transport: None,
            })
            .collect()
    }
}

fn selected<'a>(props: &'a ViewProps) -> Option<InstalledEntry<'a>> {
    let wanted = props.selected.as_ref()?;
    installed(props).into_iter().find(|entry| entry.item == wanted)
}

fn button(key: &'static str, message: Message, command: &'static str) -> Node {
    Node::Button { key, message: message.key(), command, enabled: true }
}

fn channel_tabs(channel: CustomizationChannel) -> Node {
    Node::Tabs {
        key: CHANNELS_KEY,
        label_message: Message::CustomizationChannelsLabel.key(),
        tabs: CustomizationChannel::ALL
            .into_iter()
            .map(|tab| Choice::message(tab.tab_key(), tab.message().key(), tab == channel, true))
            .collect(),
    }
}

fn quarantine_banner(banner: &QuarantineBannerView) -> Vec<Node> {
    if banner.entries.is_empty() {
        return Vec::new();
    }
    vec![
        Node::Alert { key: "customization/quarantined", message: Message::CustomizationQuarantined.key() },
        Node::ActionList {
            key: QUARANTINE_KEY,
            label_message: Message::CustomizationQuarantined.key(),
            buttons: RESET_BUTTONS.to_vec(),
            entries: banner.entries.iter().map(|entry| entry.name.clone()).collect(),
            enabled: true,
        },
    ]
}

fn project_trust_prompt() -> Vec<Node> {
    vec![
        Node::Notice { key: "customization/project-trust", message: Message::CustomizationProjectTrust.key() },
        button(
            "customization/project-trust-allow",
            Message::CustomizationProjectTrustAllow,
            GRANT_PROJECT_TRUST_COMMAND,
        ),
    ]
}

fn notice(message: Message) -> Node {
    if message == Message::CustomizationConnectorFailed {
        Node::Alert { key: "customization/notice", message: message.key() }
    } else {
        Node::Notice { key: "customization/notice", message: message.key() }
    }
}

fn consent_prompt(prompt: &ConsentPrompt) -> Node {
    let mut children = vec![Node::Text { key: "customization/consent-name", text: prompt.name.clone() }];
    if !prompt.description.trim().is_empty() {
        children.push(Node::Text { key: "customization/consent-description", text: prompt.description.clone() });
    }
    if !prompt.notes.is_empty() {
        children.push(Node::Text { key: "customization/consent-notes", text: prompt.notes.join("\n") });
    }
    children.push(Node::Row {
        key: "customization/consent-actions",
        children: vec![
            button("customization/consent-allow", Message::CustomizationConsentAllow, ALLOW_CONSENT_COMMAND),
            button("customization/consent-dismiss", Message::ModelsCustomCancel, DISMISS_CONSENT_COMMAND),
        ],
    });
    Node::Section { key: "customization/consent", title_message: Message::CustomizationNeedsConsent.key(), children }
}

fn installed_section(props: &ViewProps) -> Node {
    let entries = installed(props);
    let child = if entries.is_empty() {
        Node::Notice { key: "customization/empty", message: Message::CustomizationEmpty.key() }
    } else {
        Node::Listbox {
            key: INSTALLED_KEY,
            message: Message::CustomizationPackagesLabel.key(),
            choices: entries
                .iter()
                .map(|entry| {
                    let chosen = props.selected.as_ref() == Some(entry.item);
                    Choice::text("customization/installed-item", entry.name, chosen, true)
                })
                .collect(),
        }
    };
    Node::Section {
        key: "customization/installed",
        title_message: Message::CustomizationPackagesLabel.key(),
        children: vec![child],
    }
}

fn detail(channel: CustomizationChannel, entry: &InstalledEntry<'_>) -> Node {
    let mut children = vec![Node::Text { key: "customization/detail-name", text: entry.name.to_owned() }];
    if !entry.description.trim().is_empty() {
        children.push(Node::Text { key: "customization/detail-description", text: entry.description.to_owned() });
    }
    let (status, tone) = entry.status.badge();
    let scope = match entry.item.scope {
        InstallScope::Global => Message::CustomizationScopeGlobal,
        InstallScope::Project { .. } => Message::CustomizationScopeProject,
    };
    let mut badges = vec![
        Node::Badge { key: "customization/detail-status", tone, label: ChoiceLabel::Message(status.key()) },
        Node::Badge {
            key: "customization/detail-scope",
            tone: Tone::Neutral,
            label: ChoiceLabel::Message(scope.key()),
        },
    ];
    if let Some(transport) = entry.transport {
        badges.push(Node::Badge {
            key: "customization/detail-transport",
            tone: Tone::Neutral,
            label: ChoiceLabel::Text(transport.identifier().to_owned()),
        });
    }
    children.push(Node::Row { key: "customization/detail-badges", children: badges });
    let mut actions = Vec::new();
    if entry.status == RuntimeStatus::Quarantined {
        actions.push(button(
            "customization/detail-reset",
            Message::CustomizationQuarantineReset,
            RESET_QUARANTINE_COMMAND,
        ));
    } else {
        actions.push(Node::Switch {
            key: "customization/detail-enabled",
            message: Message::CustomizationEnable.key(),
            on: entry.status.switched_on(),
            command: TOGGLE_COMMAND,
        });
    }
    if entry.status == RuntimeStatus::NeedsAuth {
        actions.push(button("customization/detail-authorize", Message::CustomizationAuthorize, AUTHORIZE_COMMAND));
    }
    if entry.transport.is_some() {
        actions.push(button(
            "customization/detail-test",
            Message::CustomizationTestConnection,
            TEST_CONNECTION_COMMAND,
        ));
    }
    actions.push(button("customization/detail-uninstall", Message::CustomizationUninstall, UNINSTALL_COMMAND));
    children.push(Node::Row { key: "customization/detail-actions", children: actions });
    Node::Section { key: "customization/detail", title_message: channel.message().key(), children }
}

fn catalog(cards: &[CatalogItemCard]) -> Option<Node> {
    (!cards.is_empty()).then(|| Node::Section {
        key: "customization/catalog-section",
        title_message: Message::CustomizationCatalogLabel.key(),
        children: vec![Node::ActionList {
            key: CATALOG_KEY,
            label_message: Message::CustomizationCatalogLabel.key(),
            buttons: INSTALL_BUTTONS.to_vec(),
            entries: cards.iter().map(|card| card.name.clone()).collect(),
            enabled: true,
        }],
    })
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![
        Node::Heading { key: "customization/title", message: Message::NavCustomization.key() },
        channel_tabs(props.channel),
    ];
    children.extend(quarantine_banner(&props.quarantine));
    if props.project_trust.is_some() {
        children.extend(project_trust_prompt());
    }
    children.push(Node::Row {
        key: "customization/toolbar",
        children: vec![button(
            "customization/refresh",
            Message::CustomizationRefresh,
            Command::CustomizationRefresh.id_str(),
        )],
    });
    children.extend(props.notice.map(notice));
    children.extend(props.consent.as_ref().map(consent_prompt));
    children.push(installed_section(props));
    if let Some(entry) = selected(props) {
        children.push(detail(props.channel, &entry));
    }
    children.extend(catalog(&props.catalog));
    Node::Column { key: "customization/root", children }
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's or does
/// not apply to what is shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Choose { listbox: CHANNELS_KEY, index } => {
            CustomizationChannel::ALL.get(index).copied().map(FeatureAction::SelectChannel)
        }
        UiIntent::Choose { listbox: INSTALLED_KEY, index } => {
            installed(props).get(index).map(|entry| FeatureAction::Select(entry.item.clone()))
        }
        UiIntent::Choose { listbox: CATALOG_KEY, index } => {
            props.catalog.get(index).map(|card| FeatureAction::Install(card.item.clone()))
        }
        UiIntent::Choose { listbox: QUARANTINE_KEY, index } => {
            props.quarantine.entries.get(index).map(|entry| FeatureAction::ResetQuarantine(entry.item.clone()))
        }
        UiIntent::Choose { .. } => None,
        UiIntent::Command(GRANT_PROJECT_TRUST_COMMAND) => {
            props.project_trust.clone().map(FeatureAction::GrantProjectTrust)
        }
        UiIntent::Command(ALLOW_CONSENT_COMMAND) => {
            props.consent.as_ref().map(|prompt| FeatureAction::AllowConsent(prompt.item.clone()))
        }
        UiIntent::Command(DISMISS_CONSENT_COMMAND) => props.consent.as_ref().map(|_| FeatureAction::DismissConsent),
        UiIntent::Command(id) if Command::from_id_str(id) == Some(Command::CustomizationRefresh) => {
            Some(FeatureAction::RefreshCatalog)
        }
        UiIntent::Command(id) => {
            let entry = selected(props)?;
            let item = entry.item.clone();
            match id {
                TOGGLE_COMMAND if entry.status != RuntimeStatus::Quarantined => {
                    Some(FeatureAction::ToggleEnabled { item, enabled: !entry.status.switched_on() })
                }
                UNINSTALL_COMMAND => Some(FeatureAction::Uninstall(item)),
                AUTHORIZE_COMMAND if entry.status == RuntimeStatus::NeedsAuth => {
                    Some(FeatureAction::AuthorizeConnector(item))
                }
                RESET_QUARANTINE_COMMAND if entry.status == RuntimeStatus::Quarantined => {
                    Some(FeatureAction::ResetQuarantine(item))
                }
                TEST_CONNECTION_COMMAND if entry.transport.is_some() => Some(FeatureAction::TestConnection(item)),
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests;
