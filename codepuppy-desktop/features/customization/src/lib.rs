//! Customization Center: four channels (connectors, skills, agents, packages), each a list of what is installed
//! and what the catalog has, and the page of one of them. It is laid out as the released client has it. The page
//! only describes what the extensions domain decided; every press becomes a [`FeatureAction`] the application
//! carries out.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_ui::components::{Stack, Status, Toast, ToastLook, Toasts};
use codepuppy_ui::i18n::I18nCatalog;
use codepuppy_ui::{ChoiceLabel, Command, DrawnFor, Locale, Message, Node, UiIntent, nodes};

mod account;
mod builtin;
mod calls;
mod card;
pub mod cloud_task;
mod detail;
mod field;
mod foreign;
mod import;
mod list;
mod look;
mod options;
mod outside;
mod own_connector;
mod prompt;
mod said;
pub mod sign_in;
mod sources;
mod start;
mod tools;
mod written;

pub use account::AccountOf;
pub use builtin::{BUILTIN_SAVE_KEY, BUILTIN_TEXT_KEY, Builtin, BuiltinChange, BuiltinView, builtin_key};
pub use calls::{CALLS_AGAIN, CALLS_MORE, CallView, CallsPress, CallsView};
pub use card::{installed_key, offer_key, part_key};
pub use detail::{effort_words, memory_words};
pub use field::NumberedField;
pub use foreign::{
    FOREIGN_IMPORT_KEY, FOREIGN_RESCAN_KEY, FOREIGN_TOGGLE, ForeignImportView, ForeignPhase, ForeignRowStatus,
    ForeignRowView, foreign_add_key, foreign_check_key, foreign_row_key,
};
pub use import::{FieldLine, IMPORT_CHOOSE_KEY};
pub use look::{Opened, PageLook, ToolsLook};
pub use options::{
    OPTIONS_BEYOND, OPTIONS_SAVE, OptionKind, OptionRow, OptionValue, option_field, option_input, option_switch,
};
pub use outside::{OutsideHit, OutsideView, SourceFailure, hit_key, source_failure_key};
pub use own_connector::{OWN_CONNECTOR_ADD, OWN_CONNECTOR_KIND, OwnConnectorField, OwnConnectorView};
pub use said::{Said, Told};
pub use sources::{NotRunning, Origin, SOURCE_ADD_KEY, SOURCE_ADDRESS_KEY, SourceOffer, SourcesView, source_offer_key};
pub use start::{StartRef, StartView, StoppedView};
pub use tools::{ConnectorTools, RulesHeld, TOOL_SEARCH, ToolList, ToolRuleView, ToolView, ToolsPress, ToolsView};
use written::{REMOVE as WRITTEN_REMOVE, SWITCH as WRITTEN_SWITCH};
pub use written::{UNREAD_KEY, UnreadView, Written, WrittenView, written_key};

/// The search of the list. What is typed closes the page of a package.
pub const SEARCH_KEY: &str = "customization/search";
const SEARCH_CLEAR: &str = "customization.search.clear";
/// The button that opens what can be added.
pub const ADD_KEY: &str = "customization/add";
const UPDATE_ALL: &str = "customization.update-all";
const READ_AGAIN: &str = "customization.read-again";
/// The way back from the page of a package.
const CRUMBS_KEY: &str = "customization/crumbs";
const BACK: &str = "customization.back";
const BACK_TO_PACKAGE: &str = "customization.back-to-package";
/// The tabs of the page of a package, or of a part of one.
pub const TABS_KEY: &str = "customization/tabs";
const CLOSE_DIALOG: &str = "customization.dialog.close";

