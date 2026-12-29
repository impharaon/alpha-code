//! Workspace page, the rail beside the chat: what changed, the files of the open folder, its terminals and
//! the file that is open, each under a tab.
//!
//! The page is pure. It never sees file bytes it has not been handed: the preview domain decides
//! what may be shown, and this page only draws the state it reports. A preview that is refused or
//! whose bytes do not match their record has no body to draw, so nothing of it can linger.
//! Terminals are leases owned by the workspace; switching tabs or pages never asks to close one.
//!
//! [`view`] draws the page from [`ViewProps`]; every string it shows is a typed catalog
//! [`Message`].
#![forbid(unsafe_code)]

mod comments;
mod files;
mod preview;
mod produced;
mod review;
mod terminals;
mod turn;

use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{LeaseId, ResourceLease, RevisionToken};
use codepuppy_contracts::terminal::TerminalView;
pub use comments::{
    TURN_COMMENT_CANCEL_COMMAND, TURN_COMMENT_EDITOR_KEY, TURN_COMMENT_KEY, TURN_COMMENT_SAVE_COMMAND,
    TURN_COMMENTS_KEY, TurnNote,
};
pub use produced::{ProducedScope, RunFileState, RunFileView, RunView, RunsState, TasksView};
pub use turn::{
    TURN_ALL_COMMAND, TURN_KEY, TURN_LAYOUT_KEY, TURN_READ_COMMAND, TurnAction, TurnChangesView, TurnPlace, TurnState,
};

use codepuppy_ui::components::{Item, JsonRow, MarkdownFile, TabbedPage, Tabs, markdown_link};
use codepuppy_ui::{Command, DrawnFor, IconName, Message, Node, TerminalAct, UiIntent};

/// Key of the tabs of the page.
pub const TABS_KEY: &str = "workspace/tabs";
/// Accessibility key of the page's one typed line; the shell routes typed text to it while focused. It
/// is the folder path while no folder is open or another one is chosen, and the selected line of a file
/// that is edited.
pub const FOLDER_INPUT_KEY: &str = "workspace/folder-input";
/// Key of the list of folders the user goes on in.
pub const FOLDERS_KEY: &str = "workspace/folders";
/// Shared key of the rows of [`FOLDERS_KEY`].
pub const FOLDER_OPTION_KEY: &str = "workspace/folder-option";
/// Key of the way to the folder whose files are listed: the open one first.
pub const WAY_KEY: &str = "workspace/way";
/// Key of the menu of the open folder, behind a right click on [`WAY_KEY`].
pub const FOLDER_MENU_KEY: &str = "workspace/folder-menu";
/// Key of the list of files; the row of each has the key [`tree_row_key`](codepuppy_ui::components::tree_row_key)
/// makes of it and the name.
pub const FILES_KEY: &str = "workspace/files";
/// Key of the changed files list.
pub const CHANGES_KEY: &str = "workspace/changes";
/// Key of the unified diff lines of the selected change.
pub const HUNKS_KEY: &str = "workspace/hunks";
/// Key of the lines a save of the file that is edited changes.
pub const DRAFT_DIFF_KEY: &str = "workspace/draft-diff";
/// Key of the tabs of the terminals.
pub const TERMINALS_KEY: &str = "workspace/terminals";
/// Which terminal the button of its tab closes.
pub const CLOSE_TERMINALS_KEY: &str = "workspace/terminal-closes";
/// Key of the selected terminal's screen; the shell routes keys, pastes and the input method to its program
/// while it has the focus.
pub const TERMINAL_SCREEN_KEY: &str = "workspace/terminal-screen";
/// Key of the lines of the file that is edited, with the rows that add and remove one.
pub const DRAFT_KEY: &str = "workspace/draft";
/// Shared key of the rows of [`DRAFT_KEY`].
pub const DRAFT_OPTION_KEY: &str = "workspace/draft-line";
/// Key of the region with the image or the pages of a document, or that the native web view is placed over.
pub const PREVIEW_SURFACE_KEY: &str = "workspace/preview-surface";

/// Key of the picture of an image, in [`PREVIEW_SURFACE_KEY`].
pub const PICTURE_KEY: &str = "workspace/preview-picture";
/// Key of the choice between a text in Markdown as it reads and as it is written.
pub const READ_AS_KEY: &str = "workspace/preview-reads";
/// Key of a text in Markdown as it reads, and of its links.
pub const MARKDOWN_KEY: &str = "workspace/preview-markdown";
/// Says of which table or chart in it the numbers are kept as a file.
const TABLES_KEY: &str = "workspace/preview-tables";
/// Key of the menu of the file that is open.
pub const FILE_MENU_KEY: &str = "workspace/file-menu";
/// Key of the menu that says which changes are shown.
pub const REVIEW_MENU_KEY: &str = "workspace/review-menu";
/// Chooses which changes are shown.
pub const REVIEW_SHOWN_KEY: &str = "workspace/review-shown";
pub const CLOSE_PREVIEW_COMMAND: &str = "workspace.preview.close";
pub const VIEW_GOT_IT_COMMAND: &str = "workspace.view.got-it";
pub const PREVIEW_BACK_COMMAND: &str = "workspace.preview.back";
pub const PREVIEW_FORWARD_COMMAND: &str = "workspace.preview.forward";
pub const PREVIEW_RELOAD_COMMAND: &str = "workspace.preview.reload";
pub const ZOOM_FIT_COMMAND: &str = "workspace.preview.zoom-fit";
pub const ZOOM_ACTUAL_COMMAND: &str = "workspace.preview.zoom-actual";
pub const ZOOM_OUT_COMMAND: &str = "workspace.preview.zoom-out";
pub const ZOOM_IN_COMMAND: &str = "workspace.preview.zoom-in";
/// Chooses which files the list has.
pub const FILES_SHOWN_KEY: &str = "workspace/files-shown";
/// The documents the chat wrote.
pub const PRODUCED_KEY: &str = "workspace/produced-files";
/// Chooses whose files are listed of what was made.
pub const PRODUCED_SCOPE_KEY: &str = "workspace/produced-scope";
/// The files of the tasks, all of them in one list.
pub const RUN_FILES_KEY: &str = "workspace/task-files";
/// The tasks. A choice has the files fetched that the cloud still has of one.
pub const RUN_FETCH_KEY: &str = "workspace/tasks";
pub const READ_FOLDER_COMMAND: &str = "workspace.files.read";
pub const PRODUCED_READ_COMMAND: &str = "workspace.produced.read";
/// Shows the file of the preview in the quick look of macOS.
pub const QUICK_LOOK_COMMAND: &str = "workspace.file.quick-look";
/// Copies the picture the preview shows.
pub const COPY_IMAGE_COMMAND: &str = "workspace.preview.copy-image";
pub const OPEN_FOLDER_COMMAND: &str = "workspace.folder.open";
pub const CLOSE_FOLDER_COMMAND: &str = "workspace.folder.close";
pub const KEEP_FOLDER_COMMAND: &str = "workspace.folder.keep";
pub const SWITCH_FOLDER_COMMAND: &str = "workspace.folder.switch";
pub const OPEN_WITH_COMMAND: &str = "workspace.file.open-with";
pub const REVEAL_FILE_COMMAND: &str = "workspace.file.reveal";
pub const SAVE_COPY_COMMAND: &str = "workspace.file.save-copy";
pub const EDIT_FILE_COMMAND: &str = "workspace.file.edit";
pub const SAVE_FILE_COMMAND: &str = "workspace.file.save";
pub const OVERWRITE_FILE_COMMAND: &str = "workspace.file.overwrite";
pub const DISCARD_FILE_COMMAND: &str = "workspace.file.discard";
pub const NEW_TERMINAL_COMMAND: &str = "workspace.terminal.new";

