//! Workspace page: the open project directory, its file tree, the changed files with their unified
//! diff, what the last turn of the chat changed, the terminal strip and the integrated preview pane.
//!
//! The page is pure. It never sees file bytes it has not been handed: the preview domain decides
//! what may be shown, and this page only draws the state it reports. A preview that is refused or
//! whose bytes do not match their record has no body to draw, so nothing of it can linger.
//! Terminals are leases owned by the workspace; switching tabs or pages never asks to close one.
//!
//! [`view`] draws the page from [`ViewProps`]; every string it shows is a typed catalog
//! [`Message`].
#![forbid(unsafe_code)]

mod turn;

use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{LeaseId, ResourceLease};
use codepuppy_contracts::terminal::TerminalView;
pub use turn::{
    TURN_ALL_COMMAND, TURN_KEY, TURN_LAYOUT_KEY, TURN_READ_COMMAND, TurnAction, TurnChangesView, TurnPlace, TurnState,
};

use codepuppy_ui::{
    ActionListButton, Choice, ChoiceLabel, CodeFace, Command, Message, Node, TerminalAct, Tone, UiIntent,
};

/// Key of the tab list choosing the main pane.
pub const TABS_KEY: &str = "workspace/tabs";
/// Accessibility key of the page's one typed line; the shell routes typed text to it while focused. It
/// is the folder path while no folder is open or another one is chosen, and the selected line of a file
/// that is edited.
pub const FOLDER_INPUT_KEY: &str = "workspace/folder-input";
/// Key of the list of folders the user goes on in.
pub const FOLDERS_KEY: &str = "workspace/folders";
/// Shared key of the rows of [`FOLDERS_KEY`].
pub const FOLDER_OPTION_KEY: &str = "workspace/folder-option";
/// Key of the file tree listbox.
pub const FILES_KEY: &str = "workspace/files";
/// Shared key of the file tree rows (each gets `#<row>` appended when there are several).
pub const FILE_OPTION_KEY: &str = "workspace/file";
/// Key of the changed files list.
pub const CHANGES_KEY: &str = "workspace/changes";
/// Key of the unified diff lines of the selected change.
pub const HUNKS_KEY: &str = "workspace/hunks";
/// Key of the terminal tab list.
pub const TERMINALS_KEY: &str = "workspace/terminals";
/// Shared key of the terminal tabs.
pub const TERMINAL_OPTION_KEY: &str = "workspace/terminal";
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
pub const CLOSE_TERMINAL_COMMAND: &str = "workspace.terminal.close";

/// The buttons every changed file carries, in [`ChangeAction`] order.
const CHANGE_BUTTONS: [ActionListButton; 3] = [
    ActionListButton { part: "open", message: Message::WorkspaceDiffOpen.key() },
    ActionListButton { part: "stage", message: Message::WorkspaceDiffStage.key() },
    ActionListButton { part: "revert", message: Message::WorkspaceDiffRevert.key() },
];

/// A folder the user can go on in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChoiceView {
    pub directory: CanonicalDirectory,
    pub label: String,
}

/// The pane beside the preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkspaceTab {
    #[default]
    Files,
    /// What git says of the folder.
    Changes,
    /// What the last turn of the chat changed.
    Turn,
}

impl WorkspaceTab {
    pub const ALL: [WorkspaceTab; 3] = [WorkspaceTab::Files, WorkspaceTab::Changes, WorkspaceTab::Turn];

    pub const fn message(self) -> Message {
        match self {
            Self::Files => Message::WorkspaceFileTreeLabel,
            Self::Changes => Message::WorkspaceDiffLabel,
            Self::Turn => Message::WorkspaceTurnLabel,
        }
    }

    const fn option_key(self) -> &'static str {
        match self {
            Self::Files => "workspace/tab-files",
            Self::Changes => "workspace/tab-changes",
            Self::Turn => "workspace/tab-turn",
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

    const fn option_key(self) -> &'static str {
        match self {
            Self::All => "workspace/files-all",
            Self::Produced => "workspace/files-produced",
        }
    }
}

/// A document the chat wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducedFileView {
    /// Workspace-relative path.
    pub path: String,
    /// Its name, where it lies and what is known of its check, in the language of the window.
    pub label: String,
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
    Folder {
        expanded: bool,
    },
    File,
    /// Says how many entries of a long folder are not listed. Pressing it lists the next batch, as
    /// long as there are `more` that can be listed.
    Omitted {
        more: bool,
    },
}

/// One visible row of the file tree, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTreeItemView {
    /// Workspace-relative path.
    pub path: String,
    pub name: String,
    /// Nesting depth from the workspace root.
    pub depth: u16,
    pub kind: FileNodeKind,
    /// Edited and not yet saved.
    pub dirty: bool,
    /// Protected from edits by the workspace policy.
    pub protected: bool,
    /// What the last turn of the chat did to it, in words.
    pub change: Option<String>,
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
    pub additions: u32,
    pub deletions: u32,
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

