//! Windows: the window scope (ADR-059 `LifecycleScope::Window`). Each window keeps its own page, theme,
//! locale, picker and chat, and what every use case keeps in it: its selections, typed drafts and
//! compositions ([`WindowParts`]), of a type the use case has in its own file. Nothing here is a business
//! fact: every window reads the domains' published facts, so a commit in one window is what every window
//! shows on its next frame, while what one window types or selects never reaches another.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, CanonicalDirectory, ElicitationRequestId, SessionId, SurfaceMode, WindowId,
    WorkspaceId,
};
use codepuppy_contracts::primitives::ResourceLease;
use codepuppy_contracts::session::{CommentId, CommentedLine, PromptDelivery};
use codepuppy_contracts::settings::SettingsAuthority;
use codepuppy_session::composer::Offer;
use codepuppy_session::{AttachmentRef, DraftKey};
use codepuppy_settings::DocumentState;
use codepuppy_ui::{Column, Columns, DesktopTheme, Locale, Node, ThemeChoice};
use codepuppy_workspace::DeepLinkRoute;
use feature_customization::{OwnConnectorField, PageDialog, Shown};
use feature_models::CustomProviderField;
use feature_models::providers::PLATFORM_SEARCH_KEY;
use feature_settings::ProblemView;

use crate::application::approval_desk::PresentedApproval;
use crate::application::approvals::SavedRules;
use crate::application::pages::Place;
use crate::application::tool_rules::RulesOf;
use crate::application::{HostError, ProjectQuestion, WindowParts, WorkspacePart};
use crate::bindings::activity::Activity;
use crate::bindings::sidebar::Sidebar;
use crate::bindings::{dialog, palette};
use crate::navigation::Surface;
use crate::runtime::RuntimeDiagnostics;
use crate::shell::SystemAsk;

/// Window size of a real window, in points.
pub const WINDOW_SIZE: (f32, f32) = (1280.0, 800.0);

/// The window-local choices of one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSummary {
    /// The page in the middle. The workspace is never here: it stands beside the chat.
    pub surface: Surface,
    /// What the window was switched to for now; without it the window follows the settings.
    pub theme: Option<ThemeChoice>,
    pub locale: Locale,
    /// The list of the models is open on their page, which keeps it while the window is elsewhere.
    pub picker_open: bool,
    /// The same list is open over the composer, until the window leaves the chat.
    pub composer_picker_open: bool,
}

impl WindowSummary {
    /// Whether the list of the models is open on the page the window shows.
    pub fn picks_model(&self) -> bool {
        if self.surface == Surface::Conversation { self.composer_picker_open } else { self.picker_open }
    }
}

/// The workspace page a window drew. A press on it means the rows and terminals drawn here, whatever
/// another window changed since, and nothing of a folder the window went to since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedWorkspace {
    /// The workspace the window was in; `None` without one.
    pub workspace: Option<WorkspaceId>,
    pub props: feature_workspace::ViewProps,
}

/// What the page of a window was drawn from, where a press finds what it is about by a row or by what is
/// shown in detail. It means the entry drawn there, whatever another window changed since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentedPage {
    /// The page of a chat, or the first one.
    Conversation(Box<feature_conversation::ViewProps>),
    Settings(Box<PresentedSettings>),
    /// The page of the models with the picker.
    Models(Box<feature_models::ViewProps>),
    /// The page 「模型与服务商」, in the same place.
    Providers(Box<feature_models::providers::ProvidersProps>),
    Customization(Box<feature_customization::ViewProps>),
    Automations(Box<feature_automation::ViewProps>),
    Account(Box<feature_account::ViewProps>),
}

impl PresentedPage {
    pub(crate) fn conversation(&self) -> Option<&feature_conversation::ViewProps> {
        if let Self::Conversation(page) = self { Some(page) } else { None }
    }

    pub(crate) fn settings(&self) -> Option<&PresentedSettings> {
        if let Self::Settings(page) = self { Some(page) } else { None }
    }