/// A folder the user can go on in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChoiceView {
    pub directory: CanonicalDirectory,
    pub label: String,
}

/// A page of the rail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkspaceTab {
    /// What changed.
    Review,
    #[default]
    Files,
    Terminal,
    /// The file that is open.
    Preview,
}

impl WorkspaceTab {
    pub const fn message(self) -> Message {
        match self {
            Self::Review => Message::WorkspaceReviewLabel,
            Self::Files => Message::WorkspaceFileTreeLabel,
            Self::Terminal => Message::WorkspaceTerminalTab,
            Self::Preview => Message::WorkspacePreviewLabel,
        }
    }

    /// The accessibility key of its tab.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Review => "workspace/tab-review",
            Self::Files => "workspace/tab-files",
            Self::Terminal => "workspace/tab-terminal",
            Self::Preview => "workspace/tab-preview",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Review => IconName::GitCompare,
            Self::Files => IconName::Folder,
            Self::Terminal => IconName::Terminal,
            Self::Preview => IconName::File,
        }
    }
}

/// What the tabs of the rail depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RailState {
    pub has_folder: bool,
    /// There is a chat, which changes files, or the user looks at what git says of the folder without one.
    pub has_review: bool,
    /// A file is open.
    pub has_preview: bool,
}

impl RailState {
    /// The tabs there are, in their order.
    fn tabs(self) -> impl Iterator<Item = WorkspaceTab> {
        use WorkspaceTab::{Files, Preview, Review, Terminal};
        let is_there = move |tab: &WorkspaceTab| match tab {
            Review => self.has_folder && self.has_review,
            Files => true,
            Terminal => self.has_folder,
            Preview => self.has_preview,
        };
        [Review, Files, Terminal, Preview].into_iter().filter(is_there)
    }

    /// The page that is seen when `chosen` was chosen last: the files while there is no such page.
    pub fn shown(self, chosen: WorkspaceTab) -> WorkspaceTab {
        if self.tabs().any(|tab| tab == chosen) { chosen } else { WorkspaceTab::Files }
    }
}

/// Which changes are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReviewShown {
    /// Those of the last turn of the chat.
    #[default]
    Turn,
    /// Everything git says of the folder.
    All,
}

impl ReviewShown {
    pub const ALL: [ReviewShown; 2] = [ReviewShown::Turn, ReviewShown::All];

    const fn message(self) -> Message {
        match self {
            Self::Turn => Message::WorkspaceTurnLabel,
            Self::All => Message::WorkspaceReviewAll,
        }
    }
}

/// Which files the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FilesShown {
    #[default]
    All,
    /// The documents the chat wrote.
    Produced,
}

impl FilesShown {
    pub const ALL: [FilesShown; 2] = [FilesShown::All, FilesShown::Produced];

    const fn message(self) -> Message {
        match self {
            Self::All => Message::WorkspaceFilesAll,
            Self::Produced => Message::WorkspaceFilesProduced,
        }
    }
}

/// A document the chat wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducedFileView {
    /// Workspace-relative path.
    pub path: String,
    /// It passed the check of the tool that wrote it, and is still that file.
    pub is_checked: bool,
}

/// What is known of the documents the chat wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProducedState {
    #[default]
    Reading,
    Failed,
    /// The latest first.
    Files(Vec<ProducedFileView>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileNodeKind {
    Folder,
    File,
    /// Says how many entries of a long folder are not listed. Pressing it lists the next batch, as
    /// long as there are `more` that can be listed.
    Omitted {
        more: bool,
    },
}

/// One row of the files, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTreeItemView {
    /// Workspace-relative path.
    pub path: String,
    pub name: String,
    pub kind: FileNodeKind,
    /// Edited and not yet saved.
    pub dirty: bool,
    /// Protected from edits by the workspace policy.
    pub protected: bool,
}

/// What is known of the files of the folder that is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FilesState {
    #[default]
    Reading,
    /// It could not be read, or is gone.
    Failed,
    /// The folders first.
    Listed(Vec<FileTreeItemView>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl ChangeKind {
    /// The status letter version control shows.
    const fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
        }
    }
}

/// One changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFileView {
    pub path: String,
    pub kind: ChangeKind,
    /// `None` when they were not counted.
    pub additions: Option<u32>,
    pub deletions: u32,
    /// What the file held then, `None` when there was none.
    pub seen: Option<RevisionToken>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLineView {
    pub kind: DiffLineKind,
    pub text: String,
}

/// One hunk of the selected change's unified diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnifiedDiffHunkView {
    /// The `@@ -a,b +c,d @@` header line.
    pub header: String,
    pub lines: Vec<DiffLineView>,
}

