//! Customization Center (T19, 0.3.7 frame): four channels (skills, agents, connectors, packages), the
//! installed list of the chosen channel with a detail pane for the selected entry, the installable
//! catalog, the quarantine banner and the project trust prompt. The page only describes what the
//! extensions domain decided; every press becomes a [`FeatureAction`] the application carries out.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_ui::components::Status;
use codepuppy_ui::{ActionListButton, Choice, ChoiceLabel, Command, Message, Node, Tone, UiIntent};

pub mod cloud_task;
mod options;

pub use options::{
    OPTIONS_BEYOND, OPTIONS_SAVE, OptionKind, OptionRow, OptionValue, option_field, option_input, option_switch,
};

const CHANNELS_KEY: &str = "customization/channels";
const INSTALLED_KEY: &str = "customization/installed-list";
const CATALOG_KEY: &str = "customization/catalog";
const QUARANTINE_KEY: &str = "customization/quarantine";
const SKILLS_KEY: &str = "customization/skill-consents";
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

/// Command id of the button that installs what an engine asked for in a chat.
pub const CONFIRM_INSTALL_COMMAND: &str = "customization.install.confirm";
/// Command id of the button that declines what an engine asked for in a chat.
pub const DECLINE_INSTALL_COMMAND: &str = "customization.install.decline";
/// The text field for the path of a file to import, and the button beside it.
pub const IMPORT_INPUT_KEY: &str = "customization/import-path";
pub const IMPORT_KEY: &str = "customization/import-start";
/// Command id of the button that imports the file whose path was typed (ADR-023#import).
pub const IMPORT_COMMAND: &str = "customization.import";
/// Command id of the button that puts away the word about a command that was not run as approved.
pub const DISMISS_UNSERVED_COMMAND: &str = "customization.unserved.dismiss";

const INSTALL_BUTTONS: [ActionListButton; 1] =
    [ActionListButton { part: "install", message: Message::CustomizationInstall.key() }];
const RESET_BUTTONS: [ActionListButton; 1] =
    [ActionListButton { part: "reset", message: Message::CustomizationQuarantineReset.key() }];

/// The buttons of a skill that waits for the user, in this order.
const SKILL_BUTTONS: [ActionListButton; 2] = [
    ActionListButton { part: "allow", message: Message::ApprovalAllowAlways.key() },
    ActionListButton { part: "later", message: Message::ModelsCustomCancel.key() },
];

/// The four Customization Center channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CustomizationChannel {
    #[default]
    Connectors,
    Skills,
    Agents,
    Packages,
}

impl CustomizationChannel {
    pub const ALL: [CustomizationChannel; 4] = [Self::Connectors, Self::Skills, Self::Agents, Self::Packages];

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