/// The lists a press on a card, or in its menu, is a choice of: which package it is about is the index.
const INSTALLED_OPEN: &str = "customization/installed-open";
const INSTALLED_SWITCH: &str = "customization/installed-switch";
const INSTALLED_CHECK: &str = "customization/installed-check";
const INSTALLED_UPDATE: &str = "customization/installed-update";
const INSTALLED_REMOVE: &str = "customization/installed-remove";
const INSTALLED_AUTHORIZE: &str = "customization/installed-authorize";
const INSTALLED_RESET: &str = "customization/installed-reset";
const INSTALLED_TEST: &str = "customization/installed-test";
const INSTALLED_OPTIONS: &str = "customization/installed-options";
const OFFER_OPEN: &str = "customization/offer-open";
const OFFER_INSTALL: &str = "customization/offer-install";
/// The same for the parts of a package: the index is that of the package times [`PARTS`] and that of the part.
const PART_OPEN: &str = "customization/part-open";
const PART_SWITCH: &str = "customization/part-switch";
const PART_AUTHORIZE: &str = "customization/part-authorize";
const PART_TEST: &str = "customization/part-test";
const CLOUD_OPEN: &str = "customization/cloud-open";
const PARTS: usize = 10_000;
const SKILL_ALLOW: &str = "customization/skill-allow";
const SKILL_LATER: &str = "customization/skill-later";

const GRANT_PROJECT_TRUST: &str = "customization.project-trust.allow";
/// The question whether to install what [`ConsentPrompt`] tells.
pub const CONSENT_KEY: &str = "customization/consent";
const CONSENT_ALLOW: &str = "customization.consent.allow";
const CONSENT_DISMISS: &str = "customization.consent.dismiss";
/// The question whether to install what an engine asked for in a chat.
pub const REQUEST_KEY: &str = "customization/request";
const REQUEST_CONFIRM: &str = "customization.install.confirm";
const REQUEST_DECLINE: &str = "customization.install.decline";
/// The text field for the path of a file to import, and the button under it (ADR-023#import).
pub const IMPORT_INPUT_KEY: &str = "customization/import-path";
pub const IMPORT_KEY: &str = "customization/import-start";
const IMPORT_OPEN: &str = "customization.import.open";
const IMPORT: &str = "customization.import";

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

    const fn search(self) -> Message {
        match self {
            Self::Skills => Message::CustomizationSearchSkills,
            Self::Agents => Message::CustomizationSearchAgents,
            Self::Connectors => Message::CustomizationSearchConnectors,
            Self::Packages => Message::CustomizationSearchPackages,
        }
    }
}

/// The one effective state the extensions domain projected for an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeStatus {
    /// On, and nothing is known against it.
    Enabled,
    /// The engine that runs works with it.
    Ready,
    /// A connector of it does not work.
    Failed,
    Disabled,
    /// Committed, waiting for the engine to load it.
    PendingReload,
    /// Committed, and the engine could not load it.
    NotLoaded,
    /// It waits for what the user types, not for a sign-in.
    NeedsKey,
    NeedsAuth,
    /// The package asks to run something the user has not agreed to yet (ADR-040#host-code).
    NeedsConsent,
    /// The project the entry comes from is not trusted yet (ADR-049#project-trust).
    NeedsProjectTrust,
    Quarantined,
}