/// One terminal, bound to the lease that keeps its process alive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalTabView {
    pub lease: ResourceLease,
    pub title: String,
    pub running: bool,
    /// Its program ran and has ended.
    pub ended: bool,
}

/// The selected terminal as it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPane {
    pub view: Arc<TerminalView>,
    /// Whether it has the keyboard.
    pub has_focus: bool,
    /// The program it was opened with.
    pub shell: Option<String>,
    /// That program runs behind a fence, which closes some of the user's own configuration to it.
    pub fenced: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutoSaveStatus {
    #[default]
    Off,
    Saving,
    Saved,
    Failed,
    /// It may be in the file or not.
    Unconfirmed,
}

impl AutoSaveStatus {
    pub(crate) const fn message(self) -> Message {
        match self {
            Self::Off => Message::WorkspaceAutoSaveOff,
            Self::Saving => Message::WorkspaceAutoSaveSaving,
            Self::Saved => Message::WorkspaceAutoSaveSaved,
            Self::Failed => Message::WorkspaceAutoSaveFailed,
            Self::Unconfirmed => Message::WorkspaceAutoSaveUnconfirmed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OfficeKindView {
    Docx,
    Xlsx,
    Pptx,
    Pdf,
}

/// The format badge of the preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewFormat {
    Code,
    Markdown,
    Image,
    Office(OfficeKindView),
    Sound,
    Film,
    /// Documents and rich blocks in the networkless HTML preview sandbox.
    HtmlSandbox,
    McpApp,
}

impl PreviewFormat {
    /// Format identifier shown as is in every language.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Code => "</>",
            Self::Markdown => "MD",
            Self::Image => "IMG",
            Self::Office(OfficeKindView::Docx) => "DOCX",
            Self::Office(OfficeKindView::Xlsx) => "XLSX",
            Self::Office(OfficeKindView::Pptx) => "PPTX",
            Self::Office(OfficeKindView::Pdf) => "PDF",
            Self::Sound => "AUDIO",
            Self::Film => "VIDEO",
            Self::HtmlSandbox => "HTML",
            Self::McpApp => "MCP",
        }
    }
}

/// Whether the shown content was proven against a recorded digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntegrityBadge {
    Verified,
    Unverified,
}

/// What a ready preview draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewBodyView {
    Text {
        text: Arc<str>,
        /// The file goes on after it.
        more: bool,
        laid: TextLaid,
    },
    /// The pages of an Office document or PDF, in [`PREVIEW_SURFACE_KEY`].
    Document {
        pages: Vec<DocumentPageView>,
        /// The document says more than `pages` do.
        more: bool,
        /// They stand in for the document itself, which no view could lay out.
        instead: bool,
    },
    /// An image and what is known of it, in [`PREVIEW_SURFACE_KEY`].
    Image(ImageView),
    /// The native web view the preview domain places over [`PREVIEW_SURFACE_KEY`].
    NativeSurface,
}

/// How the words of a text stand on the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TextLaid {
    /// As the lines of the file.
    #[default]
    Lines,
    /// As a file in Markdown reads. Its source is there as lines.
    Page(MarkdownFile),
    /// As the rows of a table, the first of them its head.
    Table {
        rows: Arc<[Vec<String>]>,
        /// The file has more rows.
        more: bool,
        /// At least one shown row has more columns.
        more_columns: bool,
    },
    /// As the tree of a JSON document.
    Tree {
        rows: Vec<JsonRow>,
        /// The document has more than these.
        more: bool,
    },
    /// As lines, for the file is no JSON although its name says so.
    NoJson,
}

/// What one page, sheet or slide says, laid out for a font of fixed width.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentPageView {
    /// The name of a sheet or the title of a slide.
    pub title: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageView {
    /// `None` for bytes that are no known image.
    pub media_type: Option<&'static str>,
    /// Width and height in pixels.
    pub size: Option<(u32, u32)>,
    pub bytes: u64,
    /// The words of a drawing, and whether it has more.
    pub words: String,
    pub more: bool,
    pub picture: PictureView,
}

/// What is there of the pixels of an image.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum PictureView {
    /// An image that has none to show, such as a drawing.
    #[default]
    None,
    Decoding,
    /// Four bytes a pixel: red, green, blue and straight alpha, rows from the top.
    Drawn {
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
    },
    /// The image is cut or altered, or could not be decoded now.
    Unreadable,
}

impl std::fmt::Debug for PictureView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Decoding => f.write_str("Decoding"),
            Self::Drawn { width, height, .. } => write!(f, "Drawn({width} x {height})"),
            Self::Unreadable => f.write_str("Unreadable"),
        }
    }
}

/// The preview state as the preview domain reports it. Only `Ready` carries a body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PreviewPaneState {
    #[default]
    Empty,
    Loading {
        format: Option<PreviewFormat>,
        /// How many bytes of it are read, and of how many where that is known.
        read: Option<(u64, Option<u64>)>,
    },
    Ready {
        format: PreviewFormat,
        /// `None` for a live view that has no bytes to verify.
        integrity: Option<IntegrityBadge>,
        body: PreviewBodyView,
    },
    NotAuthorised,
    IntegrityMismatch,
    Unsupported,
    /// Reading it again would not help.
    TooLarge,
    /// The file was deleted or moved away.
    Gone,
    /// The operating system does not let this user read it.
    NoPermission,
    /// The document could not be turned into pages.
    NotConverted,
    /// The view of a connector is not there, or not any more.
    NoView(ViewProblem),
    Failed,
}

/// Why there is no view of a connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewProblem {
    Invalid,
    Disconnected,
    Denied,
    NotDrawn,
}

impl ViewProblem {
    const fn message(self) -> Message {
        match self {
            Self::Invalid => Message::ConnectorViewInvalid,
            Self::Disconnected => Message::ConnectorViewDisconnected,
            Self::Denied => Message::ConnectorViewDenied,
            Self::NotDrawn => Message::ConnectorViewNotDrawn,
        }
    }
}

/// What is known of the view of a connector beside its page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectorViewFacts {
    /// In the words of the connector.
    pub title: Option<String>,
    /// Its page was kept from an address, and the user does not know yet.
    pub was_blocked: bool,
}