    pub(crate) fn models(&self) -> Option<&feature_models::ViewProps> {
        if let Self::Models(page) = self { Some(page) } else { None }
    }

    pub(crate) fn customization(&self) -> Option<&feature_customization::ViewProps> {
        if let Self::Customization(page) = self { Some(page) } else { None }
    }

    pub(crate) fn automations(&self) -> Option<&feature_automation::ViewProps> {
        if let Self::Automations(page) = self { Some(page) } else { None }
    }

    pub(crate) fn account(&self) -> Option<&feature_account::ViewProps> {
        if let Self::Account(page) = self { Some(page) } else { None }
    }
}

/// The settings page a window drew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedSettings {
    /// The rules it listed, with where they are saved; `None` until they were read.
    pub(crate) rules: Option<SavedRules>,
    /// Whose rules of the tools it showed.
    pub(crate) tools: Option<RulesOf>,
    pub props: feature_settings::ViewProps,
}

/// What a window showed in its last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Presented {
    pub surface: Surface,
    pub theme: DesktopTheme,
    pub system_dark: bool,
    /// The settings authority the window showed: its edit base.
    pub settings: Option<SettingsAuthority>,
    /// What the document of the settings was then.
    pub document: DocumentState,
    /// The account epoch the window showed; its account presses carry it, so a press in a window
    /// still showing an earlier account is dropped.
    pub account_epoch: AccountEpoch,
    /// Who was signed in then: what is pressed on it is what they want.
    pub account: Option<AccountId>,
    pub followup: PromptDelivery,
    pub font_size: u32,
    /// What was known of the project of its chat, asked or not: whoever trusts it trusts exactly this.
    pub project: Option<ProjectQuestion>,
    /// What the window drew, by the place it stood in.
    pub places: BTreeMap<Place, Node>,
    /// The approval card the window drew, if any: its buttons decide exactly this request.
    pub approval: Option<PresentedApproval>,
    /// The question the window drew, if any: its card settles exactly this one.
    pub elicitation: Option<ElicitationRequestId>,
    /// The draft of the chat the window was in: a notice about a message that went nowhere was of that chat.
    pub draft: Option<DraftKey>,
    /// Where the entries of the sidebar led.
    pub sidebar: Sidebar,
    /// What does not work, as the title bar listed it: a press finds its problem by position.
    pub problems: Vec<ProblemView>,
    /// What goes on in the background, as the title bar listed it: a press finds it by position.
    pub activity: Vec<Activity>,
    /// The lines of the list the composer had open: a press finds its line by position.
    pub offers: Option<Vec<Offer>>,
    /// Where the rows of the open search led: a press finds its own by position.
    pub palette: Option<palette::PaletteRows>,
    /// What the rail beside the chat was drawn from while it was open.
    pub workspace: Option<PresentedWorkspace>,
    /// What the page in the middle was drawn from; `None` for one whose presses do not go by it.
    pub page: Option<PresentedPage>,
}

impl Presented {
    /// The node keyed `key`, wherever in the window it stood.
    pub fn find(&self, key: &str) -> Option<&Node> {
        self.places.values().find_map(|node| node.find(key))
    }
}

/// The chat a window shows: its workspace, that workspace's directory and the session slot
/// (`None` is the new-chat slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSlot {
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
    pub session: Option<SessionId>,
}

impl ChatSlot {
    /// The draft `window` writes in this chat.
    pub(crate) fn draft(&self, window: WindowId) -> DraftKey {
        DraftKey { window, workspace: self.workspace.clone(), session: self.session.clone() }
    }
}

/// Something a window was asked to open and has not opened yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    /// The folder the window starts in. `by_user` says that they named it.
    Folder { directory: CanonicalDirectory, by_user: bool },
    /// The page a link names. A chat of another folder the user goes to themselves (`by_user`) is one too.
    Link { route: DeepLinkRoute, by_user: bool },
    /// The file at `path` of `folder`, which the user has the window go to work in.
    File { folder: CanonicalDirectory, path: String },
    /// A chat in which the assistant is asked `text`, with `files`, about something that happened in `folder`.
    Question { folder: CanonicalDirectory, text: String, files: Vec<AttachmentRef> },
}