/// One terminal of the strip, bound to the lease that keeps its process alive.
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
    const fn message(self) -> &'static str {
        match self {
            Self::Off => Message::WorkspaceAutoSaveOff.key(),
            Self::Saving => Message::WorkspaceAutoSaveSaving.key(),
            Self::Saved => Message::WorkspaceAutoSaveSaved.key(),
            Self::Failed => Message::WorkspaceAutoSaveFailed.key(),
            Self::Unconfirmed => Message::WorkspaceAutoSaveUnconfirmed.key(),
        }
    }

    const fn tone(self) -> Tone {
        match self {
            Self::Off => Tone::Neutral,
            Self::Saving => Tone::Info,
            Self::Saved => Tone::Success,
            Self::Failed => Tone::Danger,
            Self::Unconfirmed => Tone::Warning,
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
        text: String,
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
        percent: Option<u8>,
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
    Failed,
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
    /// What a native view shows can be made larger and smaller.
    pub zoom: Option<ZoomView>,
    /// The native view still lays the document out and shows nothing of it.
    pub laying_out: bool,
    pub state: PreviewPaneState,
}

impl PreviewPaneView {
    /// The file to load again after its last load failed.
    fn to_reload(&self) -> Option<&String> {
        use PreviewPaneState::{Failed, Gone, NoPermission, NotConverted};
        self.file.as_ref().filter(|_| matches!(self.state, Gone | NoPermission | NotConverted | Failed))
    }

    /// Whether it shows a picture that can be copied.
    const fn has_picture(&self) -> bool {
        matches!(
            &self.state,
            PreviewPaneState::Ready {
                body: PreviewBodyView::Image(ImageView { picture: PictureView::Drawn { .. }, .. }),
                ..
            }
        )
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
    /// What a save changes in the file as it is known now: the lines that go, then those that come instead.
    pub diff: Vec<DiffLineView>,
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

/// Everything the page draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub directory: Option<CanonicalDirectory>,
    pub tab: WorkspaceTab,
    pub files_shown: FilesShown,
    pub files: Vec<FileTreeItemView>,
    pub produced: ProducedState,
    pub selected_file: Option<String>,
    pub changes: Vec<ChangedFileView>,
    pub selected_change: Option<String>,
    /// Hunks of `selected_change`.
    pub hunks: Vec<UnifiedDiffHunkView>,
    pub turn: TurnState,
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
    /// The file the preview shows can be edited.
    pub editable: bool,
    /// The edit of the file the preview shows.
    pub draft: Option<DraftView>,
}

impl ViewProps {
    /// A page for `directory` with nothing listed yet.
    pub fn for_directory(directory: Option<CanonicalDirectory>) -> Self {
        Self {
            directory,
            tab: WorkspaceTab::default(),
            files_shown: FilesShown::default(),
            files: Vec::new(),
            produced: ProducedState::default(),
            selected_file: None,
            changes: Vec::new(),
            selected_change: None,
            hunks: Vec::new(),
            turn: TurnState::default(),
            auto_save: AutoSaveStatus::default(),
            terminals: Vec::new(),
            selected_terminal: None,
            terminal: None,
            typed: String::new(),
            switching: false,
            folders: Vec::new(),
            has_finder: false,
            preview: PreviewPaneView::default(),
            editable: false,
            draft: None,
        }
    }

    fn selected_terminal(&self) -> Option<&TerminalTabView> {
        let selected = self.selected_terminal?;
        self.terminals.iter().find(|terminal| terminal.lease.lease_id == selected)
    }

    /// Whether the page lists `files` now.
    fn lists(&self, files: FilesShown) -> bool {
        self.directory.is_some() && self.tab == WorkspaceTab::Files && self.files_shown == files
    }

    /// Whether the typed line names a folder: there is none yet, or another one is chosen.
    const fn types_folder(&self) -> bool {
        self.directory.is_none() || self.switching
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
    ShowFiles(FilesShown),
    /// Read the documents of the chat again, which could not be read.
    ReadProduced,
    ToggleFolder {
        path: String,
        expand: bool,
    },
    /// List the next batch of a long folder; an empty path names the workspace's own.
    LoadMoreFiles {
        folder: String,
    },
    /// Open the file in the preview pane.
    OpenFile {
        path: String,
    },
    Change {
        path: String,
        action: ChangeAction,
    },
    /// Read what the last turn changed.
    Review(TurnAction),
    /// Edit the file the preview shows, or go on with it.
    EditFile,
    /// Type in this line of the edited file from now on.
    EditLine {
        index: usize,
    },
    /// List the lines of the edited file from this one on.
    ListLines {
        from: usize,
    },
    /// Add a line below the one that is typed in.
    InsertLine,
    /// Take the line that is typed in away.
    RemoveLine,
    /// Write the edited file, or look what became of a save whose outcome is not known.
    SaveFile,
    /// Write the edited file over the version the page shows, or anew when it is gone.
    OverwriteFile,
    /// Give the edit up; the file stays as it is.
    DiscardFile,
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
}

fn header(props: &ViewProps) -> Vec<Node> {
    match &props.directory {
        Some(directory) => vec![
            Node::Text { key: "workspace/directory", text: directory.as_str().to_owned() },
            Node::Badge {
                key: "workspace/auto-save",
                tone: props.auto_save.tone(),
                label: ChoiceLabel::Message(props.auto_save.message()),
            },
            Node::Button {
                key: "workspace/switch",
                message: Message::WorkspaceSwitchFolder.key(),
                command: SWITCH_FOLDER_COMMAND,
                enabled: !props.switching,
            },
            Node::Button {
                key: "workspace/close",
                message: Message::WorkspaceClose.key(),
                command: CLOSE_FOLDER_COMMAND,
                enabled: true,
            },
        ],
        None => vec![Node::Button {
            key: "workspace/choose",
            message: Message::WorkspaceOpenProject.key(),
            command: Command::WorkspaceChoose.id_str(),
            enabled: true,
        }],
    }
}

/// The folders the user goes on in, the dialog for any other, the path field and the button that opens the
/// folder it names. A window that has a folder can also stay in it.
fn folder_field(props: &ViewProps) -> Node {
    let mut children = Vec::new();
    if !props.folders.is_empty() {
        let is_open = |folder: &FolderChoiceView| props.directory.as_ref() == Some(&folder.directory);
        let choice =
            |folder: &FolderChoiceView| Choice::text(FOLDER_OPTION_KEY, folder.label.clone(), is_open(folder), true);
        children.push(Node::Listbox {
            key: FOLDERS_KEY,
            message: Message::WorkspaceFolders.key(),
            choices: props.folders.iter().map(choice).collect(),
        });
    }
    children.extend([
        typed_line(props, Message::WorkspacePathLabel),
        Node::Button {
            key: "workspace/open-folder",
            message: Message::WorkspaceOpenPath.key(),
            command: OPEN_FOLDER_COMMAND,
            enabled: props.typed_folder().is_some(),
        },
    ]);
    if props.switching {
        children.push(Node::Button {
            key: "workspace/open-project",
            message: Message::WorkspaceOpenProject.key(),
            command: Command::WorkspaceChoose.id_str(),
            enabled: true,
        });
        children.push(Node::Button {
            key: "workspace/keep-folder",
            message: Message::ModelsCustomCancel.key(),
            command: KEEP_FOLDER_COMMAND,
            enabled: true,
        });
    }
    Node::Column { key: "workspace/folder", children }
}

fn typed_line(props: &ViewProps, label: Message) -> Node {
    Node::TextInput {
        key: FOLDER_INPUT_KEY,
        label_message: label.key(),
        value: props.typed.clone(),
        placeholder_message: label.key(),
        editable: true,
    }
}

/// The workspace page.
pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Row { key: "workspace/header", children: header(props) }];
    if props.types_folder() {
        children.push(folder_field(props));
    }
    match &props.directory {
        Some(_) => {
            // Stacked: the design system has no width-sharing split yet, and a row gives every
            // full-width pane the whole width, which would push the preview off-screen.
            children
                .push(Node::Column { key: "workspace/split", children: vec![main_pane(props), preview_pane(props)] });
            children.push(terminal_strip(props));
        }
        None => children.push(preview_pane(props)),
    }
    Node::Column { key: "workspace/root", children }
}

fn main_pane(props: &ViewProps) -> Node {
    let mut children = vec![Node::Tabs {
        key: TABS_KEY,
        label_message: Message::NavWorkspace.key(),
        tabs: WorkspaceTab::ALL
            .into_iter()
            .map(|tab| Choice::message(tab.option_key(), tab.message().key(), tab == props.tab, true))
            .collect(),
    }];
    match props.tab {
        WorkspaceTab::Files => {
            children.push(files_shown(props.files_shown));
            children.extend(match props.files_shown {
                FilesShown::All => file_tree(props),
                FilesShown::Produced => produced(props),
            });
        }
        WorkspaceTab::Changes => children.extend(changes(props)),
        WorkspaceTab::Turn => children.extend(turn::view(&props.turn)),
    }
    Node::Column { key: "workspace/main", children }
}

fn file_label(item: &FileTreeItemView) -> String {
    let indent = "  ".repeat(usize::from(item.depth));
    let marker = match item.kind {
        FileNodeKind::Folder { expanded: true } => "▾ ",
        FileNodeKind::Folder { expanded: false } => "▸ ",
        FileNodeKind::File | FileNodeKind::Omitted { .. } => "",
    };
    let dirty = if item.dirty { " ●" } else { "" };
    let change = item.change.as_ref().map(|change| format!(" · {change}")).unwrap_or_default();
    format!("{indent}{marker}{}{dirty}{change}", item.name)
}

fn file_tree(props: &ViewProps) -> Vec<Node> {
    if props.files.is_empty() {
        return Vec::new();
    }
    let choices = props
        .files
        .iter()
        .map(|item| {
            let selected = props.selected_file.as_deref() == Some(item.path.as_str());
            let enabled = item.kind != FileNodeKind::Omitted { more: false };
            Choice::text(FILE_OPTION_KEY, file_label(item), selected, enabled)
        })
        .collect();
    let mut nodes = vec![Node::Listbox { key: FILES_KEY, message: Message::WorkspaceFileTreeLabel.key(), choices }];
    let selected = props.selected_file.as_deref().and_then(|path| props.files.iter().find(|item| item.path == path));
    if let Some(item) = selected.filter(|item| item.dirty || item.protected) {
        let mut badges = Vec::new();
        if item.dirty {
            badges.push(Node::Badge {
                key: "workspace/file-dirty",
                tone: Tone::Warning,
                label: ChoiceLabel::Message(Message::WorkspaceFileDirty.key()),
            });
        }
        if item.protected {
            badges.push(Node::Badge {
                key: "workspace/file-protected",
                tone: Tone::Neutral,
                label: ChoiceLabel::Message(Message::WorkspaceFileProtected.key()),
            });
        }
        nodes.push(Node::Row { key: "workspace/file-detail", children: badges });
    }
    nodes
}

fn files_shown(shown: FilesShown) -> Node {
    let choice = |one: FilesShown| Choice::message(one.option_key(), one.message().key(), one == shown, true);
    Node::Tabs {
        key: FILES_SHOWN_KEY,
        label_message: Message::WorkspaceFilesShown.key(),
        tabs: FilesShown::ALL.into_iter().map(choice).collect(),
    }
}

/// The documents the chat wrote. Each opens in the preview.
fn produced(props: &ViewProps) -> Vec<Node> {
    let says = |message: Message| Node::Notice { key: "workspace/produced-state", message: message.key() };
    match &props.produced {
        ProducedState::Reading => vec![says(Message::CommonLoading)],
        ProducedState::Failed => vec![
            Node::Alert { key: "workspace/produced-state", message: Message::WorkspaceProducedFailed.key() },
            Node::Button {
                key: "workspace/produced-read",
                message: Message::WorkspacePreviewReload.key(),
                command: PRODUCED_READ_COMMAND,
                enabled: true,
            },
        ],
        ProducedState::Files(files) if files.is_empty() => vec![says(Message::WorkspaceProducedEmpty)],
        ProducedState::Files(files) => {
            let choice = |file: &ProducedFileView| {
                let selected = props.selected_file.as_ref() == Some(&file.path);
                Choice::text("workspace/produced-file", file.label.clone(), selected, true)
            };
            let choices = files.iter().map(choice).collect();
            vec![Node::Listbox { key: PRODUCED_KEY, message: Message::WorkspaceProducedLabel.key(), choices }]
        }
    }
}

fn change_entry(change: &ChangedFileView) -> String {
    format!("{} {}  +{} −{}", change.kind.letter(), change.path, change.additions, change.deletions)
}

fn diff_line(line: &DiffLineView) -> String {
    let prefix = match line.kind {
        DiffLineKind::Context => ' ',
        DiffLineKind::Added => '+',
        DiffLineKind::Removed => '-',
    };
    format!("{prefix}{}", line.text)
}

fn changes(props: &ViewProps) -> Vec<Node> {
    let mut nodes = Vec::new();
    if !props.changes.is_empty() {
        nodes.push(Node::ActionList {
            key: CHANGES_KEY,
            label_message: Message::WorkspaceDiffLabel.key(),
            buttons: CHANGE_BUTTONS.to_vec(),
            entries: props.changes.iter().map(change_entry).collect(),
            enabled: true,
        });
    }
    let shows_selected =
        props.selected_change.as_ref().is_some_and(|path| props.changes.iter().any(|change| &change.path == path));
    if shows_selected && !props.hunks.is_empty() {
        let entries = props
            .hunks
            .iter()
            .flat_map(|hunk| std::iter::once(hunk.header.clone()).chain(hunk.lines.iter().map(diff_line)))
            .collect();
        nodes.push(Node::ActionList {
            key: HUNKS_KEY,
            label_message: Message::WorkspaceDiffLabel.key(),
            buttons: Vec::new(),
            entries,
            enabled: false,
        });
    }
    nodes
}

fn terminal_strip(props: &ViewProps) -> Node {
    let mut children = Vec::new();
    let new = |key| Node::Button {
        key,
        message: Message::WorkspaceTerminalNew.key(),
        command: NEW_TERMINAL_COMMAND,
        enabled: true,
    };
    if props.terminals.is_empty() {
        children.push(Node::Notice { key: "workspace/terminal-none", message: Message::WorkspaceTerminalNone.key() });
        children.push(Node::Row { key: "workspace/terminal-actions", children: vec![new("workspace/terminal-new")] });
    } else {
        children.push(Node::Tabs {
            key: TERMINALS_KEY,
            label_message: Message::WorkspaceTerminalTab.key(),
            tabs: props
                .terminals
                .iter()
                .map(|terminal| {
                    let selected = props.selected_terminal == Some(terminal.lease.lease_id);
                    // `○` is a terminal without a program: it has not started, or it has ended.
                    let title =
                        if terminal.running { terminal.title.clone() } else { format!("{} ○", terminal.title) };
                    Choice::text(TERMINAL_OPTION_KEY, title, selected, true)
                })
                .collect(),
        });
        children.push(Node::Row {
            key: "workspace/terminal-actions",
            children: vec![
                new("workspace/terminal-new"),
                Node::Button {
                    key: "workspace/terminal-close",
                    message: Message::WorkspaceTerminalClose.key(),
                    command: CLOSE_TERMINAL_COMMAND,
                    enabled: props.selected_terminal().is_some(),
                },
            ],
        });
    }
    if let (Some(terminal), Some(shown)) = (props.selected_terminal(), &props.terminal) {
        if terminal.ended {
            children
                .push(Node::Notice { key: "workspace/terminal-ended", message: Message::WorkspaceTerminalEnded.key() });
        }
        children.push(Node::Terminal {
            key: TERMINAL_SCREEN_KEY,
            label: terminal.title.clone(),
            view: Arc::clone(&shown.view),
            preedit: None,
            has_focus: shown.has_focus,
            foot: terminal_foot(terminal, shown),
        });
    }
    Node::Section { key: "workspace/terminal-strip", title_message: Message::WorkspaceTerminalTab.key(), children }
}

/// What the line under a terminal says: whether it runs, what, under which terms and how large it is.
fn terminal_foot(terminal: &TerminalTabView, shown: &TerminalPane) -> Vec<ChoiceLabel> {
    let state = if terminal.running { Message::WorkspaceTerminalRunning } else { Message::WorkspaceTerminalIdle };
    let mut foot = vec![ChoiceLabel::Message(state.key())];
    foot.extend(shown.shell.clone().map(ChoiceLabel::Text));
    if shown.fenced {
        foot.push(ChoiceLabel::Message(Message::WorkspaceTerminalFenced.key()));
    }
    foot.push(ChoiceLabel::Text(format!("{}×{}", shown.view.columns, shown.view.rows)));
    foot
}

fn preview_bar(props: &ViewProps) -> Node {
    let preview = &props.preview;
    let mut children = vec![
        Node::Button {
            key: "workspace/preview-back",
            message: Message::WorkspacePreviewBack.key(),
            command: PREVIEW_BACK_COMMAND,
            enabled: preview.can_back,
        },
        Node::Button {
            key: "workspace/preview-forward",
            message: Message::WorkspacePreviewForward.key(),
            command: PREVIEW_FORWARD_COMMAND,
            enabled: preview.can_forward,
        },
    ];
    let format = match &preview.state {
        PreviewPaneState::Loading { format, .. } => *format,
        PreviewPaneState::Ready { format, .. } => Some(*format),
        _ => None,
    };
    if let Some(format) = format {
        children.push(Node::Badge {
            key: "workspace/preview-format",
            tone: Tone::Info,
            label: ChoiceLabel::Text(format.badge().to_owned()),
        });
    }
    match &preview.state {
        PreviewPaneState::Ready { integrity: Some(integrity), .. } => {
            let (tone, message) = match integrity {
                IntegrityBadge::Verified => (Tone::Success, Message::WorkspacePreviewVerified.key()),
                IntegrityBadge::Unverified => (Tone::Neutral, Message::WorkspacePreviewUnverified.key()),
            };
            children.push(Node::Badge {
                key: "workspace/preview-integrity",
                tone,
                label: ChoiceLabel::Message(message),
            });
        }
        PreviewPaneState::Loading { percent: Some(percent), .. } => children.push(Node::Badge {
            key: "workspace/preview-progress",
            tone: Tone::Info,
            label: ChoiceLabel::Text(format!("{}%", (*percent).min(100))),
        }),
        _ => {}
    }
    if preview.laying_out {
        children.push(Node::Badge {
            key: "workspace/preview-laying-out",
            tone: Tone::Info,
            label: ChoiceLabel::Message(Message::CommonLoading.key()),
        });
    }
    // Shown again while the line that is typed goes elsewhere: it brings it back to the file.
    if props.editable && !props.types_file() {
        children.push(Node::Button {
            key: "workspace/file-edit",
            message: Message::WorkspaceFileEdit.key(),
            command: EDIT_FILE_COMMAND,
            enabled: true,
        });
    }
    Node::Row { key: "workspace/preview-bar", children }
}

/// How large the document in the view stands, with the ways to change that.
fn zoom_bar(preview: &PreviewPaneView) -> Option<Node> {
    let zoom = preview.zoom?;
    let button = |key, message: Message, command| Node::Button {
        key,
        message: message.key(),
        command,
        enabled: preview.zoom_step(command).is_some(),
    };
    let size = zoom.percent.map_or_else(
        || ChoiceLabel::Message(Message::WorkspacePreviewZoomFit.key()),
        |percent| ChoiceLabel::Text(format!("{percent}%")),
    );
    let children = vec![
        Node::Badge { key: "workspace/preview-size", tone: Tone::Neutral, label: size },
        button("workspace/preview-zoom-out", Message::WorkspacePreviewZoomOut, ZOOM_OUT_COMMAND),
        button("workspace/preview-zoom-in", Message::WorkspacePreviewZoomIn, ZOOM_IN_COMMAND),
        button("workspace/preview-zoom-fit", Message::WorkspacePreviewZoomFit, ZOOM_FIT_COMMAND),
        button("workspace/preview-zoom-actual", Message::WorkspacePreviewZoomActual, ZOOM_ACTUAL_COMMAND),
    ];
    Some(Node::Row { key: "workspace/preview-zoom", children })
}

/// What the system does with the file of the preview.
fn file_actions(props: &ViewProps) -> Option<Node> {
    let button = |key, message: Message, command| Node::Button { key, message: message.key(), command, enabled: true };
    let copy = props.preview.has_picture();
    let copy = copy.then(|| button("workspace/image-copy", Message::WorkspaceImageCopy, COPY_IMAGE_COMMAND));
    if props.preview.to_hand_on().is_none() {
        return copy.map(|copy| Node::Row { key: "workspace/file-actions", children: vec![copy] });
    }
    let reveal = if props.has_finder { Message::WorkspaceFileRevealInFinder } else { Message::WorkspaceFileReveal };
    let look = button("workspace/file-quick-look", Message::WorkspaceFileQuickLook, QUICK_LOOK_COMMAND);
    let of_file = [
        button("workspace/file-save-copy", Message::WorkspaceFileSaveCopy, SAVE_COPY_COMMAND),
        button("workspace/file-reveal", reveal, REVEAL_FILE_COMMAND),
        button("workspace/file-open-with", Message::WorkspaceFileOpenWith, OPEN_WITH_COMMAND),
    ];
    Some(Node::Row {
        key: "workspace/file-actions",
        children: copy.into_iter().chain(props.has_finder.then_some(look)).chain(of_file).collect(),
    })
}

fn draft_label(row: DraftRow, draft: &DraftView) -> String {
    match row {
        DraftRow::List { from: 0, count } => format!("… −{count}"),
        DraftRow::List { from, count } if draft.lines.first().is_some_and(|(first, _)| from < *first) => {
            format!("… −{count}")
        }
        DraftRow::List { count, .. } => format!("… +{count}"),
        DraftRow::Line(index) => {
            // The listed lines follow each other without a gap.
            let first = draft.lines.first().map_or(0, |(first, _)| *first);
            let text = draft.lines.get(index - first).map_or("", |(_, text)| text);
            format!("{}  {text}", index + 1)
        }
        // The catalogue has no words for these two; they say what the row does to the line above.
        DraftRow::Insert => String::from("    ＋ ↵"),
        DraftRow::Remove => String::from("    － ↵"),
    }
}

/// The edited file: the line that is typed, the lines around it, what a save changes, and the two ways
/// to end.
fn editor(props: &ViewProps, draft: &DraftView) -> Node {
    let mut children = Vec::new();
    if draft.changed {
        children.push(Node::Badge {
            key: "workspace/draft-dirty",
            tone: Tone::Warning,
            label: ChoiceLabel::Message(Message::WorkspaceFileDirty.key()),
        });
    }
    if props.types_file() {
        children.push(typed_line(props, Message::WorkspaceFileEdit));
    }
    let choice = |row: &DraftRow| {
        let selected = matches!(row, DraftRow::Line(index) if draft.selected == Some(*index));
        Choice::text(DRAFT_OPTION_KEY, draft_label(*row, draft), selected, true)
    };
    children.push(Node::Listbox {
        key: DRAFT_KEY,
        message: Message::WorkspaceFileEdit.key(),
        choices: draft.rows().iter().map(choice).collect(),
    });
    if let Some(problem) = &draft.problem {
        children.push(Node::Alert { key: "workspace/draft-problem", message: problem.message.key() });
    }
    if !draft.diff.is_empty() {
        let diff: Vec<String> = draft.diff.iter().map(diff_line).collect();
        children.push(Node::Code { key: "workspace/draft-diff", face: CodeFace::Code, text: diff.join("\n") });
    }
    let discard = match draft.step() {
        DraftStep::Overwrite => Message::WorkspaceFileTakeDisk,
        DraftStep::Save | DraftStep::Recreate | DraftStep::LookUp | DraftStep::Elsewhere => {
            Message::WorkspaceFileDiscard
        }
    };
    let save = draft.save_button();
    if save.is_none() {
        let message = Message::WorkspaceFileElsewhere.key();
        children.push(Node::Notice { key: "workspace/draft-elsewhere", message });
    }
    let save = save.map(|(key, message, command)| Node::Button {
        key,
        message: message.key(),
        command,
        enabled: draft.can_save(),
    });
    let discard = Node::Button {
        key: "workspace/file-discard",
        message: discard.key(),
        command: DISCARD_FILE_COMMAND,
        enabled: !draft.saving,
    };
    children.push(Node::Row { key: "workspace/draft-actions", children: save.into_iter().chain([discard]).collect() });
    Node::Column { key: "workspace/editor", children }
}

/// Text the preview shows and nobody edits here.
const fn read_only(key: &'static str, value: String) -> Node {
    Node::TextInput {
        key,
        label_message: Message::WorkspacePreviewLabel.key(),
        value,
        placeholder_message: Message::WorkspacePreviewEmpty.key(),
        editable: false,
    }
}

/// The pages one after another, each under a line with its number and title. The badge says that this is
/// their text, not how they look.
fn document(pages: &[DocumentPageView], more: bool, instead: bool) -> Vec<Node> {
    let mut shown: Vec<String> = pages
        .iter()
        .zip(1..)
        .map(|(page, number): (_, u32)| {
            let title = page.title.as_ref().map(|title| format!(" · {title}")).unwrap_or_default();
            let text = if page.text.is_empty() { "—" } else { &page.text };
            format!("━━ {number}{title} ━━\n\n{text}")
        })
        .collect();
    if more {
        shown.push(String::from("…"));
    }
    let text_only = Node::Badge {
        key: "workspace/preview-text-only",
        tone: Tone::Neutral,
        label: ChoiceLabel::Text(String::from("TXT")),
    };
    // The cells of a table stand under each other only in a font of fixed width.
    let pages = Node::Code { key: "workspace/preview-pages", face: CodeFace::Code, text: shown.join("\n\n") };
    let message = Message::WorkspacePreviewNotLaidOut.key();
    let instead = instead.then_some(Node::Notice { key: "workspace/preview-not-laid-out", message });
    instead.into_iter().chain([text_only, pages]).collect()
}

fn byte_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * KB;
    // One decimal, rounded down.
    let shown = |unit: u64, name| format!("{}.{} {name}", bytes / unit, bytes % unit * 10 / unit);
    match bytes {
        0..KB => format!("{bytes} B"),
        KB..MB => shown(KB, "KB"),
        _ => shown(MB, "MB"),
    }
}