impl RuntimeStatus {
    /// The word beside the name of a package, as the released client has it (`extension-status-word.ts`),
    /// with how it goes.
    pub const fn word(self) -> (Message, Status) {
        match self {
            Self::Enabled => (Message::CustomizationStatusEnabled, Status::Success),
            Self::Ready => (Message::CustomizationWordReady, Status::Success),
            Self::Failed => (Message::CustomizationConnectorFailed, Status::Error),
            Self::Disabled => (Message::CustomizationWordOff, Status::Idle),
            Self::PendingReload => (Message::CustomizationWordApplies, Status::Running),
            Self::NotLoaded => (Message::CustomizationWordNotLoaded, Status::Warning),
            Self::NeedsKey => (Message::CustomizationWordKey, Status::Warning),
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

/// What a part of a package is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartKind {
    Connector,
    /// A skill, or a command of one.
    Skill,
    Agent,
    Cloud,
    /// Something without a page of its own: its own code, a language server, a hook.
    Other,
}

impl PartKind {
    /// The channel that lists it.
    const fn channel(self) -> CustomizationChannel {
        match self {
            Self::Connector | Self::Cloud | Self::Other => CustomizationChannel::Connectors,
            Self::Skill => CustomizationChannel::Skills,
            Self::Agent => CustomizationChannel::Agents,
        }
    }
}

/// One part of a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartView {
    /// Its id in the definition of the package.
    pub id: String,
    pub kind: PartKind,
    /// What the engine calls it.
    pub name: String,
    /// What the user calls it.
    pub title: ChoiceLabel,
    /// One line; may be empty.
    pub description: ChoiceLabel,
    pub is_on: bool,
    /// What leaves this computer when a cloud task runs.
    pub sends: Vec<String>,
    /// How many minutes a cloud task takes at the most.
    pub minutes: Option<u64>,
    /// How a connector is reached.
    pub reach: Option<Reach>,
    /// How an installed connector is.
    pub connector: Option<ConnectorView>,
}

/// A connector of an installed package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorView {
    pub transport: ConnectorTransport,
    pub status: RuntimeStatus,
    /// What gets it going.
    pub needs: Option<ConnectorNeed>,
    /// The user is signed in with its service.
    pub is_signed_in: bool,
    /// They signed out last or changed the account, and its service did not confirm that it took the old one back.
    pub is_unconfirmed: bool,
    /// What it failed at, where that is known.
    pub failed_at: Option<Message>,
}

/// What the user has to do before a connector can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorNeed {
    Key,
    SignIn,
}

/// How a connector is reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// By the command that starts it.
    Program(String),
    /// At this address.
    Address(String),
}

/// How far the publisher stands behind a package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Support {
    FirstParty,
    Curated,
    #[default]
    Community,
}

/// What is told of a package, installed or not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AboutPackage {
    pub name: String,
    /// One line; may be empty.
    pub description: String,
    pub version: String,
    pub author: String,
    pub support: Support,
    pub is_reviewed: bool,
    /// The shelf of the catalog it is on (`dev`, `office`); may be empty.
    pub category: String,
    pub licence: String,
    /// The programs it needs on this computer.
    pub programs: Vec<String>,
    /// Whether the document runtime this app comes with is there, for a package that needs it and where that is known.
    pub has_documents: Option<bool>,
    pub tools: Vec<String>,
    /// The keys it needs, by what they are called.
    pub keys: Vec<String>,
    pub parts: Vec<PartView>,
}

impl AboutPackage {
    /// The one part of a package that has no other, or `None`.
    fn only_part(&self) -> Option<&PartView> {
        let [only] = self.parts.as_slice() else { return None };
        Some(only)
    }

    /// Whether all it has runs in the cloud.
    fn is_cloud(&self) -> bool {
        !self.parts.is_empty() && self.parts.iter().all(|part| part.kind == PartKind::Cloud)
    }
}

/// An installed package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub item: ItemRef,
    pub about: AboutPackage,
    pub status: RuntimeStatus,
    /// How its language services do, which the list says in place of what it is about.
    pub services: Option<String>,
    /// Whether it lets the user set something.
    pub has_options: bool,
    /// The newer version there is where it came from.
    pub update: Option<String>,
    /// The user wants to know whether there is one, of it alone.
    pub is_checking: bool,
    /// It was installed from the catalog.
    pub is_from_catalog: bool,
    pub origin: Origin,
    /// What of it does not run here.
    pub not_running: Vec<NotRunning>,
    /// The catalog it came from does not offer it any more.
    pub is_withdrawn: bool,
    /// It runs its own code inside the engine, which no sandbox holds (ADR-040#host-code).
    pub runs_code: bool,
    /// Where it stands in the catalog, if it is there.
    pub place: Option<usize>,
    /// A press on it is on its way.
    pub is_busy: bool,
}

impl InstalledPackage {
    const fn is_of_project(&self) -> bool {
        matches!(self.item.scope, InstallScope::Project { .. })
    }

    fn has_connector(&self) -> bool {
        self.about.parts.iter().any(|part| part.kind == PartKind::Connector)
    }
}