/// What is shown of `typed` in a field for a key: a dot for each character.
pub(crate) fn dots(typed: &str) -> String {
    "•".repeat(typed.chars().count())
}

/// A text field of a page whose text is the window's own draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageTextField {
    CustomProvider(CustomProviderField),
    /// The search over the models of the platform.
    PlatformSearch,
    WorkspaceFolder,
    /// What is written about a line of the changes.
    LineComment,
    Attachment,
    /// What a window writes for an automation.
    Automation(feature_automation::TextInput),
    /// The search of the past chats.
    ChatSearch,
    /// The field at this index of the question the conversation page shows. Its text is kept with the
    /// question, for every window that shows it.
    Elicitation(usize),
    /// The path of a file to import into the extensions.
    Import,
    /// What the user types of a connector of their own.
    OwnConnector(OwnConnectorField),
    /// The address of an extension from outside the catalogue.
    SourceAddress,
    /// The search of the Customization Center.
    PackageSearch,
    /// The option at this index of the entry the Customization Center shows; `secret` for one whose value
    /// is never shown.
    Option {
        field: usize,
        secret: bool,
    },
    /// The field at this index of the forms the Customization Center shows for tasks in the cloud.
    CloudTask {
        field: usize,
        is_long: bool,
    },
    /// The words the user puts in place of those of an ability of the engine.
    Builtin,
    /// The address the browser ended at, of a sign-in with the service of a connector.
    SignInAddress,
    /// What the chat is to be called that the dialog asks about.
    ChatName,
    /// The search over everything.
    Palette,
    /// The search of the tools in the settings.
    ToolSearch,
    /// The search of the tools of a package.
    PackageTools,
}

impl PageTextField {
    /// The accessibility key of the field on its page.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::CustomProvider(field) => field.key(),
            Self::PlatformSearch => PLATFORM_SEARCH_KEY,
            Self::WorkspaceFolder => feature_workspace::FOLDER_INPUT_KEY,
            Self::LineComment => feature_workspace::TURN_COMMENT_KEY,
            Self::Attachment => feature_conversation::ATTACHMENT_INPUT,
            Self::Automation(input) => input.key(),
            Self::ChatSearch => feature_conversation::CHAT_SEARCH,
            Self::Elicitation(field) => feature_conversation::elicitation_input(field),
            Self::Import => feature_customization::IMPORT_INPUT_KEY,
            Self::OwnConnector(field) => field.key(),
            Self::SourceAddress => feature_customization::SOURCE_ADDRESS_KEY,
            Self::PackageSearch => feature_customization::SEARCH_KEY,
            Self::Option { field, .. } => feature_customization::option_input(field),
            Self::CloudTask { field, .. } => feature_customization::cloud_task::cloud_task_input(field),
            Self::Builtin => feature_customization::BUILTIN_TEXT_KEY,
            Self::SignInAddress => feature_customization::sign_in::SIGN_IN_ADDRESS,
            Self::ChatName => dialog::NAME_KEY,
            Self::Palette => palette::PALETTE,
            Self::ToolSearch => feature_settings::tool_rules::TOOL_SEARCH,
            Self::PackageTools => feature_customization::TOOL_SEARCH,
        }
    }

    /// Whether Return begins another line in it.
    pub(crate) const fn is_multiline(self) -> bool {
        match self {
            Self::Automation(input) => input.is_multiline(),
            Self::OwnConnector(field) => field.is_multiline(),
            Self::CloudTask { is_long, .. } => is_long,
            Self::Builtin | Self::LineComment => true,
            _ => false,
        }
    }

    /// Whether what is typed into the field is shown as dots and never kept beside it.
    pub(crate) const fn is_secret(self) -> bool {
        matches!(
            self,
            Self::CustomProvider(CustomProviderField::ApiKey)
                | Self::Option { secret: true, .. }
                | Self::OwnConnector(OwnConnectorField::Secrets)
        )
    }
}