    /// The word beside the name of a package, as the released client has it (`extension-status-word.ts`),
    /// with how it goes.
    pub const fn word(self) -> (Message, Status) {
        match self {
            Self::Enabled => (Message::CustomizationStatusEnabled, Status::Success),
            Self::Disabled => (Message::CustomizationWordOff, Status::Idle),
            Self::PendingReload => (Message::CustomizationWordApplies, Status::Running),
            Self::NeedsAuth => (Message::CustomizationWordSignIn, Status::Warning),
            Self::NeedsConsent | Self::NeedsProjectTrust => (Message::CustomizationWordConfirm, Status::Warning),
            Self::Quarantined => (Message::CustomizationWordCrashed, Status::Error),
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

/// An install an engine asked for in a chat. Nothing of it is there before the user confirms it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPrompt {
    /// The engine's own name for it.
    pub request: String,
    pub name: String,
    /// One-line description; may be empty.
    pub description: String,
    /// Which package it is, and for a single project the folder of that one.
    pub package: PackageId,
    pub directory: Option<String>,
    /// It runs its own code (ADR-040#host-code), which confirming covers.
    pub runs_code: bool,
}

/// Which content of a connector's skill the user is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRef {
    pub project: Option<ProjectId>,
    pub server: String,
    pub uri: String,
    pub content: Sha256Digest,
    pub revision: u64,
}

/// A skill of a connector that waits for the user's consent (ADR-054#mcp).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillPrompt {
    pub skill: SkillRef,
    pub name: String,
    pub server_name: String,
    pub description: String,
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
    /// The path of a file to import, as far as it was typed.
    pub import_path: String,
    /// The options of the selected entry's package.
    pub options: Vec<OptionRow>,
    /// The forms of its abilities that run in the cloud.
    pub cloud_tasks: Vec<cloud_task::CloudTaskView>,
    pub quarantine: QuarantineBannerView,
    /// The open project whose own extensions wait for the user's trust.
    pub project_trust: Option<ProjectId>,
    /// What this window's last refresh, install, authorization or connection test is doing or
    /// ended in.
    pub notice: Option<Message>,
    /// The install this window was asked to agree to.
    pub consent: Option<ConsentPrompt>,
    /// The first of the installs engines asked for.
    pub requested: Option<InstallPrompt>,
    pub skills: Vec<SkillPrompt>,
    /// A command the user approved that this app could not run as approved, one line for each.
    pub unserved_shell: Option<String>,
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
    /// Reads the file whose path was typed and asks for consent to what it becomes.
    Import,
    /// Turns the option of this key on or off, without saving it.
    SwitchOption {
        key: String,
        on: bool,
    },
    /// Saves what was changed about the options of the entry.
    SaveOptions(ItemRef),
    /// Agrees to install exactly what the prompt for this entry shows.
    AllowConsent(ItemRef),
    DismissConsent,
    /// Installs what the engine asked for under this name.
    ConfirmInstall(String),
    DeclineInstall(String),
    /// Agrees to exactly this content of a skill.
    AllowSkill(SkillRef),
    /// Not now: asked again when something changes about the skill.
    PutOffSkill(SkillRef),
    DismissUnserved,
    /// A press on the form of a task in the cloud.
    Task(cloud_task::CloudTaskAction),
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
    if matches!(message, Message::CustomizationConnectorFailed | Message::CustomizationImportFailed) {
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

fn install_prompt(prompt: &InstallPrompt) -> Node {
    let mut children = vec![Node::Text { key: "customization/request-name", text: prompt.name.clone() }];
    if !prompt.description.trim().is_empty() {
        children.push(Node::Text { key: "customization/request-description", text: prompt.description.clone() });
    }
    children.push(Node::Text { key: "customization/request-package", text: prompt.package.as_str().to_owned() });
    let scope =
        if prompt.directory.is_some() { Message::CustomizationScopeProject } else { Message::CustomizationScopeGlobal };
    let label = ChoiceLabel::Message(scope.key());
    children.push(Node::Badge { key: "customization/request-scope", tone: Tone::Neutral, label });
    if let Some(directory) = &prompt.directory {
        children.push(Node::Text { key: "customization/request-directory", text: directory.clone() });
    }
    if prompt.runs_code {
        let message = Message::CustomizationNeedsConsent.key();
        children.push(Node::Notice { key: "customization/request-code", message });
    }
    children.push(Node::Row {
        key: "customization/request-actions",
        children: vec![
            button("customization/request-confirm", Message::CustomizationInstallConfirm, CONFIRM_INSTALL_COMMAND),
            button("customization/request-decline", Message::CustomizationInstallDecline, DECLINE_INSTALL_COMMAND),
        ],
    });
    Node::Section { key: "customization/request", title_message: Message::CustomizationInstallConfirm.key(), children }
}

fn skill_prompts(skills: &[SkillPrompt]) -> Option<Node> {
    let line = |prompt: &SkillPrompt| {
        let of = [&prompt.name, &prompt.server_name, &prompt.description];
        of.into_iter().filter(|text| !text.trim().is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ")
    };
    (!skills.is_empty()).then(|| Node::Section {
        key: "customization/skill-consent",
        title_message: Message::CustomizationNeedsConsent.key(),
        children: vec![Node::ActionList {
            key: SKILLS_KEY,
            label_message: Message::CustomizationNeedsConsent.key(),
            buttons: SKILL_BUTTONS.to_vec(),
            entries: skills.iter().map(line).collect(),
            enabled: true,
        }],
    })
}

/// What the user approved and this app did not do, by name.
fn unserved(command: &str) -> Node {
    Node::Section {
        key: "customization/unserved",
        title_message: Message::ApprovalDeny.key(),
        children: vec![
            Node::Alert { key: "customization/unserved-notice", message: Message::AutomationRunFailed.key() },
            Node::Text { key: "customization/unserved-command", text: command.to_owned() },
            button("customization/unserved-dismiss", Message::ApprovalDismiss, DISMISS_UNSERVED_COMMAND),
        ],
    }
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

/// Where the user names a file of another tool to import: an MCP configuration, a skill or an agent.
fn import_row(path: &str) -> Node {
    Node::Row {
        key: "customization/import",
        children: vec![
            Node::TextInput {
                key: IMPORT_INPUT_KEY,
                label_message: Message::CustomizationImport.key(),
                value: path.to_owned(),
                placeholder_message: Message::CustomizationImportPath.key(),
                editable: true,
            },
            Node::Button {
                key: IMPORT_KEY,
                message: Message::CustomizationImport.key(),
                command: IMPORT_COMMAND,
                enabled: !path.trim().is_empty(),
            },
        ],
    }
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
    children.push(import_row(&props.import_path));
    children.extend(props.notice.map(notice));
    children.extend(props.consent.as_ref().map(consent_prompt));
    children.extend(props.requested.as_ref().map(install_prompt));
    children.extend(skill_prompts(&props.skills));
    children.extend(props.unserved_shell.as_deref().map(unserved));
    children.push(installed_section(props));
    if let Some(entry) = selected(props) {
        children.push(detail(props.channel, &entry));
        children.extend(options::node(&props.options));
        children.extend(cloud_task::forms(&props.cloud_tasks));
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
        UiIntent::Choose { listbox: SKILLS_KEY, index } => {
            let skill = props.skills.get(index / SKILL_BUTTONS.len())?.skill.clone();
            let allows = index % SKILL_BUTTONS.len() == 0;
            Some(if allows { FeatureAction::AllowSkill(skill) } else { FeatureAction::PutOffSkill(skill) })
        }
        UiIntent::Choose { .. } => cloud_task::action(&props.cloud_tasks, intent)
            .map(FeatureAction::Task)
            .or_else(|| options::intent_action(props, selected(props)?.item, intent)),
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
        UiIntent::Command(IMPORT_COMMAND) => (!props.import_path.trim().is_empty()).then_some(FeatureAction::Import),
        UiIntent::Command(CONFIRM_INSTALL_COMMAND) => {
            props.requested.as_ref().map(|prompt| FeatureAction::ConfirmInstall(prompt.request.clone()))
        }
        UiIntent::Command(DECLINE_INSTALL_COMMAND) => {
            props.requested.as_ref().map(|prompt| FeatureAction::DeclineInstall(prompt.request.clone()))
        }
        UiIntent::Command(GRANT_PROJECT_TRUST_COMMAND) => {
            props.project_trust.clone().map(FeatureAction::GrantProjectTrust)
        }
        UiIntent::Command(ALLOW_CONSENT_COMMAND) => {
            props.consent.as_ref().map(|prompt| FeatureAction::AllowConsent(prompt.item.clone()))
        }
        UiIntent::Command(DISMISS_UNSERVED_COMMAND) => {
            props.unserved_shell.as_ref().map(|_| FeatureAction::DismissUnserved)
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
                _ => options::intent_action(props, &item, intent),
            }
        }
    }
}

#[cfg(test)]
mod tests;