/// How large the document in a native view stands there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoomView {
    /// In percent; `None` while it is as wide as the view.
    pub percent: Option<u16>,
    pub can_shrink: bool,
    pub can_grow: bool,
}

/// What the user does to the size of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoomStep {
    FitWidth,
    ActualSize,
    Smaller,
    Larger,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewPaneView {
    pub can_back: bool,
    pub can_forward: bool,
    /// The file of the folder it is on, by its path in it; `None` for anything else.
    pub file: Option<String>,
    /// The block of an answer it is on, by its language.
    pub answer: Option<String>,
    /// The file it is on that is only in the answer of a call, by its name.
    pub given: Option<String>,
    /// The view of a connector it is on.
    pub view: Option<ConnectorViewFacts>,
    /// What a native view shows can be made larger and smaller.
    pub zoom: Option<ZoomView>,
    /// The native view still lays the document out and shows nothing of it.
    pub laying_out: bool,
    pub state: PreviewPaneState,
}

impl PreviewPaneView {
    /// Whether it is on a block that is drawn and not read: it has no text to turn to.
    fn is_drawn_block(&self) -> bool {
        self.answer.as_ref().is_some_and(|language| !matches!(language.as_str(), "md" | "markdown"))
    }

    /// What it is shown as, once that is known.
    const fn format(&self) -> Option<PreviewFormat> {
        match &self.state {
            PreviewPaneState::Loading { format, .. } => *format,
            PreviewPaneState::Ready { format, .. } => Some(*format),
            _ => None,
        }
    }

    /// The file to load again after its last load failed.
    fn to_reload(&self) -> Option<&String> {
        use PreviewPaneState::{Failed, Gone, NoPermission, NotConverted};
        self.file.as_ref().filter(|_| matches!(self.state, Gone | NoPermission | NotConverted | Failed))
    }

    /// Whether a picture is seen in it, which can be copied then: one that is drawn here, or in the native view.
    const fn has_picture(&self) -> bool {
        match &self.state {
            PreviewPaneState::Ready { body: PreviewBodyView::Image(shown), .. } => {
                matches!(shown.picture, PictureView::Drawn { .. })
            }
            PreviewPaneState::Ready { format: PreviewFormat::Image, body: PreviewBodyView::NativeSurface, .. } => {
                !self.laying_out
            }
            _ => false,
        }
    }

    /// The step `command` asks for, when there is one from here.
    fn zoom_step(&self, command: &str) -> Option<ZoomStep> {
        let zoom = self.zoom?;
        match command {
            ZOOM_FIT_COMMAND => zoom.percent.map(|_| ZoomStep::FitWidth),
            ZOOM_ACTUAL_COMMAND => (zoom.percent != Some(100)).then_some(ZoomStep::ActualSize),
            ZOOM_OUT_COMMAND => zoom.can_shrink.then_some(ZoomStep::Smaller),
            ZOOM_IN_COMMAND => zoom.can_grow.then_some(ZoomStep::Larger),
            _ => None,
        }
    }

    /// The file for another program, whatever became of its preview. One that may not be shown is handed to
    /// nobody, and one that is gone cannot be.
    fn to_hand_on(&self) -> Option<&String> {
        use PreviewPaneState::{Empty, Gone, IntegrityMismatch, NotAuthorised};
        self.file.as_ref().filter(|_| !matches!(self.state, Empty | Gone | IntegrityMismatch | NotAuthorised))
    }
}

/// What puts an edit into its file after a save that did not work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DraftStep {
    /// The same save again.
    #[default]
    Save,
    /// Write over the version on the disk, which the page shows beside the edit.
    Overwrite,
    /// Write the file that is gone anew.
    Recreate,
    /// Look what the file holds; nothing is written.
    LookUp,
    /// None: this is no file to write any more. The edit is given up, or left while another file is open.
    Elsewhere,
}

/// Why the edit is not in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DraftProblemView {
    pub message: Message,
    pub step: DraftStep,
}

/// The file of the preview while it is edited, line by line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftView {
    pub path: String,
    /// The lines listed now, each with its index in the file.
    pub lines: Vec<(usize, String)>,
    /// How many lines the file has.
    pub line_count: usize,
    /// The line [`FOLDER_INPUT_KEY`] types in; `None` while that goes elsewhere.
    pub selected: Option<usize>,
    /// It says something its file does not.
    pub changed: bool,
    pub saving: bool,
    /// Why the last save did not work.
    pub problem: Option<DraftProblemView>,
    /// Everything a save changes in the file as it is known now.
    pub diff: Vec<UnifiedDiffHunkView>,
    /// The file holds no text any more, so nobody can say what a save changes.
    pub incomparable: bool,
    /// What somebody else made of it, which [`DraftStep::Overwrite`] writes over: that version, and no later one.
    pub outside: Option<RevisionToken>,
}

/// One row of [`DRAFT_KEY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftRow {
    /// Counts the lines above or below those listed, and lists them from this one on.
    List {
        from: usize,
        count: usize,
    },
    Line(usize),
    Insert,
    Remove,
}

impl DraftView {
    fn step(&self) -> DraftStep {
        self.problem.map(|problem| problem.step).unwrap_or_default()
    }

    /// The button that puts the edit into its file, with what it asks for; `None` when nothing would.
    fn save_button(&self) -> Option<(&'static str, Message, &'static str)> {
        Some(match self.step() {
            DraftStep::Save => ("workspace/file-save", Message::WorkspaceFileSave, SAVE_FILE_COMMAND),
            DraftStep::LookUp => ("workspace/file-save", Message::WorkspaceFileLookUp, SAVE_FILE_COMMAND),
            DraftStep::Overwrite => {
                ("workspace/file-overwrite", Message::WorkspaceFileOverwrite, OVERWRITE_FILE_COMMAND)
            }
            DraftStep::Recreate => ("workspace/file-overwrite", Message::WorkspaceFileRecreate, OVERWRITE_FILE_COMMAND),
            DraftStep::Elsewhere => return None,
        })
    }

    /// Whether that button does something now.
    fn can_save(&self) -> bool {
        (self.changed || self.problem.is_some()) && !self.saving
    }