/// A package of the catalog that is not installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub package: PackageId,
    pub about: AboutPackage,
    /// Where it stands in the catalog.
    pub place: usize,
    pub is_busy: bool,
}

/// How far something the page shows was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reading {
    Loading,
    Failed,
    #[default]
    Known,
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    List,
    Package(ItemRef),
    /// The part with this id of an installed package; the way back leads to the package it was opened from.
    Part {
        item: ItemRef,
        part: String,
        from_package: bool,
    },
    /// A package of the catalog, or this cloud task of one.
    Offer {
        package: PackageId,
        part: Option<String>,
    },
    /// The agent of this name in the user's own configuration.
    Written(String),
}

/// The tab a page is turned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageTab {
    /// The one at this place.
    At(usize),
    /// The tools of the connectors of a package.
    Tools,
    /// Their calls.
    Calls,
}

impl Default for PageTab {
    fn default() -> Self {
        Self::At(0)
    }
}

/// A dialog the user opened on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDialog {
    /// The options of the package that is shown.
    Options,
    Import,
    /// A connector of the user's own.
    OwnConnector,
    /// What is added from outside the catalog ([`SourcesView`]).
    Source,
    /// The words the user puts in place of those of the ability of the engine at this index.
    Rewrite(usize),
    /// Whether the engine shall do without the agent it works with.
    DisableDefault,
    /// Whether all abilities of the engine shall be as they came.
    Defaults,
}

/// What a skill or an agent says about a tool, or the user chose for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolRule {
    Allowed,
    /// It may be used, and is asked for each time.
    Asked,
    Denied,
}

/// The rule of one tool as the engine calls it, or of what of it `pattern` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleView {
    pub tool: String,
    pub pattern: Option<String>,
    pub rule: ToolRule,
}

/// What a page of a part shows beside its [`PartView`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartText {
    /// What the model is told.
    pub instruction: String,
    /// The files that come with it, with their bytes.
    pub files: Vec<(String, u64)>,
    pub rules: Vec<RuleView>,
    /// Who an agent that says so works for: the user, other agents, or both.
    pub mode: Option<Message>,
    /// What an agent asks for: the model, how hard it thinks, what it remembers, how many turns it takes.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub memory: Option<String>,
    pub turns: Option<u64>,
    /// The skills an agent starts with.
    pub skills: Vec<String>,
}

/// What a press ended in, or that one is on its way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeView {
    pub look: ToastLook,
    pub words: ChoiceLabel,
}

/// A package that waits for the user's agreement before anything of it is installed: it runs its own
/// code (ADR-040#host-code) or was converted from another ecosystem (ADR-023#import).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentPrompt {
    pub item: ItemRef,
    pub name: String,
    /// One-line description; may be empty.
    pub description: String,
    pub runs_code: bool,
    /// What the fields of the skill or the agent are here, when it comes from a file.
    pub fields: Vec<FieldLine>,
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
    /// What of an extension from outside is not here, or not as it was, one line each.
    pub notes: Vec<String>,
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

/// What can be made of a project that waits for the user's trust.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectTrust {
    Offered(ProjectId),
    /// It cannot be read just now, so nobody knows what would be trusted. It is offered as soon as it can.
    Unread,
}