/// What the text of a field is of, where that of another one stands under the same key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextOwner {
    Question(ElicitationRequestId),
    Automation(AutomationId),
    /// Of this dialog of the Customization Center, about what it shows there.
    Dialog(Shown, PageDialog),
    /// Of this option or this field of a form there.
    Numbered(feature_customization::NumberedField),
    /// Of the comment on this line that is being written: the one that is there, or a new one.
    Comment(CommentedLine, Option<CommentId>),
    /// Of one terminal instance (by full lease including its unique generation).
    Terminal(ResourceLease),
}

/// What the input method composes in a text field that is no draft and no setting.
pub(crate) struct PageComposition {
    /// The key of the field.
    pub(crate) field: &'static str,
    /// The composition as it shows; empty once it was put where it belongs.
    pub(crate) shown: String,
    pub(crate) owner: Option<TextOwner>,
    /// The system was told to end it.
    pub(crate) ends: bool,
}

impl PageComposition {
    /// Whether the system is still to be told to end what was put where it belongs. Said once: until it heard that,
    /// what it says is not of the text that is there now.
    pub(crate) fn is_to_end(&mut self) -> bool {
        self.shown.is_empty() && !std::mem::replace(&mut self.ends, true)
    }
}

/// Everything one window owns.
pub(crate) struct WindowState {
    pub(crate) summary: WindowSummary,
    /// The columns beside the page.
    pub(crate) columns: Columns,
    /// The chat this window composes in; `None` until a workspace is chosen or a link opens one.
    pub(crate) chat: Option<ChatSlot>,
    /// The input method's open composition in a page text field or the picker's search.
    pub(crate) page_composing: Option<PageComposition>,
    /// Terminal instance an active IME composition belongs to, so commits never cross tabs.
    pub(crate) terminal_composing: codepuppy_workspace::TerminalComposition,
    /// The window took the deep-link stream on its first frame.
    pub(crate) links_ready: bool,
    /// What the window still has to open, in the order it was asked.
    pub(crate) opening: VecDeque<Opening>,
    /// The folder of the first of them is being looked up; the others wait for it.
    pub(crate) looking_up: bool,
    pub(crate) presented: Option<Arc<Presented>>,
    /// What was on the screen when the window's frame began ([`Self::pressed`]).
    on_screen: Option<Arc<Presented>>,
    /// The shared generation of the host its last frame showed.
    pub(crate) rendered_generation: u64,
    /// Something this window shows and not every window does changed since its last frame.
    pub(crate) is_changed: bool,
    /// Why the window's last press, or the background work it queued, failed; until a later press
    /// is accepted.
    pub(crate) job_error: Option<HostError>,
    /// What the window still has to have the system do, in this order.
    pub(crate) asks: Vec<SystemAsk>,
    /// What the use cases keep in this window.
    pub(crate) parts: WindowParts,
}

impl WindowState {
    pub(crate) fn new(summary: WindowSummary, chat: Option<ChatSlot>) -> WindowState {
        WindowState {
            summary,
            columns: Columns::default(),
            chat,
            page_composing: None,
            terminal_composing: codepuppy_workspace::TerminalComposition::default(),
            links_ready: false,
            opening: VecDeque::new(),
            looking_up: false,
            presented: None,
            on_screen: None,
            rendered_generation: 0,
            is_changed: false,
            job_error: None,
            asks: Vec::new(),
            parts: WindowParts::default(),
        }
    }

    /// A frame of the window begins, or the host looks after itself between two of them.
    pub(crate) fn frame_begins(&mut self) {
        self.on_screen.clone_from(&self.presented);
    }