fn image(image: &ImageView, is_file: bool) -> Vec<Node> {
    let size = image.size.map(|(width, height)| format!("{width} × {height}"));
    let facts = [image.media_type.map(str::to_owned), size, Some(byte_size(image.bytes))];
    let facts = facts.into_iter().flatten().collect::<Vec<String>>().join(" · ");
    let mut children = vec![Node::Text { key: "workspace/preview-image", text: facts.clone() }];
    match &image.picture {
        PictureView::None => {}
        PictureView::Decoding => {
            children
                .push(Node::Notice { key: "workspace/preview-picture-loading", message: Message::CommonLoading.key() });
        }
        PictureView::Drawn { width, height, rgba } => children.push(Node::RasterImage {
            key: PICTURE_KEY,
            alt: facts,
            width: *width,
            height: *height,
            rgba: Arc::clone(rgba),
            open: is_file.then_some(OPEN_WITH_COMMAND),
        }),
        PictureView::Unreadable => {
            let message = Message::WorkspacePreviewFailed.key();
            children.push(Node::Alert { key: "workspace/preview-picture-failed", message });
        }
    }
    if !image.words.is_empty() || image.more {
        let words = [image.words.as_str(), if image.more { "…" } else { "" }];
        let words: Vec<&str> = words.into_iter().filter(|part| !part.is_empty()).collect();
        children.push(read_only("workspace/preview-image-words", words.join("\n")));
    }
    children
}