impl ProjectTrust {
    const fn offered(&self) -> Option<&ProjectId> {
        match self {
            Self::Offered(project) => Some(project),
            Self::Unread => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewProps {
    pub locale: Locale,
    pub channel: CustomizationChannel,
    pub shown: Shown,
    /// What was typed into the search.
    pub search: String,
    /// The packages installed for every project and for the one that is open, by name.
    pub installed: Vec<InstalledPackage>,
    pub ledger: Reading,
    /// What the user wrote into the configuration themselves, by name.
    pub written: Vec<WrittenView>,
    /// Set while the configuration as it is now does not count.
    pub written_unread: Option<UnreadView>,
    /// The abilities the engine brings itself, once it is known what the user changed about them.
    pub builtin: Vec<BuiltinView>,
    /// What stands in the field of [`PageDialog::Rewrite`].
    pub builtin_text: String,
    /// What the catalog has beyond them, in its order.
    pub offers: Vec<Offer>,
    pub catalog: Reading,
    /// What the project that is open is called.
    pub project: Option<String>,
    pub is_signed_in: bool,
    /// The catalog is being asked for what is new.
    pub is_checking: bool,
    pub tab: PageTab,
    /// The tools of the connectors of the package that is shown, once they are asked for.
    pub tools: Option<ToolsView>,
    /// The calls of those, while the page is turned to them.
    pub calls: Option<CallsView>,
    /// More about the part that is shown.
    pub part: PartText,
    pub dialog: Option<PageDialog>,
    /// The path of a file to import, as far as it was typed.
    pub import_path: String,
    /// What was typed of a connector of the user's own.
    pub own_connector: OwnConnectorView,
    /// What is added from outside the catalog.
    pub sources: SourcesView,
    /// What the search finds there.
    pub outside: OutsideView,
    /// Discovered Claude Code and Codex setups shown on the import page.
    pub foreign: ForeignImportView,
    /// The options of the package that is shown.
    pub options: Vec<OptionRow>,
    /// The forms of the abilities on the page that run in the cloud.
    pub cloud_tasks: Vec<cloud_task::CloudTaskView>,
    /// Whether the open project, whose own extensions wait for the user's trust, can be trusted now.
    pub project_trust: Option<ProjectTrust>,
    /// The engine could not load what changed last, and works by what was there before.
    pub is_not_loaded: bool,
    pub notice: Option<NoticeView>,
    /// The install this window was asked to agree to.
    pub consent: Option<ConsentPrompt>,
    /// The first of the installs engines asked for.
    pub requested: Option<InstallPrompt>,
    pub skills: Vec<SkillPrompt>,
}

impl ViewProps {
    const fn catalog_of(&self) -> I18nCatalog {
        I18nCatalog::new(self.locale)
    }

    /// The installed package the page is about, with its index.
    fn package(&self) -> Option<(usize, &InstalledPackage)> {
        let (Shown::Package(item) | Shown::Part { item, .. }) = &self.shown else { return None };
        self.installed.iter().enumerate().find(|(_, package)| package.item == *item)
    }

    /// The part of an installed package at `index` of the list of all parts.
    fn part_at(&self, index: usize) -> Option<(&InstalledPackage, &PartView)> {
        let package = self.installed.get(index / PARTS)?;
        Some((package, package.about.parts.get(index % PARTS)?))
    }
}

/// The index of a part in the list of all parts.
const fn part_index(package: usize, part: usize) -> usize {
    package * PARTS + part
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SelectChannel(CustomizationChannel),
    /// Shows a package, a part of one, or the list again.
    Show(Shown),
    ShowTab(PageTab),
    /// A press on the tools of the connectors of this package.
    Tools {
        of: ItemRef,
        press: ToolsPress,
    },
    /// A press on the calls of the connectors of the package that is shown.
    Calls(CallsPress),
    ClearSearch,
    /// Opens the dialog, for the options after showing their package.
    Open(PageDialog),
    OpenOptions(ItemRef),
    CloseDialog,
    /// Installs the package.
    Install(ItemRef),
    /// Looks for something newer than the installed package.
    Check(ItemRef),
    /// Installs what was found that is newer.
    Update(ItemRef),
    /// The same for all of these, one after the other.
    UpdateAll(Vec<ItemRef>),
    ToggleEnabled {
        item: ItemRef,
        enabled: bool,
    },
    /// Switches the part with this id.
    TogglePart {
        item: ItemRef,
        part: String,
        enabled: bool,
    },
    Uninstall(ItemRef),
    /// Switches what the user wrote into the configuration themselves, or takes it out.
    ToggleWritten {
        entry: Written,
        enabled: bool,
    },
    RemoveWritten(Written),
    /// Does what helps this start of a connector on, which stopped.
    HelpStart(StartRef),
    /// Opens the configuration with the user's editor.
    OpenConfiguration,
    GrantProjectTrust(ProjectId),
    /// Signs in with the service of this connector.
    AuthorizeConnector(AccountOf),
    /// Signs in to this connector with another account, which takes the place of the one there is.
    ChangeConnectorAccount(AccountOf),
    SignOutConnector(AccountOf),
    /// Tests this connector, or without one all of them.
    TestConnection {
        item: ItemRef,
        part: Option<String>,
    },
    ResetQuarantine(ItemRef),
    /// Looks for something newer than what is installed, and reads the catalog again.
    RefreshCatalog,
    /// Reads the installed packages again that could not be read.
    ReadAgain,
    SignIn,
    /// Reads the file whose path was typed and asks for consent to what it becomes.
    Import,
    /// The same for the file the user chooses in the window of the system.
    ChooseImport,
    /// The connector that is typed is a service at an address, or a program on this computer.
    ChooseConnectorKind {
        is_remote: bool,
    },
    /// Adds the connector that was typed.
    AddConnector,
    /// The user chooses a folder with a plugin in the system's own window.
    ChooseFolder,
    /// Adds what is at the address that was typed.
    AddFromAddress,
    /// Adds the one at this index of the list a marketplace has.
    AddFromMarket(usize),
    /// Adds the hit with this id.
    AddFound(String),
    /// Asks the sources that did not answer once more.
    SearchAgain,
    /// Shows why the source at this place did not answer, or no longer.
    Diagnose(usize),
    CopyDiagnosis {
        source: usize,
        text: String,
    },
    /// Toggles selection of the discovered Claude Code / Codex entry at this index.
    ToggleForeign(usize),
    /// Asks whether this one of the list, which runs code of its own, may be installed.
    AddForeign(usize),
    /// Takes over all chosen entries from the discovered Claude Code / Codex list in one press.
    ImportForeign,
    /// Rescans Claude Code and Codex locations.
    RefreshForeign,
    /// Turns the option of this key on or off, without saving it.
    SwitchOption {
        key: String,
        on: bool,
    },
    ChangeBuiltin(BuiltinChange),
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
    /// A press on the form of a task in the cloud.
    Task(cloud_task::CloudTaskAction),
}

impl FeatureAction {
    /// What of the page it was pressed on it counts for. A package, a request and a skill are named with exactly what
    /// was shown of them; the consent to an install is that of whoever is signed in.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::GrantProjectTrust(_) => &[DrawnFor::Project],
            Self::Install(_)
            | Self::Update(_)
            | Self::AllowConsent(_)
            | Self::ConfirmInstall(_)
            | Self::AddFromAddress
            | Self::AddFromMarket(_)
            | Self::AddFound(_)
            | Self::AddForeign(_)
            // The assistant that looks into it works for whoever is signed in.
            | Self::HelpStart(_) => &[DrawnFor::Account],
            // The rules of the tools are those of an account, for every folder or for one.
            Self::UpdateAll(_) | Self::Tools { .. } => &[DrawnFor::Account, DrawnFor::Folder],
            Self::TestConnection { .. } | Self::Import | Self::ImportForeign => &[DrawnFor::Folder],
            Self::Task(action) => action.depends_on(),
            Self::SelectChannel(_)
            | Self::Show(_)
            | Self::ShowTab(_)
            | Self::Calls(_)
            | Self::ClearSearch
            | Self::SearchAgain
            | Self::Diagnose(_)
            | Self::CopyDiagnosis { .. }
            | Self::Open(_)
            | Self::OpenOptions(_)
            | Self::CloseDialog
            | Self::ToggleEnabled { .. }
            | Self::TogglePart { .. }
            | Self::Uninstall(_)
            | Self::ToggleWritten { .. }
            | Self::RemoveWritten(_)
            | Self::OpenConfiguration
            | Self::AuthorizeConnector(_)
            | Self::ChangeConnectorAccount(_)
            | Self::SignOutConnector(_)
            | Self::ResetQuarantine(_)
            | Self::Check(_)
            | Self::RefreshCatalog
            | Self::ReadAgain
            | Self::SignIn
            | Self::ChooseImport
            | Self::ChooseConnectorKind { .. }
            | Self::AddConnector
            | Self::ChooseFolder
            | Self::ToggleForeign(_)
            | Self::RefreshForeign
            | Self::SwitchOption { .. }
            | Self::ChangeBuiltin(_)
            | Self::SaveOptions(_)
            | Self::DismissConsent
            | Self::DeclineInstall(_)
            | Self::AllowSkill(_)
            | Self::PutOffSkill(_) => &[],
        }
    }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = match &props.shown {
        Shown::Package(_) => detail::package(props),
        Shown::Part { part, .. } => detail::part(props, part),
        Shown::Offer { package, part } => detail::offer(props, package, part.as_deref()),
        Shown::Written(name) => detail::written(props, name),
        Shown::List => None,
    }
    .unwrap_or_else(|| list::view(props));
    children.extend(prompt::dialog(props));
    let toasts = props.notice.iter();
    let toasts = toasts.map(|notice| Toast::new("customization/notice", notice.look, notice.words.clone())).collect();
    children.push(Toasts::new("customization/notices", toasts).into());
    Stack::column("customization/root").gap(16).max_width(880).children(children).into()
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's or does
/// not apply to what is shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let own = match intent {
        UiIntent::Choose { listbox, index } => chosen(props, listbox, index),
        UiIntent::Command(id) => pressed(props, id),
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    };
    own.or_else(|| match intent {
        UiIntent::Command(id) => calls::pressed(props, id),
        _ => None,
    })
    .or_else(|| tools::intent_action(props, intent))
    .or_else(|| options::intent_action(props, intent))
    .or_else(|| account::intent_action(props, intent))
    .or_else(|| own_connector::intent_action(props, intent))
    .or_else(|| sources::intent_action(props, intent))
    .or_else(|| outside::intent_action(props, intent))
    .or_else(|| foreign::intent_action(props, intent))
    .or_else(|| written::intent_action(props, intent))
    .or_else(|| start::intent_action(props, intent))
    .or_else(|| builtin::intent_action(props, intent))
    .or_else(|| cloud_task::action(&props.cloud_tasks, intent).map(FeatureAction::Task))
}

