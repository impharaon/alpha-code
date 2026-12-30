//! 运行环境: the parts of this computer the application runs on, and which build of it this is.

use codepuppy_ui::components::{
    Align, Button, Glyph, IconButton, KeyValueList, LogoSize, Mark, Meter, SettingGroup, SettingRow, Skeleton, Stack,
    Status, StatusMark, Text, TextSize,
};
use codepuppy_ui::{BrandName, ChoiceLabel, I18nCatalog, IconName, Message, Node, UiIntent, nodes};

use crate::full::{FeatureAction, ViewProps};

const CHECK: &str = "settings.version.check";
const COPY: &str = "settings.version.copy";
/// The buttons of the rows, one of each for a [`ComponentId`].
const INSTALL: &str = "settings/runtimes-install";
const STOP: &str = "settings/runtimes-stop";

/// The build that runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionView {
    /// Its number and its channel.
    pub application: String,
    /// When it was built, and the system it runs on.
    pub build: String,
    pub engine: String,
    /// All of it was put on the clipboard a moment ago.
    pub is_copied: bool,
}

/// A part the user can have installed, in the order of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComponentId {
    /// What converts documents.
    Documents,
    /// What writes down speech.
    Speech,
    /// The command in a terminal.
    CommandLine,
}

impl ComponentId {
    pub const ALL: [Self; 3] = [Self::Documents, Self::Speech, Self::CommandLine];

    pub const fn name(self) -> Message {
        match self {
            Self::Documents => Message::SettingsDocuments,
            Self::Speech => Message::SettingsSpeech,
            Self::CommandLine => Message::SettingsCommandLine,
        }
    }

    const fn purpose(self) -> Message {
        match self {
            Self::Documents => Message::SettingsDocumentsPurpose,
            Self::Speech => Message::SettingsSpeechPurpose,
            Self::CommandLine => Message::SettingsCommandLinePurpose,
        }
    }

    /// The key of its row, which those of its parts begin with.
    const fn key(self) -> &'static str {
        match self {
            Self::Documents => "settings/documents",
            Self::Speech => "settings/speech",
            Self::CommandLine => "settings/command-line",
        }
    }

    /// What a press on a button of its row sends.
    fn asks(self, list: &'static str) -> UiIntent {
        UiIntent::Choose { listbox: list, index: Self::ALL.iter().position(|id| *id == self).unwrap_or_default() }
    }

    /// The mark of the product it is, or a quiet icon.
    fn mark(self) -> Glyph {
        let of = |mark: Mark| Glyph::new(format!("{}-mark", self.key()), mark).framed(LogoSize::Small);
        match self {
            Self::Documents => of(BrandName::Libreoffice.into()),
            Self::Speech => of(IconName::Mic.into()).quiet(),
            Self::CommandLine => of(IconName::SquareTerminal.into()).quiet(),
        }
    }
}

/// Where one of them is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentState {
    /// There is none for this computer.
    Unsupported,
    Missing,
    /// So many bytes of so many are here.
    Fetching {
        received: u64,
        total: u64,
    },
    Failed,
    Ready,
}

impl ComponentState {
    const fn badge(self) -> (Status, Message) {
        match self {
            Self::Unsupported => (Status::Idle, Message::SettingsRuntimeUnsupported),
            Self::Missing => (Status::Idle, Message::SettingsRuntimeMissing),
            Self::Fetching { .. } => (Status::Running, Message::SettingsRuntimeFetching),
            Self::Failed => (Status::Error, Message::SettingsRuntimeFailed),
            Self::Ready => (Status::Success, Message::SettingsRuntimeReady),
        }
    }
}

/// What the button of a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentAction {
    Install,
    Update,
    Retry,
}

impl ComponentAction {
    const fn label(self) -> Message {
        match self {
            Self::Install => Message::SettingsRuntimeInstall,
            Self::Update => Message::SettingsRuntimeUpdate,
            Self::Retry => Message::CommonRetry,
        }
    }
}

/// One of them as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentView {
    pub id: ComponentId,
    pub state: ComponentState,
    /// What is said of it instead of what it is for: why it is not there, where it is.
    pub detail: Option<String>,
    /// Empty when nobody says.
    pub version: String,
    /// How much it takes, or how much is to be fetched; 0 when nobody says.
    pub bytes: u64,
    /// `None` when there is nothing to do for the user.
    pub action: Option<ComponentAction>,
    /// The button was pressed in this window, and that goes on.
    pub is_busy: bool,
}

pub(super) fn contents() -> Vec<Message> {
    ComponentId::ALL.into_iter().map(ComponentId::name).chain([Message::SettingsWsl]).collect()
}

/// `bytes` as the released client writes them (`formatBytes`).
#[expect(clippy::cast_precision_loss, reason = "a size to one decimal")]
pub(super) fn size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    match bytes {
        GB.. => format!("{:.1} GB", bytes as f64 / GB as f64),
        MB.. => format!("{:.0} MB", bytes as f64 / MB as f64),
        KB.. => format!("{:.0} KB", bytes as f64 / KB as f64),
        _ => format!("{bytes} B"),
    }
}