/// Why nothing is shown, with the button that loads the file again.
fn preview_problem(preview: &PreviewPaneView, message: Message) -> Node {
    let mut children = vec![Node::Alert { key: "workspace/preview-failed", message: message.key() }];
    children.extend(preview.to_reload().map(|_| Node::Button {
        key: "workspace/preview-reload",
        message: Message::WorkspacePreviewReload.key(),
        command: PREVIEW_RELOAD_COMMAND,
        enabled: true,
    }));
    Node::Column { key: "workspace/preview-problem", children }
}

fn preview_body(preview: &PreviewPaneView) -> Node {
    let surface = |children| Node::Column { key: PREVIEW_SURFACE_KEY, children };
    match &preview.state {
        PreviewPaneState::Empty => {
            Node::Notice { key: "workspace/preview-empty", message: Message::WorkspacePreviewEmpty.key() }
        }
        PreviewPaneState::Loading { .. } => {
            Node::Notice { key: "workspace/preview-loading", message: Message::CommonLoading.key() }
        }
        PreviewPaneState::Ready { body, .. } => match body {
            PreviewBodyView::Text { text } => read_only("workspace/preview-text", text.clone()),
            PreviewBodyView::Document { pages, more, instead } => surface(document(pages, *more, *instead)),
            PreviewBodyView::Image(shown) => surface(image(shown, preview.to_hand_on().is_some())),
            PreviewBodyView::NativeSurface => Node::NativeRegion { key: PREVIEW_SURFACE_KEY },
        },
        PreviewPaneState::NotAuthorised => {
            Node::Alert { key: "workspace/preview-blocked", message: Message::WorkspacePreviewNotAuthorised.key() }
        }
        PreviewPaneState::IntegrityMismatch => {
            Node::Alert { key: "workspace/preview-blocked", message: Message::WorkspaceIntegrityMismatch.key() }
        }
        PreviewPaneState::Unsupported => {
            Node::Notice { key: "workspace/preview-unsupported", message: Message::WorkspacePreviewUnsupported.key() }
        }
        PreviewPaneState::TooLarge => {
            Node::Notice { key: "workspace/preview-too-large", message: Message::WorkspacePreviewTooLarge.key() }
        }
        PreviewPaneState::Gone => preview_problem(preview, Message::WorkspaceFileGone),
        PreviewPaneState::NoPermission => preview_problem(preview, Message::WorkspaceFileNoPermission),
        PreviewPaneState::NotConverted => preview_problem(preview, Message::WorkspacePreviewNotConverted),
        PreviewPaneState::Failed => preview_problem(preview, Message::WorkspacePreviewFailed),
    }
}