fn chosen(props: &ViewProps, listbox: &str, index: usize) -> Option<FeatureAction> {
    let installed = || props.installed.get(index);
    let item = || installed().map(|package| package.item.clone());
    let offer = || props.offers.get(index);
    let everywhere = |package: &PackageId| ItemRef { id: package.clone(), scope: InstallScope::Global };
    let is = |status| move |package: &&InstalledPackage| package.status == status;
    Some(match listbox {
        TABS_KEY => FeatureAction::ShowTab(detail::tab_at(props, index)),
        INSTALLED_OPEN => FeatureAction::Show(Shown::Package(item()?)),
        INSTALLED_SWITCH => {
            let package = installed().filter(|package| package.status != RuntimeStatus::Quarantined)?;
            FeatureAction::ToggleEnabled { item: package.item.clone(), enabled: !package.status.switched_on() }
        }
        INSTALLED_CHECK => FeatureAction::Check(item()?),
        INSTALLED_UPDATE => FeatureAction::Update(installed().filter(|package| package.update.is_some())?.item.clone()),
        INSTALLED_REMOVE => FeatureAction::Uninstall(item()?),
        INSTALLED_AUTHORIZE => {
            let package = installed().filter(is(RuntimeStatus::NeedsAuth))?;
            FeatureAction::AuthorizeConnector(AccountOf::Package { item: package.item.clone(), part: None })
        }
        INSTALLED_RESET => {
            FeatureAction::ResetQuarantine(installed().filter(is(RuntimeStatus::Quarantined))?.item.clone())
        }
        INSTALLED_TEST => {
            let package = installed().filter(|package| package.has_connector())?;
            FeatureAction::TestConnection { item: package.item.clone(), part: None }
        }
        INSTALLED_OPTIONS => {
            FeatureAction::OpenOptions(installed().filter(|package| package.has_options)?.item.clone())
        }
        OFFER_OPEN => FeatureAction::Show(Shown::Offer { package: offer()?.package.clone(), part: None }),
        OFFER_INSTALL => FeatureAction::Install(everywhere(&offer().filter(|offer| !offer.is_busy)?.package)),
        CLOUD_OPEN => {
            let offer = props.offers.get(index / PARTS)?;
            let part = offer.about.parts.get(index % PARTS)?.id.clone();
            FeatureAction::Show(Shown::Offer { package: offer.package.clone(), part: Some(part) })
        }
        PART_OPEN => {
            let (package, part) = props.part_at(index)?;
            let from_package = matches!(props.shown, Shown::Package(_));
            FeatureAction::Show(Shown::Part { item: package.item.clone(), part: part.id.clone(), from_package })
        }
        PART_SWITCH => {
            let (package, part) = props.part_at(index)?;
            let enabled = !(part.is_on && package.status.switched_on());
            let item = package.item.clone();
            // A package with nothing else goes with its only part.
            match package.about.only_part() {
                Some(_) => FeatureAction::ToggleEnabled { item, enabled },
                None => FeatureAction::TogglePart { item, part: part.id.clone(), enabled },
            }
        }
        PART_AUTHORIZE => {
            let (package, part) = props.part_at(index)?;
            let (item, part) = (package.item.clone(), Some(part.id.clone()));
            FeatureAction::AuthorizeConnector(AccountOf::Package { item, part })
        }
        PART_TEST => {
            let (package, part) = props.part_at(index)?;
            FeatureAction::TestConnection { item: package.item.clone(), part: Some(part.id.clone()) }
        }
        SKILL_ALLOW => FeatureAction::AllowSkill(props.skills.get(index)?.skill.clone()),
        SKILL_LATER => FeatureAction::PutOffSkill(props.skills.get(index)?.skill.clone()),
        _ => return None,
    })
}

