//! The files of the open folder, one folder of it at a time, and the documents the chat wrote. Without a
//! folder, or while another one is chosen, the way to one.

use codepuppy_ui::components::{
    Breadcrumb, Button, ContextMenu, DirectoryRow, Glyph, InlineNotice, Justify, MenuItem, RailEmpty, RailPage,
    Segmented, Skeleton, Stack, Status, StatusMark, Text, TextSize, Tree, TreeRow,
};
use codepuppy_ui::{Choice, Command, IconName, Message, Node, Tone, nodes};

use crate::{
    CLOSE_FOLDER_COMMAND, FILES_KEY, FILES_SHOWN_KEY, FOLDER_MENU_KEY, FOLDER_OPTION_KEY, FOLDERS_KEY, FileNodeKind,
    FileTreeItemView, FilesShown, FilesState, FolderChoiceView, KEEP_FOLDER_COMMAND, OPEN_FOLDER_COMMAND, PRODUCED_KEY,
    PRODUCED_READ_COMMAND, ProducedFileView, ProducedState, READ_FOLDER_COMMAND, REVIEW_SHOWN_KEY, ReviewShown,
    SWITCH_FOLDER_COMMAND, ViewProps, WAY_KEY,
};

/// Whether the page has nothing to list and says so, which takes the height of the page.
pub(crate) fn is_empty(props: &ViewProps) -> bool {
    !props.types_folder()
        && match props.files_shown {
            FilesShown::All => matches!(&props.files, FilesState::Listed(files) if files.is_empty()),
            FilesShown::Produced => matches!(&props.produced, ProducedState::Files(files) if files.is_empty()),
        }
}

pub(crate) fn view(props: &ViewProps) -> Node {
    let mut children = Vec::new();
    if props.types_folder() {
        children.push(folder_field(props));
    }
    if props.directory.is_some() {
        let shown = FilesShown::ALL.iter().position(|one| *one == props.files_shown);
        let choice = Segmented::new(
            FILES_SHOWN_KEY,
            Message::WorkspaceFilesShown,
            FilesShown::ALL.map(FilesShown::message),
            shown,
        );
        children.push(choice.sm().into());
        match props.files_shown {
            FilesShown::All => children.extend(folder(props)),
            FilesShown::Produced => children.push(produced(&props.produced)),
        }
    }
    let page = Stack::column("workspace/files-page").padding([8; 4]).children(children);
    if is_empty(props) { page.grow().into() } else { page.into() }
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
    children.push(crate::typed_line(props, Message::WorkspacePathLabel));
    let keep = Button::ghost("workspace/keep-folder", Message::ModelsCustomCancel).sm().press(KEEP_FOLDER_COMMAND);
    let choose = if props.switching { "workspace/open-project" } else { "workspace/choose" };
    let choose = Button::new(choose, Message::WorkspaceOpenProject).sm().press(Command::WorkspaceChoose);
    let open = Button::new("workspace/open-folder", Message::WorkspaceOpenPath).sm().press(OPEN_FOLDER_COMMAND);
    let mut buttons = nodes![choose, open.enabled(props.typed_folder().is_some())];
    if props.switching {
        buttons.insert(0, keep.into());
    }
    children.push(Stack::row("workspace/folder-actions").justify(Justify::End).children(buttons).into());
    Stack::column("workspace/folder").children(children).into()
}