    /// The rows in display order, the two that change the selected line right below it.
    fn rows(&self) -> Vec<DraftRow> {
        let first = self.lines.first().map_or(0, |(index, _)| *index);
        let after = self.lines.last().map_or(0, |(index, _)| index + 1);
        let mut rows = Vec::with_capacity(self.lines.len() + 4);
        if first > 0 {
            rows.push(DraftRow::List { from: first.saturating_sub(self.lines.len()), count: first });
        }
        for (index, _) in &self.lines {
            rows.push(DraftRow::Line(*index));
            if self.selected == Some(*index) {
                rows.extend([DraftRow::Insert, DraftRow::Remove]);
            }
        }
        if after < self.line_count {
            rows.push(DraftRow::List { from: after, count: self.line_count - after });
        }
        rows
    }
}

/// Whether the file that is open can be edited here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileEdit {
    /// It is no text, or no file of the folder.
    #[default]
    No,
    /// The workspace policy keeps it as it is.
    Protected,
    Yes,
}

/// What git says of the folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ChangesState {
    /// It was not asked yet.
    #[default]
    Unasked,
    /// It gave no answer, for this reason. That is not a folder without changes.
    Failed(Message),
    Listed(Vec<ChangedFileView>),
}

impl ChangesState {
    /// The changed files; none while they are not known.
    pub fn listed(&self) -> &[ChangedFileView] {
        if let Self::Listed(changes) = self { changes } else { &[] }
    }

    /// Git gave no answer now, for the reason `why`. The files it listed before stay; that there are none is not said
    /// any more.
    pub fn not_read(&mut self, why: Message) {
        if self.listed().is_empty() {
            *self = Self::Failed(why);
        }
    }
}

/// Everything the page draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub directory: Option<CanonicalDirectory>,
    /// How wide the page is, in points.
    pub width: u16,
    /// The window is in a chat, which changes files. A new one has none yet.
    pub has_chat: bool,
    /// The page that was chosen last. [`RailState::shown`] says which one is seen.
    pub tab: WorkspaceTab,
    pub files_shown: FilesShown,
    /// The folder whose files are listed, by its path in the open one; empty for that one itself.
    pub folder: String,
    pub files: FilesState,
    pub produced: ProducedState,
    pub tasks: TasksView,
    pub review_shown: ReviewShown,
    pub changes: ChangesState,
    pub selected_change: Option<String>,
    /// Hunks of `selected_change`.
    pub hunks: Vec<UnifiedDiffHunkView>,
    /// Lines omitted at the end of a cut diff of `selected_change`.
    pub omitted_diff_lines: usize,
    pub turn: TurnState,
    /// The comment that is being written about a line that `turn` does not have.
    pub loose_comment: Option<TurnNote>,
    pub auto_save: AutoSaveStatus,
    pub terminals: Vec<TerminalTabView>,
    pub selected_terminal: Option<LeaseId>,
    /// The selected terminal as it is shown.
    pub terminal: Option<TerminalPane>,
    /// The line typed into [`FOLDER_INPUT_KEY`].
    pub typed: String,
    /// Another folder is being chosen while `directory` stays open.
    pub switching: bool,
    /// The folders that can be opened at once, the default one or the last one first.
    pub folders: Vec<FolderChoiceView>,
    /// The Finder shows the files of this computer.
    pub has_finder: bool,
    pub preview: PreviewPaneView,
    /// Where the versions of a conflict lie that did not go into the file the preview shows.
    pub beside: Vec<String>,
    /// What is said of each version a save took the place of while another program could still write into it, with where
    /// it lies.
    pub still_open: Vec<String>,
    /// A text in Markdown is shown as it is written.
    pub shows_source: bool,
    pub edit: FileEdit,
    /// The edit of the file the preview shows.
    pub draft: Option<DraftView>,
}

impl ViewProps {
    /// A page for `directory` with nothing listed yet.
    pub fn for_directory(directory: Option<CanonicalDirectory>) -> Self {
        Self {
            directory,
            width: 400,
            has_chat: false,
            tab: WorkspaceTab::default(),
            files_shown: FilesShown::default(),
            folder: String::new(),
            files: FilesState::default(),
            produced: ProducedState::default(),
            tasks: TasksView::default(),
            review_shown: ReviewShown::default(),
            changes: ChangesState::default(),
            selected_change: None,
            hunks: Vec::new(),
            omitted_diff_lines: 0,
            turn: TurnState::default(),
            loose_comment: None,
            auto_save: AutoSaveStatus::default(),
            terminals: Vec::new(),
            selected_terminal: None,
            terminal: None,
            typed: String::new(),
            switching: false,
            folders: Vec::new(),
            has_finder: false,
            preview: PreviewPaneView::default(),
            beside: Vec::new(),
            still_open: Vec::new(),
            shows_source: false,
            edit: FileEdit::default(),
            draft: None,
        }
    }

    fn selected_terminal(&self) -> Option<&TerminalTabView> {
        let selected = self.selected_terminal?;
        self.terminals.iter().find(|terminal| terminal.lease.lease_id == selected)
    }

    /// What its tabs depend on.
    pub fn rail(&self) -> RailState {
        RailState {
            has_folder: self.directory.is_some(),
            has_review: self.has_chat || self.review_shown == ReviewShown::All,
            has_preview: self.preview.state != PreviewPaneState::Empty || self.draft.is_some(),
        }
    }

    /// Whether `tab` is the page that is seen.
    fn is_on(&self, tab: WorkspaceTab) -> bool {
        self.rail().shown(self.tab) == tab
    }

    /// Whether the page lists `files` now.
    fn lists(&self, files: FilesShown) -> bool {
        self.directory.is_some() && self.is_on(WorkspaceTab::Files) && self.files_shown == files
    }

    /// Whether the page shows `changes` now.
    fn reviews(&self, changes: ReviewShown) -> bool {
        self.is_on(WorkspaceTab::Review) && self.review_shown == changes
    }

    /// Whether the typed line names a folder: there is none yet, or another one is chosen.
    const fn types_folder(&self) -> bool {
        self.directory.is_none() || self.switching
    }

    /// Whether the file that is open is a text in Markdown, which is shown in two ways.
    fn reads_markdown(&self) -> bool {
        self.draft.is_none() && !self.preview.is_drawn_block() && self.markdown().is_some()
    }