fn preview_pane(props: &ViewProps) -> Node {
    let body = props.draft.as_ref().map_or_else(|| preview_body(&props.preview), |draft| editor(props, draft));
    let zoom = props.draft.is_none().then(|| zoom_bar(&props.preview)).flatten();
    Node::Section {
        key: "workspace/preview",
        title_message: Message::WorkspacePreviewLabel.key(),
        children: [Some(preview_bar(props)), zoom, file_actions(props), Some(body)].into_iter().flatten().collect(),
    }
}

/// The page action a rendered control of [`view`] asks for, or `None` when the intent is not
/// this page's or does not apply to the state shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let open = props.directory.is_some();
    match intent {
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
        UiIntent::Command(PRODUCED_READ_COMMAND) => {
            let has_failed = props.lists(FilesShown::Produced) && props.produced == ProducedState::Failed;
            has_failed.then_some(FeatureAction::ReadProduced)
        }
        UiIntent::Command(COPY_IMAGE_COMMAND) => props.preview.has_picture().then_some(FeatureAction::CopyImage),
        UiIntent::Command(NEW_TERMINAL_COMMAND) => open.then_some(FeatureAction::NewTerminal),
        UiIntent::Command(CLOSE_TERMINAL_COMMAND) => props
            .selected_terminal()
            .filter(|_| open)
            .map(|terminal| FeatureAction::CloseTerminal { lease: terminal.lease.clone() }),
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
        UiIntent::Command(EDIT_FILE_COMMAND) => {
            (props.editable && !props.types_file()).then_some(FeatureAction::EditFile)
        }
        // Only the one that is drawn: what it writes over is what the page shows.
        UiIntent::Command(id @ (SAVE_FILE_COMMAND | OVERWRITE_FILE_COMMAND)) => {
            let draft = props.draft.as_ref().filter(|draft| draft.can_save())?;
            draft.save_button().filter(|(_, _, command)| *command == id)?;
            Some(if id == SAVE_FILE_COMMAND { FeatureAction::SaveFile } else { FeatureAction::OverwriteFile })
        }
        UiIntent::Command(DISCARD_FILE_COMMAND) => {
            props.draft.as_ref().is_some_and(|draft| !draft.saving).then_some(FeatureAction::DiscardFile)
        }
        UiIntent::Command(TURN_ALL_COMMAND | TURN_READ_COMMAND)
        | UiIntent::Choose { listbox: TURN_LAYOUT_KEY, .. }
        | UiIntent::Diff { .. }
            if open && props.tab == WorkspaceTab::Turn =>
        {
            turn::intent_action(&props.turn, intent)
        }
        UiIntent::Command(id) => {
            (Command::from_id_str(id) == Some(Command::WorkspaceChoose)).then_some(FeatureAction::ChooseDirectory)
        }
        UiIntent::Choose { listbox: FOLDERS_KEY, index } if props.types_folder() => props
            .folders
            .get(index)
            .map(|folder| FeatureAction::OpenDirectory { path: folder.directory.as_str().to_owned() }),
        UiIntent::Choose { listbox: TABS_KEY, index } if open => {
            WorkspaceTab::ALL.get(index).copied().map(FeatureAction::SelectTab)
        }
        UiIntent::Choose { listbox: FILES_SHOWN_KEY, index } if open && props.tab == WorkspaceTab::Files => {
            FilesShown::ALL.get(index).copied().map(FeatureAction::ShowFiles)
        }
        UiIntent::Choose { listbox: PRODUCED_KEY, index } if props.lists(FilesShown::Produced) => {
            let ProducedState::Files(files) = &props.produced else { return None };
            files.get(index).map(|file| FeatureAction::OpenFile { path: file.path.clone() })
        }
        UiIntent::Choose { listbox: FILES_KEY, index } if props.lists(FilesShown::All) => {
            props.files.get(index).and_then(|item| match item.kind {
                FileNodeKind::Folder { expanded } => {
                    Some(FeatureAction::ToggleFolder { path: item.path.clone(), expand: !expanded })
                }
                // Of a file the turn changed its changes are looked at first; the whole file is one press on.
                FileNodeKind::File if item.change.is_some() => {
                    Some(FeatureAction::Review(TurnAction::ShowFile { path: item.path.as_str().into() }))
                }
                FileNodeKind::File => Some(FeatureAction::OpenFile { path: item.path.clone() }),
                // The row's path is its folder's with nothing after the separator.
                FileNodeKind::Omitted { more } => more.then(|| FeatureAction::LoadMoreFiles {
                    folder: item.path.strip_suffix('/').unwrap_or(&item.path).to_owned(),
                }),
            })
        }
        UiIntent::Choose { listbox: CHANGES_KEY, index } if open && props.tab == WorkspaceTab::Changes => {
            let width = CHANGE_BUTTONS.len();
            let change = props.changes.get(index / width)?;
            let action = ChangeAction::ALL.get(index % width).copied()?;
            Some(FeatureAction::Change { path: change.path.clone(), action })
        }
        UiIntent::Choose { listbox: DRAFT_KEY, index } => {
            props.draft.as_ref()?.rows().get(index).map(|row| match *row {
                DraftRow::List { from, .. } => FeatureAction::ListLines { from },
                DraftRow::Line(index) => FeatureAction::EditLine { index },
                DraftRow::Insert => FeatureAction::InsertLine,
                DraftRow::Remove => FeatureAction::RemoveLine,
            })
        }
        UiIntent::Choose { listbox: TERMINALS_KEY, index } if open => {
            props.terminals.get(index).map(|terminal| FeatureAction::SelectTerminal { lease: terminal.lease.lease_id })
        }
        UiIntent::Terminal { terminal: TERMINAL_SCREEN_KEY, act } if open => props
            .selected_terminal()
            .map(|terminal| FeatureAction::ActOnTerminal { lease: terminal.lease.clone(), act }),
        UiIntent::Choose { .. }
        | UiIntent::Link { .. }
        | UiIntent::Placed { .. }
        | UiIntent::Terminal { .. }
        | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
mod tests;