/// Where the list is, and what lies there. A right click on the way there has what is done with the folder
/// itself.
fn folder(props: &ViewProps) -> Vec<Node> {
    let root = props.directory.as_ref().map(|directory| {
        let name = directory.as_str().rsplit(['/', '\\']).find(|name| !name.is_empty());
        name.unwrap_or(directory.as_str()).to_owned()
    });
    let names: Vec<String> = root.into_iter().chain(folder_names(&props.folder).map(str::to_owned)).collect();
    let last = names.len().saturating_sub(1);
    let way = names.into_iter().enumerate().fold(Breadcrumb::new(WAY_KEY), |way, (depth, name)| {
        if depth == last { way.here(name) } else { way.to(name, (WAY_KEY, depth)) }
    });
    let switch = MenuItem::new(Message::WorkspaceSwitchFolder).icon(IconName::Folder).press(SWITCH_FOLDER_COMMAND);
    let close = MenuItem::new(Message::WorkspaceClose).icon(IconName::X).press(CLOSE_FOLDER_COMMAND);
    let all = ReviewShown::ALL.iter().position(|shown| *shown == ReviewShown::All).unwrap_or_default();
    let all = MenuItem::new(Message::WorkspaceReviewAll).icon(IconName::GitCompare).press((REVIEW_SHOWN_KEY, all));
    let way = ContextMenu::new(FOLDER_MENU_KEY, Message::WorkspaceFolderMenu, way)
        .item(all)
        .separator()
        .items([switch.enabled(!props.switching), close]);
    let shown = match &props.files {
        FilesState::Reading => Skeleton::new("workspace/files-loading").lines(5).into(),
        FilesState::Failed => InlineNotice::new("workspace/files-failed", Tone::Danger, Message::WorkspaceFilesFailed)
            .actions(nodes![Button::new("workspace/files-read", Message::CommonRetry).sm().press(READ_FOLDER_COMMAND)])
            .into(),
        FilesState::Listed(files) if files.is_empty() => {
            RailEmpty::new("workspace/files-empty", RailPage::Files, Message::WorkspaceFilesEmpty).into()
        }
        FilesState::Listed(files) => list(files),
    };
    nodes![way, shown]
}

/// The names of the folders on the way to `folder`, which is relative to the open one.
pub(crate) fn folder_names(folder: &str) -> impl Iterator<Item = &str> {
    folder.split('/').filter(|name| !name.is_empty())
}

/// A press on a folder goes into it, one on a file opens it.
fn list(files: &[FileTreeItemView]) -> Node {
    let row = |item: &FileTreeItemView| {
        let row = TreeRow::new(item.name.clone());
        let row = match item.kind {
            FileNodeKind::Folder => row.mark(IconName::Folder),
            FileNodeKind::File => row,
            FileNodeKind::Omitted { more } => row.mark(IconName::More).enabled(more),
        };
        if item.dirty { row.change(Message::WorkspaceFileDirty, Tone::Warning) } else { row }
    };
    Tree::new(FILES_KEY, Message::WorkspaceFileTreeLabel, files.iter().map(row), None).list().into()
}

/// The documents the chat wrote. Each opens in the preview.
fn produced(produced: &ProducedState) -> Node {
    let files = match produced {
        ProducedState::Reading => return Skeleton::new("workspace/produced-loading").lines(4).into(),
        ProducedState::Failed => {
            let again = Button::new("workspace/produced-read", Message::CommonRetry).sm().press(PRODUCED_READ_COMMAND);
            let said = InlineNotice::new("workspace/produced-state", Tone::Danger, Message::WorkspaceProducedFailed);
            return said.actions(nodes![again]).into();
        }
        ProducedState::Files(files) if files.is_empty() => {
            return RailEmpty::new("workspace/produced-state", RailPage::Files, Message::WorkspaceProducedEmpty).into();
        }
        ProducedState::Files(files) => files,
    };
    let title = Text::new("workspace/produced-title", Message::WorkspaceProducedLabel).size(TextSize::Caption).muted();
    let row = |(index, file): (usize, &ProducedFileView)| {
        let key = codepuppy_ui::list_item_key(PRODUCED_KEY, index);
        let lead = Glyph::new(format!("{key}:mark"), IconName::File);
        let (status, words) = if file.is_checked {
            (Status::Success, Message::WorkspaceProducedChecked)
        } else {
            (Status::Idle, Message::WorkspaceProducedUnchecked)
        };
        let check = StatusMark::new(format!("{key}:check"), status).label(words).pill();
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        DirectoryRow::new(key, name.to_owned())
            .description((name != file.path).then(|| file.path.clone()))
            .lead(nodes![lead])
            .badge(nodes![check])
            .open((PRODUCED_KEY, index))
            .into()
    };
    let rows = Stack::column("workspace/produced-rows").gap(0).children(files.iter().enumerate().map(row).collect());
    Stack::column("workspace/produced").children(nodes![title, rows]).into()
}