    /// The part `of` the picture a press was made on. What a frame's poll brings is drawn, and so presented,
    /// before the frame hands on the press that waits: that one was made on what was there before, and a row
    /// or a card in its place may be another one by now. `None` before that part was ever drawn.
    pub(crate) fn pressed<T: ?Sized>(&self, of: impl Fn(&Presented) -> Option<&T>) -> Option<&T> {
        self.on_screen.as_deref().and_then(&of).or_else(|| self.presented.as_deref().and_then(&of))
    }

    /// Whether the window shows the page `surface` now: in the middle, or beside the chat.
    pub(crate) fn shows(&self, surface: Surface) -> bool {
        match surface {
            Surface::Workspace => self.columns.shows(Column::Rail, self.is_in_chat()),
            page => self.summary.surface == page,
        }
    }

    /// Whether the window is in the chat mode, which alone has the rail.
    pub(crate) fn is_in_chat(&self) -> bool {
        self.summary.surface.mode() == SurfaceMode::Chat
    }

    /// The page text field keyed `key` with its text, when a page the window shows has it now.
    pub(crate) fn page_text(&self, key: &str) -> Option<(PageTextField, &str)> {
        self.text_among(Surface::ALL.into_iter().filter(|page| self.shows(*page)), key)
    }

    /// [`Self::page_text`], whether the window shows its page or not.
    pub(crate) fn kept_text(&self, key: &str) -> Option<(PageTextField, &str)> {
        self.text_among(Surface::ALL, key)
    }

    fn text_among(&self, pages: impl IntoIterator<Item = Surface>, key: &str) -> Option<(PageTextField, &str)> {
        if key == dialog::NAME_KEY {
            return self.parts.shell().typed_name().map(|name| (PageTextField::ChatName, name));
        }
        if key == palette::PALETTE {
            return self.parts.palette().query().map(|query| (PageTextField::Palette, query));
        }
        if key == feature_customization::sign_in::SIGN_IN_ADDRESS {
            return self.parts.extensions().sign_in().map(|shown| (PageTextField::SignInAddress, shown.typed()));
        }
        pages.into_iter().find_map(|page| self.text_on(page, key))
    }

    fn text_on(&self, page: Surface, key: &str) -> Option<(PageTextField, &str)> {
        match page {
            Surface::Models if key == PLATFORM_SEARCH_KEY => {
                Some((PageTextField::PlatformSearch, self.parts.models().platform_query()))
            }
            Surface::Models => {
                let form = self.parts.models().form()?;
                let field = CustomProviderField::from_key(key)?;
                Some((PageTextField::CustomProvider(field), form.text(field)))
            }
            Surface::Workspace => (key == feature_workspace::FOLDER_INPUT_KEY)
                .then_some((PageTextField::WorkspaceFolder, self.parts.workspace().typed())),
            Surface::Conversation if key == feature_conversation::CHAT_SEARCH => {
                self.parts.conversation().chat_search().map(|query| (PageTextField::ChatSearch, query))
            }
            Surface::Conversation => (key == feature_conversation::ATTACHMENT_INPUT)
                .then_some((PageTextField::Attachment, self.parts.conversation().attachment_input())),
            Surface::Settings => (key == feature_settings::tool_rules::TOOL_SEARCH)
                .then_some((PageTextField::ToolSearch, self.parts.tool_rules().query())),
            Surface::Customization => match key {
                feature_customization::IMPORT_INPUT_KEY => {
                    Some((PageTextField::Import, self.parts.extensions().import_input()))
                }
                feature_customization::SEARCH_KEY => {
                    Some((PageTextField::PackageSearch, self.parts.extensions().search()))
                }
                feature_customization::BUILTIN_TEXT_KEY => {
                    Some((PageTextField::Builtin, self.parts.extensions().builtin_text()))
                }
                feature_customization::TOOL_SEARCH => {
                    Some((PageTextField::PackageTools, &self.parts.extensions().tools.query))
                }
                feature_customization::SOURCE_ADDRESS_KEY => {
                    Some((PageTextField::SourceAddress, self.parts.extensions().sources().address()))
                }
                key => {
                    let field = OwnConnectorField::from_key(key)?;
                    Some((PageTextField::OwnConnector(field), self.parts.extensions().own_text(field)))
                }
            },
            Surface::Automations | Surface::Account => None,
        }
    }