    /// The address of the link with this number in a text in Markdown.
    fn link_of_page(&self, number: usize) -> Option<String> {
        let PreviewPaneState::Ready { body: PreviewBodyView::Text { text, laid, .. }, .. } = &self.preview.state else {
            return None;
        };
        if let TextLaid::Page(file) = laid { file.link(number) } else { markdown_link(text, number) }
    }

    /// Whether a text in Markdown is seen as it reads.
    fn draws_markdown(&self) -> bool {
        self.draws_block() || (self.reads_markdown() && !self.shows_source)
    }

    /// Whether a block of an answer is seen as it is drawn there.
    fn draws_block(&self) -> bool {
        self.draft.is_none() && self.preview.is_drawn_block() && self.markdown().is_some()
    }

    fn markdown(&self) -> Option<&str> {
        match &self.preview.state {
            PreviewPaneState::Ready {
                format: PreviewFormat::Markdown,
                body: PreviewBodyView::Text { text, .. },
                ..
            } => Some(text),
            _ => None,
        }
    }

    /// Whether the typed line is one of the file that is edited.
    fn types_file(&self) -> bool {
        !self.types_folder() && self.draft.as_ref().is_some_and(|draft| draft.selected.is_some())
    }

    /// The folder path typed so far; blank ones name nothing.
    fn typed_folder(&self) -> Option<&str> {
        Some(self.typed.trim()).filter(|path| self.types_folder() && !path.is_empty())
    }
}

/// What a button of a changed file asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeAction {
    Open,
    Stage,
    Revert,
}

impl ChangeAction {
    const ALL: [ChangeAction; 3] = [ChangeAction::Open, ChangeAction::Stage, ChangeAction::Revert];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    /// Open the folder already typed, or let the user choose one in the dialog of the system.
    ChooseDirectory,
    /// Show the folders another one than the open one is chosen from.
    SwitchDirectory,
    /// Stay in the open folder after all.
    KeepDirectory,
    /// Open the folder at this path, as it was typed or picked.
    OpenDirectory {
        path: String,
    },
    CloseWorkspace,
    SelectTab(WorkspaceTab),
    /// Go to these changes.
    ShowReview(ReviewShown),
    ShowFiles(FilesShown),
    /// Read the files of the folder again, which could not be read.
    ReadFolder,
    /// Read what was made again, which could not be read.
    ReadProduced,
    ShowProduced(ProducedScope),
    /// Fetch the files of this task again, which could not be had.
    FetchRun {
        run: String,
    },
    /// List the files of this folder; an empty path names the open one itself.
    ShowFolder {
        path: String,
    },
    /// List the next batch of a long folder; an empty path names the workspace's own.
    LoadMoreFiles {
        folder: String,
    },
    /// Open the file in the preview pane.
    OpenFile {
        path: String,
    },
    /// Do this to a changed file, which is the one that was `seen` ([`ChangedFileView::seen`]).
    Change {
        path: String,
        seen: Option<RevisionToken>,
        action: ChangeAction,
    },
    /// Read what the last turn changed.
    Review(TurnAction),
    /// Edit this file, or go on with it.
    EditFile {
        path: String,
    },
    /// Type in this line of the edited file from now on.
    EditLine {
        path: String,
        index: usize,
    },
    /// List the lines of the edited file from this one on.
    ListLines {
        path: String,
        from: usize,
    },
    /// Add a line below the one that is typed in.
    InsertLine {
        path: String,
    },
    /// Take the line that is typed in away.
    RemoveLine {
        path: String,
    },
    /// Write the edited file, or look what became of a save whose outcome is not known.
    SaveFile {
        path: String,
    },
    /// Write the edited file over the version the page shows, or anew when it is gone.
    OverwriteFile {
        path: String,
    },
    /// Give the edit up; the file stays as it is.
    DiscardFile {
        path: String,
    },
    NewTerminal,
    SelectTerminal {
        lease: LeaseId,
    },
    /// Release this terminal's lease; only ever asked for by its close button.
    CloseTerminal {
        lease: ResourceLease,
    },
    /// What the pointer did to this terminal, or how much room it has.
    ActOnTerminal {
        lease: ResourceLease,
        act: TerminalAct,
    },
    /// Close the file that is open.
    ClosePreview,
    /// The user knows that the view of a connector was kept from an address.
    KnowViewBlocked,
    PreviewBack,
    PreviewForward,
    Zoom(ZoomStep),
    /// Put the picture the preview shows on the clipboard.
    CopyImage,
    /// Open this file with the user's editor or with what the system has for it.
    OpenWith {
        path: String,
    },
    /// Show this file in its folder.
    QuickLook {
        path: String,
    },
    RevealFile {
        path: String,
    },
    /// Copy this file to where the user says.
    SaveCopy {
        path: String,
    },
    /// Show a text in Markdown as it is written, or as it reads.
    ShowSource(bool),
    /// Follow this link of the text in Markdown, as it is written there.
    OpenLink(String),
    /// Keep the numbers of the table or the chart that is shown as a file: its text, and what its button sent.
    SaveTable {
        text: String,
        number: usize,
    },
}

impl FeatureAction {
    /// What of the page it was pressed on it counts for: a page of a folder the window has left asks for nothing in
    /// the one it is in. Its tab is the window's own, and another folder may be chosen from anywhere.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::SelectTab(_) | Self::ChooseDirectory => &[],
            Self::OverwriteFile { .. } => &[DrawnFor::Folder, DrawnFor::Version],
            Self::SwitchDirectory
            | Self::KeepDirectory
            | Self::OpenDirectory { .. }
            | Self::CloseWorkspace
            | Self::ShowReview(_)
            | Self::ShowFiles(_)
            | Self::ReadFolder
            | Self::ReadProduced
            | Self::ShowProduced(_)
            | Self::FetchRun { .. }
            | Self::ShowFolder { .. }
            | Self::LoadMoreFiles { .. }
            | Self::OpenFile { .. }
            | Self::Change { .. }
            | Self::Review(_)
            | Self::EditFile { .. }
            | Self::EditLine { .. }
            | Self::ListLines { .. }
            | Self::InsertLine { .. }
            | Self::RemoveLine { .. }
            | Self::SaveFile { .. }
            | Self::DiscardFile { .. }
            | Self::NewTerminal
            | Self::SelectTerminal { .. }
            | Self::CloseTerminal { .. }
            | Self::ActOnTerminal { .. }
            | Self::ClosePreview
            | Self::KnowViewBlocked
            | Self::PreviewBack
            | Self::PreviewForward
            | Self::Zoom(_)
            | Self::CopyImage
            | Self::OpenWith { .. }
            | Self::QuickLook { .. }
            | Self::RevealFile { .. }
            | Self::SaveCopy { .. }
            | Self::ShowSource(_)
            | Self::OpenLink(_)
            | Self::SaveTable { .. } => &[DrawnFor::Folder],
        }
    }
}