fn component(view: &ComponentView, say: &I18nCatalog) -> SettingRow {
    let (id, name) = (view.id, say.text(view.id.name()));
    let key = |part: &str| format!("{}-{part}", id.key());
    let (status, word) = view.state.badge();
    let state = StatusMark::new(key("status"), status).label(word).pill();
    let row = SettingRow::new(id.key(), id.name()).lead(nodes![id.mark()]).badge(nodes![state]);
    let row = if let ComponentState::Fetching { received, total } = view.state {
        let label = say.filled(Message::SettingsRuntimeProgress, name);
        let meter = Meter::new(key("meter"), label, received, total).track().plain();
        row.description(format!("{} / {}", size(received), size(total))).below(nodes![meter])
    } else {
        let version = (!view.version.is_empty()).then(|| say.filled(Message::SettingsRuntimeVersion, &view.version));
        let facts: Vec<_> = version.into_iter().chain((view.bytes > 0).then(|| size(view.bytes))).collect();
        let facts = Text::new(key("size"), facts.join(" · ")).size(TextSize::Caption).muted().digits();
        let is_said = !view.version.is_empty() || view.bytes > 0;
        let words = view.detail.clone().map_or_else(|| id.purpose().into(), ChoiceLabel::Text);
        row.description(words).below(is_said.then(|| facts.into()).into_iter().collect())
    };
    let install = view.action.map(|action| {
        Button::new(key("install"), action.label()).sm().busy(view.is_busy).press(id.asks(INSTALL)).into()
    });
    let stop = matches!(view.state, ComponentState::Fetching { .. }).then(|| {
        let label = say.filled(Message::SettingsRuntimeStop, name);
        IconButton::new(key("stop"), IconName::X, label).sm().press(id.asks(STOP)).into()
    });
    row.control(install.into_iter().chain(stop).collect())
}

/// The Linux subsystem of Windows. No system has one but Windows, and there no project is run in it yet.
fn wsl(is_windows: bool) -> SettingRow {
    let (state, line) = if is_windows {
        (Message::SettingsRuntimeNotYet, Message::SettingsWslPurpose)
    } else {
        (Message::SettingsRuntimeUnsupported, Message::SettingsWslOnlyThere)
    };
    let state = StatusMark::new("settings/wsl-state", Status::Idle).label(state).pill();
    SettingRow::new("settings/wsl", Message::SettingsWsl)
        .lead(nodes![Glyph::new("settings/wsl-mark", IconName::Server).framed(LogoSize::Small).quiet()])
        .badge(nodes![state])
        .description(line)
}

/// The rows, once it is known what of all of them is here.
fn components(props: &ViewProps) -> SettingGroup {
    let group = SettingGroup::new("settings/runtimes", None::<Message>);
    let Some(views) = &props.components else {
        return group.padded().children(nodes![Skeleton::new("settings/runtimes-loading")]);
    };
    let say = I18nCatalog::new(props.language);
    let rows = views.iter().map(|view| Node::from(component(view, &say)));
    group.children(rows.chain([wsl(props.has_wsl).into()]).collect())
}

fn version(version: &VersionView) -> SettingGroup {
    let facts = KeyValueList::new("settings/version-facts")
        .item(String::from("Code Puppy"), version.application.clone())
        .item(Message::SettingsVersionBuild, version.build.clone())
        .item(Message::SettingsVersionEngine, version.engine.clone());
    let check = Button::ghost("settings/updates-check", Message::AccountMenuUpdates).icon(IconName::Refresh);
    let (word, mark) = if version.is_copied {
        (Message::AccountMenuCopied, IconName::Check)
    } else {
        (Message::CommonCopy, IconName::Copy)
    };
    let copy = Button::ghost("settings/version-copy", word).icon(mark);
    let facts = Stack::column("settings/version-words").grow().children(nodes![facts]);
    let row = Stack::row("settings/version-row").gap(12).align(Align::Start).one_line();
    let row = row.children(nodes![facts, check.sm().press(CHECK), copy.sm().press(COPY)]);
    SettingGroup::new("settings/version", Message::SettingsGroupVersion).padded().children(nodes![row])
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    nodes![components(props), version(&props.version)]
}

pub(super) fn command(id: &str) -> Option<FeatureAction> {
    match id {
        CHECK => Some(FeatureAction::CheckForUpdates),
        COPY => Some(FeatureAction::CopyVersion),
        _ => None,
    }
}

/// What a press on a button of the rows asks for, while the row has it.
pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    let id = *ComponentId::ALL.get(index)?;
    let view = props.components.as_ref()?.iter().find(|view| view.id == id)?;
    let is_fetched = matches!(view.state, ComponentState::Fetching { .. });
    match list {
        INSTALL => (view.action.is_some() && !view.is_busy).then_some(FeatureAction::InstallComponent(id)),
        STOP => is_fetched.then_some(FeatureAction::StopComponent(id)),
        _ => None,
    }
}