    /// The scheme this window is drawn in; `saved` is the one of the settings, if they can be read.
    pub(crate) fn scheme(&self, saved: Option<ThemeChoice>) -> ThemeChoice {
        self.summary.theme.or(saved).or(self.parts.settings().unsaved_scheme()).unwrap_or_default()
    }

    /// Switches this window to the other of light and dark for now; `saved` as in [`Self::scheme`].
    pub(crate) fn switch_scheme(&mut self, saved: Option<ThemeChoice>) {
        let system_dark = self.presented.as_ref().is_some_and(|presented| presented.system_dark);
        self.summary.theme = Some(self.scheme(saved).toggled(system_dark));
    }

    /// Forgets everything the window typed, selected or was told as the data root is emptied; the page it
    /// shows and its theme stay, and its chat returns to the new-chat slot. Returns what it had.
    pub(crate) fn reset_for_data_clear(&mut self) -> LeftInWindow {
        let left = LeftInWindow { parts: self.parts.forget(), chat: self.chat.clone() };
        self.page_composing = None;
        self.terminal_composing.clear();
        self.presented = None;
        self.on_screen = None;
        self.job_error = None;
        self.leave_session();
        left
    }

    /// The data root was not emptied after all: the window has what [`Self::reset_for_data_clear`] took, beside
    /// what it did since. It is back in its chat unless it went to another folder or chat, or `writes` in a new
    /// one.
    pub(crate) fn return_after_data_clear(&mut self, left: LeftInWindow, writes: bool) {
        let stayed = left.other_folder(self.chat.as_ref()).is_none();
        let LeftInWindow { parts, chat: was } = left;
        self.parts.take_back(parts, stayed);
        if let Some(chat) = self.chat.as_mut().filter(|chat| stayed && !writes && chat.session.is_none()) {
            chat.session = was.and_then(|chat| chat.session);
        }
    }

    /// Whether the window went to a chat the engine does not have.
    pub(crate) fn misses_chat(&self) -> bool {
        self.parts.shell().misses(self.chat.as_ref().and_then(|chat| chat.session.as_ref()))
    }

    /// The chat of the window returns to the new-chat slot.
    pub(crate) fn leave_session(&mut self) {
        if let Some(chat) = self.chat.as_mut() {
            chat.session = None;
        }
    }
}

/// What a window had of the data root as a clear began to empty it.
pub(crate) struct LeftInWindow {
    parts: WindowParts,
    chat: Option<ChatSlot>,
}

impl LeftInWindow {
    /// The folder the window was in and what it had of its page, when `now` it is in another one.
    pub(crate) fn other_folder(&self, now: Option<&ChatSlot>) -> Option<(&WorkspaceId, &WorkspacePart)> {
        let was = &self.chat.as_ref()?.workspace;
        now.is_none_or(|now| now.workspace != *was).then_some((was, self.parts.workspace()))
    }
}

/// The open windows.
pub(crate) struct WindowManager {
    windows: BTreeMap<WindowId, WindowState>,
    /// How often something changed that not every window shows.
    changes: u64,
    /// Has the log of what the windows said.
    diagnostics: Arc<RuntimeDiagnostics>,
}

impl WindowManager {
    pub(crate) fn new(diagnostics: Arc<RuntimeDiagnostics>) -> Self {
        Self { windows: BTreeMap::new(), changes: 0, diagnostics }
    }

    pub(crate) fn insert(&mut self, window: WindowId, state: WindowState) {
        self.windows.insert(window, state);
    }

    pub(crate) fn remove(&mut self, window: WindowId) {
        self.windows.remove(&window);
    }