/// The line the user types in.
fn typed_line(props: &ViewProps, label: Message) -> Node {
    Node::TextInput {
        key: FOLDER_INPUT_KEY,
        label_message: label.key(),
        value: props.typed.clone(),
        placeholder_message: label.key(),
        editable: true,
    }
}

/// Points of width under which the tabs give up their icons while a file is open, and under which they stand
/// even closer.
const NARROW: u16 = 520;
const NARROWEST: u16 = 399;

/// The workspace page.
pub fn view(props: &ViewProps) -> Node {
    let rail = props.rail();
    let shown = rail.shown(props.tab);
    let (has_icons, gap) = match props.width {
        _ if !rail.has_preview => (true, 16),
        NARROW.. => (true, 16),
        NARROWEST.. => (false, 8),
        _ => (false, 4),
    };
    let item = |tab: WorkspaceTab| {
        let item = match tab {
            WorkspaceTab::Preview => preview::tab(props),
            _ if has_icons => Item::new(tab.message()).icon(tab.icon()),
            _ => Item::new(tab.message()),
        };
        let item = match tab {
            WorkspaceTab::Review => props.turn.changed_files().into_iter().fold(item, Item::count),
            WorkspaceTab::Terminal => item.running(props.terminals.iter().any(|terminal| terminal.running)),
            WorkspaceTab::Files | WorkspaceTab::Preview => item,
        };
        item.keyed(tab.key())
    };
    let actions = match shown {
        WorkspaceTab::Review => vec![review::menu(props)],
        WorkspaceTab::Preview => preview::actions(props),
        WorkspaceTab::Files | WorkspaceTab::Terminal => Vec::new(),
    };
    let chosen = rail.tabs().position(|tab| tab == shown);
    let tabs = Tabs::new(TABS_KEY, Message::NavWorkspace, rail.tabs().map(item), chosen).gap(gap).actions(actions);
    let page = TabbedPage::new("workspace/root", shown.message(), tabs);
    match shown {
        WorkspaceTab::Review if review::is_empty(props) => page.children(review::view(props)),
        WorkspaceTab::Review => page.scrolls().children(review::view(props)),
        WorkspaceTab::Files if files::is_empty(props) => page.children(vec![files::view(props)]),
        WorkspaceTab::Files => page.scrolls().children(vec![files::view(props)]),
        WorkspaceTab::Terminal => page.children(vec![terminals::view(props)]),
        WorkspaceTab::Preview if props.draws_block() => page.scrolls().subtle().children(preview::view(props)),
        WorkspaceTab::Preview if preview::scrolls(props) => page.scrolls().children(preview::view(props)),
        WorkspaceTab::Preview => page.children(preview::view(props)),
    }
    .into()
}