fn pressed(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let requested = || props.requested.as_ref().map(|prompt| prompt.request.clone());
    Some(match id {
        SEARCH_CLEAR => FeatureAction::ClearSearch,
        UPDATE_ALL => FeatureAction::UpdateAll(list::outdated(props)),
        READ_AGAIN => FeatureAction::ReadAgain,
        BACK => FeatureAction::Show(Shown::List),
        BACK_TO_PACKAGE => FeatureAction::Show(Shown::Package(props.package()?.1.item.clone())),
        CLOSE_DIALOG => FeatureAction::CloseDialog,
        IMPORT_OPEN => FeatureAction::Open(PageDialog::Import),
        written::CONFIGURATION_OPEN => props.written_unread.as_ref().map(|_| FeatureAction::OpenConfiguration)?,
        own_connector::OPEN => FeatureAction::Open(PageDialog::OwnConnector),
        sources::FOLDER => FeatureAction::ChooseFolder,
        sources::ADDRESS => FeatureAction::Open(PageDialog::Source),
        import::IMPORT_CHOOSE => (props.dialog == Some(PageDialog::Import)).then_some(FeatureAction::ChooseImport)?,
        IMPORT => (!props.import_path.trim().is_empty()).then_some(FeatureAction::Import)?,
        REQUEST_CONFIRM => FeatureAction::ConfirmInstall(requested()?),
        REQUEST_DECLINE => FeatureAction::DeclineInstall(requested()?),
        GRANT_PROJECT_TRUST => FeatureAction::GrantProjectTrust(props.project_trust.as_ref()?.offered()?.clone()),
        CONSENT_ALLOW => FeatureAction::AllowConsent(props.consent.as_ref()?.item.clone()),
        CONSENT_DISMISS => props.consent.as_ref().map(|_| FeatureAction::DismissConsent)?,
        id => match Command::from_id_str(id)? {
            Command::CustomizationRefresh => FeatureAction::RefreshCatalog,
            Command::AccountSignIn => FeatureAction::SignIn,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests;