    pub(crate) fn get(&self, window: &WindowId) -> Option<&WindowState> {
        self.windows.get(window)
    }

    pub(crate) fn get_mut(&mut self, window: &WindowId) -> Option<&mut WindowState> {
        self.windows.get_mut(window)
    }

    pub(crate) fn contains_key(&self, window: &WindowId) -> bool {
        self.windows.contains_key(window)
    }

    pub(crate) fn ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    /// `window` has the system do `ask` with its next poll.
    pub(crate) fn ask_system(&mut self, window: WindowId, ask: SystemAsk) {
        if let Some(state) = self.windows.get_mut(&window) {
            state.asks.push(ask);
        }
    }

    /// Something changed that `window` alone shows: its page and look, where it is scrolled, what is typed in it.
    pub(crate) fn redraw(&mut self, window: WindowId) {
        self.changes += 1;
        if let Some(state) = self.windows.get_mut(&window) {
            state.is_changed = true;
        }
    }

    /// The chat `session` went on: the windows that are in it show that, whatever page they are on.
    pub(crate) fn redraw_chat(&mut self, session: &SessionId) {
        self.changes += 1;
        for state in self.windows.values_mut() {
            state.is_changed |= state.chat.as_ref().is_some_and(|chat| chat.session.as_ref() == Some(session));
        }
    }

    pub(crate) const fn changes(&self) -> u64 {
        self.changes
    }

    /// The window opened last.
    pub(crate) fn newest(&self) -> Option<WindowId> {
        self.windows.keys().last().copied()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &WindowState> {
        self.windows.values()
    }

    /// `window` says why something failed, until a later press of it is accepted.
    pub(crate) fn tell(&mut self, window: WindowId, error: HostError) {
        if let Some(state) = self.windows.get_mut(&window) {
            self.diagnostics.note(|| format!("window {} says: {error}", window.get()));
            state.job_error = Some(error);
            self.redraw(window);
        }
    }

    /// `window` says why a press of it failed; a press that was taken takes back what an earlier one said.
    pub(crate) fn answer(&mut self, window: WindowId, result: Result<(), HostError>) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        match result.err() {
            error if error == state.job_error => {}
            Some(error) => self.tell(window, error),
            None => {
                state.job_error = None;
                self.redraw(window);
            }
        }
    }

    /// `window` does not say `told` any more; a failure it says instead by now stays.
    pub(crate) fn take_back(&mut self, window: WindowId, told: Option<HostError>) {
        if let Some(state) = self.windows.get_mut(&window)
            && told.is_some()
            && state.job_error == told
        {
            state.job_error = None;
            self.redraw(window);
        }
    }

    /// The list of the models is open on the page `window` shows, or not.
    pub(crate) fn show_picker(&mut self, window: WindowId, is_open: bool) {
        let Some(summary) = self.windows.get_mut(&window).map(|state| &mut state.summary) else { return };
        if summary.surface == Surface::Conversation {
            summary.composer_picker_open = is_open;
        } else {
            summary.picker_open = is_open;
        }
    }

    /// `window` shows the settings `shown`: its next edit is based on them.
    pub(crate) fn settings_shown(&mut self, window: WindowId, shown: &Option<SettingsAuthority>) {
        if let Some(presented) = self.windows.get_mut(&window).and_then(|state| state.presented.as_mut()) {
            Arc::make_mut(presented).settings.clone_from(shown);
        }
    }

    /// `window` is not switched to a scheme of its own any more.
    pub(crate) fn follow_scheme(&mut self, window: WindowId) {
        if let Some(state) = self.windows.get_mut(&window) {
            state.summary.theme = None;
        }
    }

    /// The open windows on the page `surface`.
    pub(crate) fn on_page(&self, surface: Surface) -> Vec<WindowId> {
        let shown = self.windows.iter().filter(|(_, state)| state.shows(surface));
        shown.map(|(window, _)| *window).collect()
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut WindowState> {
        self.windows.values_mut()
    }
}