/// The page action a rendered control of [`view`] asks for, or `None` when the intent is not
/// this page's or does not apply to the state shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let open = props.directory.is_some();
    match intent {
        UiIntent::Command(VIEW_GOT_IT_COMMAND) => {
            props.preview.view.as_ref().filter(|view| view.was_blocked).map(|_| FeatureAction::KnowViewBlocked)
        }
        UiIntent::Command(CLOSE_PREVIEW_COMMAND) => props.rail().has_preview.then_some(FeatureAction::ClosePreview),
        UiIntent::Command(PREVIEW_BACK_COMMAND) => props.preview.can_back.then_some(FeatureAction::PreviewBack),
        UiIntent::Command(PREVIEW_FORWARD_COMMAND) => {
            props.preview.can_forward.then_some(FeatureAction::PreviewForward)
        }
        UiIntent::Command(PREVIEW_RELOAD_COMMAND) => {
            props.preview.to_reload().map(|path| FeatureAction::OpenFile { path: path.clone() })
        }
        UiIntent::Command(command @ (ZOOM_FIT_COMMAND | ZOOM_ACTUAL_COMMAND | ZOOM_OUT_COMMAND | ZOOM_IN_COMMAND)) => {
            props.preview.zoom_step(command).filter(|_| props.draft.is_none()).map(FeatureAction::Zoom)
        }
        UiIntent::Command(READ_FOLDER_COMMAND) => {
            let has_failed = props.lists(FilesShown::All) && props.files == FilesState::Failed;
            has_failed.then_some(FeatureAction::ReadFolder)
        }
        UiIntent::Command(PRODUCED_READ_COMMAND)
        | UiIntent::Choose { listbox: PRODUCED_SCOPE_KEY | PRODUCED_KEY | RUN_FILES_KEY | RUN_FETCH_KEY, .. } => {
            produced::intent_action(props, &intent)
        }
        UiIntent::Command(COPY_IMAGE_COMMAND) => props.preview.has_picture().then_some(FeatureAction::CopyImage),
        UiIntent::Command(NEW_TERMINAL_COMMAND) => open.then_some(FeatureAction::NewTerminal),
        UiIntent::Command(OPEN_FOLDER_COMMAND) => {
            props.typed_folder().map(|path| FeatureAction::OpenDirectory { path: path.to_owned() })
        }
        UiIntent::Command(CLOSE_FOLDER_COMMAND) => open.then_some(FeatureAction::CloseWorkspace),
        UiIntent::Command(SWITCH_FOLDER_COMMAND) => {
            (open && !props.switching).then_some(FeatureAction::SwitchDirectory)
        }
        UiIntent::Command(OPEN_WITH_COMMAND) => {
            props.preview.to_hand_on().map(|path| FeatureAction::OpenWith { path: path.clone() })
        }
        UiIntent::Command(REVEAL_FILE_COMMAND) => {
            props.preview.to_hand_on().map(|path| FeatureAction::RevealFile { path: path.clone() })
        }
        UiIntent::Command(QUICK_LOOK_COMMAND) if props.has_finder => {
            props.preview.to_hand_on().map(|path| FeatureAction::QuickLook { path: path.clone() })
        }
        UiIntent::Command(SAVE_COPY_COMMAND) => {
            props.preview.to_hand_on().map(|path| FeatureAction::SaveCopy { path: path.clone() })
        }
        UiIntent::Command(KEEP_FOLDER_COMMAND) => props.switching.then_some(FeatureAction::KeepDirectory),
        UiIntent::Command(EDIT_FILE_COMMAND) => (props.edit == FileEdit::Yes && !props.types_file())
            .then(|| props.draft.as_ref().map(|draft| &draft.path).or(props.preview.file.as_ref()).cloned())
            .flatten()
            .map(|path| FeatureAction::EditFile { path }),
        // Only the one that is drawn: what it writes over is what the page shows.
        UiIntent::Command(id @ (SAVE_FILE_COMMAND | OVERWRITE_FILE_COMMAND)) => {
            let draft = props.draft.as_ref().filter(|draft| draft.can_save())?;
            draft.save_button().filter(|(_, _, command)| *command == id)?;
            let path = draft.path.clone();
            Some(if id == SAVE_FILE_COMMAND {
                FeatureAction::SaveFile { path }
            } else {
                FeatureAction::OverwriteFile { path }
            })
        }
        UiIntent::Command(DISCARD_FILE_COMMAND) => props
            .draft
            .as_ref()
            .filter(|draft| !draft.saving)
            .map(|draft| FeatureAction::DiscardFile { path: draft.path.clone() }),
        UiIntent::Command(
            TURN_ALL_COMMAND | TURN_READ_COMMAND | TURN_COMMENT_SAVE_COMMAND | TURN_COMMENT_CANCEL_COMMAND,
        )
        | UiIntent::Choose { listbox: TURN_LAYOUT_KEY | TURN_COMMENTS_KEY, .. }
        | UiIntent::Diff { .. }
            if props.reviews(ReviewShown::Turn) =>
        {
            turn::intent_action(&props.turn, props.loose_comment.as_ref(), intent)
        }
        UiIntent::Command(id) => {
            (Command::from_id_str(id) == Some(Command::WorkspaceChoose)).then_some(FeatureAction::ChooseDirectory)
        }
        UiIntent::Choose { listbox: FOLDERS_KEY, index } if props.types_folder() => props
            .folders
            .get(index)
            .map(|folder| FeatureAction::OpenDirectory { path: folder.directory.as_str().to_owned() }),
        UiIntent::Choose { listbox: TABS_KEY, index } => props.rail().tabs().nth(index).map(FeatureAction::SelectTab),
        UiIntent::Choose { listbox: REVIEW_SHOWN_KEY, index } if open => {
            ReviewShown::ALL.get(index).copied().map(FeatureAction::ShowReview)
        }
        UiIntent::Choose { listbox: FILES_SHOWN_KEY, index } if open && props.is_on(WorkspaceTab::Files) => {
            FilesShown::ALL.get(index).copied().map(FeatureAction::ShowFiles)
        }
        UiIntent::Choose { listbox: READ_AS_KEY, index } if props.reads_markdown() => {
            (index < 2).then_some(FeatureAction::ShowSource(index == 1))
        }
        UiIntent::Choose { listbox: MARKDOWN_KEY, index } if props.draws_markdown() => {
            props.link_of_page(index).map(FeatureAction::OpenLink)
        }
        UiIntent::Choose { listbox: TABLES_KEY, index } if props.draws_block() => {
            props.markdown().map(|text| FeatureAction::SaveTable { text: text.to_owned(), number: index })
        }
        UiIntent::Choose { listbox: WAY_KEY, index } if props.lists(FilesShown::All) => {
            let names: Vec<&str> = files::folder_names(&props.folder).collect();
            // The last one is the folder that is listed.
            (index < names.len()).then(|| FeatureAction::ShowFolder { path: names[..index].join("/") })
        }
        UiIntent::Choose { listbox: FILES_KEY, index } if props.lists(FilesShown::All) => {
            let FilesState::Listed(files) = &props.files else { return None };
            files.get(index).and_then(|item| match item.kind {
                FileNodeKind::Folder => Some(FeatureAction::ShowFolder { path: item.path.clone() }),
                FileNodeKind::File => Some(FeatureAction::OpenFile { path: item.path.clone() }),
                // The row's path is its folder's with nothing after the separator.
                FileNodeKind::Omitted { more } => more.then(|| FeatureAction::LoadMoreFiles {
                    folder: item.path.strip_suffix('/').unwrap_or(&item.path).to_owned(),
                }),
            })
        }
        UiIntent::Choose { listbox: CHANGES_KEY, index } if props.reviews(ReviewShown::All) => {
            review::change_at(props, index)
        }
        UiIntent::Choose { listbox: DRAFT_KEY, index } => {
            let draft = props.draft.as_ref()?;
            let path = draft.path.clone();
            draft.rows().get(index).map(|row| match *row {
                DraftRow::List { from, .. } => FeatureAction::ListLines { path, from },
                DraftRow::Line(index) => FeatureAction::EditLine { path, index },
                DraftRow::Insert => FeatureAction::InsertLine { path },
                DraftRow::Remove => FeatureAction::RemoveLine { path },
            })
        }
        UiIntent::Choose { listbox: TERMINALS_KEY, index } if open => {
            props.terminals.get(index).map(|terminal| FeatureAction::SelectTerminal { lease: terminal.lease.lease_id })
        }
        UiIntent::Choose { listbox: CLOSE_TERMINALS_KEY, index } if open => {
            props.terminals.get(index).map(|terminal| FeatureAction::CloseTerminal { lease: terminal.lease.clone() })
        }
        UiIntent::Terminal { terminal: TERMINAL_SCREEN_KEY, act } if open => props
            .selected_terminal()
            .map(|terminal| FeatureAction::ActOnTerminal { lease: terminal.lease.clone(), act }),
        UiIntent::Choose { .. } | UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
mod tests;
