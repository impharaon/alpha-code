//! The file that is open: its tab, what can be done with it, and what is in it. While it is edited its lines
//! stand in its place.

use std::sync::Arc;

use codepuppy_ui::components::{
    Button, CodeView, FileAction, InlineNotice, Item, JsonView, Mark, Markdown, MenuItem, Picture, PreviewCard,
    PreviewFrame, PreviewLoading, PreviewPicture, Segmented, Skeleton, Stack, Status, StatusMark, TableView, Text,
    TextSize, file_menu,
};
use codepuppy_ui::{BrandName, Choice, ChoiceLabel, CodeFace, IconName, Message, Node, Tone, UiIntent, nodes};

use crate::review::rows;
use crate::{
    AutoSaveStatus, CLOSE_PREVIEW_COMMAND, COPY_IMAGE_COMMAND, DISCARD_FILE_COMMAND, DRAFT_DIFF_KEY, DRAFT_KEY,
    DRAFT_OPTION_KEY, DocumentPageView, DraftProblemView, DraftRow, DraftStep, DraftView, EDIT_FILE_COMMAND,
    FILE_MENU_KEY, FileEdit, ImageView, IntegrityBadge, MARKDOWN_KEY, OPEN_WITH_COMMAND, OfficeKindView, PICTURE_KEY,
    PREVIEW_BACK_COMMAND, PREVIEW_FORWARD_COMMAND, PREVIEW_RELOAD_COMMAND, PREVIEW_SURFACE_KEY, PictureView,
    PreviewBodyView, PreviewFormat, PreviewPaneState, PreviewPaneView, QUICK_LOOK_COMMAND, READ_AS_KEY,
    REVEAL_FILE_COMMAND, SAVE_COPY_COMMAND, TABLES_KEY, TextLaid, VIEW_GOT_IT_COMMAND, ViewProps, ZOOM_ACTUAL_COMMAND,
    ZOOM_FIT_COMMAND, ZOOM_IN_COMMAND, ZOOM_OUT_COMMAND, typed_line,
};

/// Its tab: the mark of its kind, its name and the button that closes it.
pub(crate) fn tab(props: &ViewProps) -> Item {
    let file = props.preview.file.as_deref().or(props.preview.given.as_deref());
    let name = file.map(|path| path.rsplit('/').next().unwrap_or(path));
    Item::new(title(&props.preview)).mark(mark(&props.preview, name)).closes(CLOSE_PREVIEW_COMMAND)
}

/// The mark of a file by its ending, and of anything else by what it is shown as.
fn mark(preview: &PreviewPaneView, name: Option<&str>) -> Mark {
    let ending = name.and_then(|name| name.rsplit_once('.')).map(|(_, ending)| ending.to_ascii_lowercase());
    let icon = match ending.as_deref() {
        _ if preview.view.is_some() => IconName::Plug,
        _ if preview.answer.is_some() => IconName::Chart,
        Some("doc" | "docx") => return BrandName::Word.into(),
        Some("xls" | "xlsx") => return BrandName::Excel.into(),
        Some("ppt" | "pptx") => return BrandName::Ppt.into(),
        Some("pdf") => return BrandName::Pdf.into(),
        Some("md" | "markdown" | "txt" | "log") => IconName::FileText,
        Some("csv" | "tsv") => IconName::FileSheet,
        Some("html" | "htm") => IconName::Globe,
        Some("mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi") => IconName::Video,
        Some("mp3" | "m4a" | "wav" | "aac" | "flac" | "ogg") => IconName::Volume,
        _ => match preview.format() {
            Some(PreviewFormat::Code) => IconName::FileCode,
            Some(PreviewFormat::Markdown) => IconName::FileText,
            Some(PreviewFormat::Image) => IconName::Image,
            Some(PreviewFormat::Office(OfficeKindView::Docx)) => return BrandName::Word.into(),
            Some(PreviewFormat::Office(OfficeKindView::Xlsx)) => return BrandName::Excel.into(),
            Some(PreviewFormat::Office(OfficeKindView::Pptx)) => return BrandName::Ppt.into(),
            Some(PreviewFormat::Office(OfficeKindView::Pdf)) => return BrandName::Pdf.into(),
            Some(PreviewFormat::Sound) => IconName::Volume,
            Some(PreviewFormat::Film) => IconName::Video,
            Some(PreviewFormat::HtmlSandbox) => IconName::Globe,
            Some(PreviewFormat::McpApp) => IconName::Plug,
            None => IconName::File,
        },
    };
    icon.into()
}

/// What stands at the end of the row of the tabs while it is seen: the two ways to read a text in Markdown, and
/// what is done with the file.
pub(crate) fn actions(props: &ViewProps) -> Vec<Node> {
    let ways = props.reads_markdown().then(|| {
        let ways = [Message::WorkspacePreviewLabel, Message::WorkspacePreviewSource];
        Segmented::new(READ_AS_KEY, Message::WorkspacePreviewMode, ways, usize::from(props.shows_source)).sm().into()
    });
    ways.into_iter().chain([menu(props)]).collect()
}

/// What can be done with it, at the end of the row of the tabs: other files, the size it is seen in, the file
/// itself.
fn menu(props: &ViewProps) -> Node {
    let preview = &props.preview;
    let can = |action: FileAction, command: &'static str, is_there: bool| {
        (action, is_there.then_some(UiIntent::Command(command)))
    };
    let mut offered = vec![
        can(FileAction::Previous, PREVIEW_BACK_COMMAND, preview.can_back),
        can(FileAction::Next, PREVIEW_FORWARD_COMMAND, preview.can_forward),
    ];
    if preview.zoom.is_some() && props.draft.is_none() {
        let step = |action, command| can(action, command, preview.zoom_step(command).is_some());
        offered.extend([
            step(FileAction::FitWidth, ZOOM_FIT_COMMAND),
            step(FileAction::ActualSize, ZOOM_ACTUAL_COMMAND),
            step(FileAction::ZoomOut, ZOOM_OUT_COMMAND),
            step(FileAction::ZoomIn, ZOOM_IN_COMMAND),
        ]);
    }
    if preview.has_picture() {
        offered.push(can(FileAction::CopyPicture, COPY_IMAGE_COMMAND, true));
    }
    if preview.to_hand_on().is_some() {
        if props.has_finder {
            offered.push(can(FileAction::QuickLook, QUICK_LOOK_COMMAND, true));
        }
        offered.extend([
            can(FileAction::SaveCopy, SAVE_COPY_COMMAND, true),
            can(FileAction::Reveal, REVEAL_FILE_COMMAND, true),
            can(FileAction::OpenDefault, OPEN_WITH_COMMAND, true),
        ]);
    }
    let menu = file_menu(FILE_MENU_KEY, offered);
    let edit = MenuItem::new(Message::WorkspaceFileEdit).icon(IconName::Pencil).press(EDIT_FILE_COMMAND);
    match props.edit {
        FileEdit::No => menu,
        FileEdit::Protected => menu.separator().item(edit.blocked(Message::WorkspaceFileProtected)),
        // Shown again while the line that is typed goes elsewhere: it brings it back to the file.
        FileEdit::Yes => menu.separator().item(edit.enabled(!props.types_file())),
    }
    .into()
}

/// Whether what is shown is as high as it is and scrolls. Anything else takes the height of the page.
pub(crate) const fn scrolls(props: &ViewProps) -> bool {
    use PreviewBodyView::{Document, Text};
    props.draft.is_some()
        || matches!(&props.preview.state, PreviewPaneState::Ready { body: Text { .. } | Document { .. }, .. })
}

/// What is in the file, or the lines of it that are edited, under what is to be known of it.
pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    let said = saved(props.auto_save).map(|said| Stack::row("workspace/preview-said").children(vec![said]).into());
    let said = said.into_iter().chain(other_versions(props));
    let shown = match &props.draft {
        Some(draft) => vec![Stack::column("workspace/preview-draft").children(vec![editor(props, draft)]).into()],
        None => body(props),
    };
    said.chain(shown).collect()
}

/// Where the versions lie that are not in the file: those of a save that was taken back or cut off under the words of
/// the conflict, and each that a save did take the place of in words of its own.
fn other_versions(props: &ViewProps) -> impl Iterator<Item = Node> {
    let places = props.beside.iter().map(|place| {
        Text::new(format!("workspace/file-beside:{place}"), place.clone()).size(TextSize::Small).muted().into()
    });
    let places: Vec<Node> = places.collect();
    let notice = InlineNotice::new(BESIDE_KEY, Tone::Warning, Message::WorkspaceFileChangedOutside);
    let conflict = (!places.is_empty()).then(|| notice.children(places).into());
    let still_open = props.still_open.iter().enumerate().map(|(at, words)| {
        InlineNotice::new(format!("workspace/file-still-open:{at}"), Tone::Info, ChoiceLabel::Text(words.clone()))
            .into()
    });
    conflict.into_iter().chain(still_open)
}

const BESIDE_KEY: &str = "workspace/file-beside";

/// How many lines stand for a document that is laid out, as in the released client.
const LAID_OUT_LINES: usize = 6;

/// How many stand for a view of a connector that is fetched.
const VIEW_LINES: usize = 4;

/// Whether something the chat produced is what was recorded of it. A file of the folder has no record, and
/// neither has a block of an answer or what a call gave.
fn checked(preview: &PreviewPaneView, integrity: Option<IntegrityBadge>) -> Option<(Status, Message)> {
    match integrity? {
        _ if preview.file.is_some() || preview.answer.is_some() || preview.given.is_some() => None,
        IntegrityBadge::Verified => Some((Status::Success, Message::WorkspacePreviewVerified)),
        IntegrityBadge::Unverified => Some((Status::Warning, Message::WorkspacePreviewUnverified)),
    }
}

/// What became of the last save.
fn saved(save: AutoSaveStatus) -> Option<Node> {
    let status = match save {
        AutoSaveStatus::Off => return None,
        AutoSaveStatus::Saving => Status::Running,
        AutoSaveStatus::Saved => Status::Success,
        AutoSaveStatus::Failed => Status::Error,
        AutoSaveStatus::Unconfirmed => Status::Warning,
    };
    Some(StatusMark::new("workspace/auto-save", status).label(save.message()).pill().into())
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
    // The same words with the places stand over the edit.
    let is_said = |problem: &&DraftProblemView| {
        !props.beside.is_empty() && problem.message == Message::WorkspaceFileChangedOutside
    };
    if let Some(problem) = draft.problem.as_ref().filter(|problem| !is_said(problem)) {
        children.push(Node::Alert { key: "workspace/draft-problem", message: problem.message.key() });
    }
    if draft.incomparable {
        let message = Message::WorkspaceFileIncomparable.key();
        children.push(Node::Notice { key: "workspace/draft-incomparable", message });
    }
    if !draft.diff.is_empty() {
        let label_message = Message::WorkspaceDiffLabel.key();
        children.push(Node::Diff { key: DRAFT_DIFF_KEY, label_message, rows: rows(&draft.diff), notes: None });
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

/// The name of the file that is open, or what its tab is called.
fn title(preview: &PreviewPaneView) -> ChoiceLabel {
    if let Some(path) = &preview.file {
        return ChoiceLabel::Text(path.rsplit('/').next().unwrap_or(path).to_owned());
    }
    if let Some(name) = &preview.given {
        return ChoiceLabel::Text(name.clone());
    }
    if let Some(title) = preview.view.as_ref().and_then(|view| view.title.clone()) {
        return ChoiceLabel::Text(title);
    }
    preview.answer.as_deref().map_or(Message::WorkspacePreviewLabel, block_name).into()
}

/// What a block of an answer is called, by its language.
fn block_name(language: &str) -> Message {
    match language {
        "mermaid" => Message::WorkspaceBlockDiagram,
        "chart" => Message::WorkspaceBlockChart,
        "datatable" => Message::WorkspaceBlockTable,
        "callout" => Message::WorkspaceBlockCallout,
        "math" => Message::WorkspaceBlockFormula,
        _ => Message::WorkspaceBlockOther,
    }
}

/// What tells the language of the text that is open: the ending of the name of a file, or what the fence of a
/// block said.
fn ending(preview: &PreviewPaneView) -> Option<String> {
    if let Some(language) = &preview.answer {
        return Some(language.clone()).filter(|language| !language.is_empty());
    }
    let name = preview.file.as_deref().or(preview.given.as_deref())?.rsplit('/').next()?;
    name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase())
}

/// The pages one after another, each under a line with its number and title.
fn document(pages: &[DocumentPageView], more: bool) -> Node {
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
    // The cells of a table stand under each other only in a font of fixed width.
    let pages = Node::Code { key: "workspace/preview-pages", face: CodeFace::Code, text: shown.join("\n\n") };
    Stack::column("workspace/preview-paper").padding(PAGE).children(vec![pages]).into()
}

/// The room around a text that is read.
const PAGE: [u16; 4] = [16; 4];

/// The room around a block of an answer.
const BLOCK_PAGE: [u16; 4] = [12; 4];

/// What lies around a text that is read.
const READ_PAGE: [u16; 4] = [28, 32, 56, 32];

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

/// What is known of an image: its type, its size in pixels and in bytes.
fn facts(image: &ImageView) -> String {
    let size = image.size.map(|(width, height)| format!("{width} × {height}"));
    let facts = [image.media_type.map(str::to_owned), size, Some(byte_size(image.bytes))];
    facts.into_iter().flatten().collect::<Vec<String>>().join(" · ")
}

fn image(preview: &PreviewPaneView, image: &ImageView) -> Node {
    let facts = facts(image);
    match &image.picture {
        PictureView::Decoding => PreviewLoading::new("workspace/preview-loading").into(),
        PictureView::Drawn { width, height, rgba } => {
            let picture = Picture { width: *width, height: *height, rgba: Arc::clone(rgba) };
            let shown = PreviewPicture::new(PICTURE_KEY, facts, picture);
            if preview.to_hand_on().is_some() { shown.open(OPEN_WITH_COMMAND).into() } else { shown.into() }
        }
        PictureView::Unreadable => {
            let card = PreviewCard::new("workspace/preview-picture-failed", Message::WorkspacePreviewFailed);
            card.tone(Tone::Danger).fact(facts).actions(hand_on(preview)).into()
        }
        // What can be read of a drawing.
        PictureView::None => {
            let words = [image.words.as_str(), if image.more { "…" } else { "" }];
            let words: Vec<&str> = words.into_iter().filter(|part| !part.is_empty()).collect();
            CodeView::new("workspace/preview-image-words", facts, words.join("\n")).into()
        }
    }
}

/// The ways to the file itself, for one that is not shown.
fn hand_on(preview: &PreviewPaneView) -> Vec<Button> {
    let open = Button::new("workspace/preview-open-with", Message::WorkspaceFileOpenWith).press(OPEN_WITH_COMMAND);
    preview.to_hand_on().map(|_| open).into_iter().collect()
}

/// Why nothing is shown, with what can be done about it: the file is loaded again, or opened elsewhere.
fn refused(props: &ViewProps, key: &'static str, tone: Tone, message: Message) -> Vec<Node> {
    let preview = &props.preview;
    let again = Button::primary("workspace/preview-reload", Message::WorkspacePreviewReload);
    let again = preview.to_reload().map(|_| again.press(PREVIEW_RELOAD_COMMAND));
    let name = preview.file.as_deref().map(|path| path.rsplit('/').next().unwrap_or(path).to_owned());
    let card = PreviewCard::new(key, message).tone(tone).fact(name);
    nodes![card.actions(again.into_iter().chain(hand_on(preview)).collect())]
}

fn body(props: &ViewProps) -> Vec<Node> {
    const FAILED: &str = "workspace/preview-failed";
    const BLOCKED: &str = "workspace/preview-blocked";
    let preview = &props.preview;
    match &preview.state {
        // Its tab is there with a file only.
        PreviewPaneState::Empty => Vec::new(),
        PreviewPaneState::Loading { format: Some(PreviewFormat::McpApp), .. } => {
            nodes![of_connector(preview, Skeleton::new("workspace/view-loading").lines(VIEW_LINES).into())]
        }
        PreviewPaneState::NoView(problem) => {
            let notice = InlineNotice::new("workspace/view-failed", Tone::Danger, problem.message());
            nodes![of_connector(preview, notice.title(Message::ConnectorViewFailed).into())]
        }
        PreviewPaneState::Loading { read, .. } => {
            let read = read.map(|(read, all)| {
                let all = all.map(|all| format!(" / {}", byte_size(all))).unwrap_or_default();
                format!("{}{all}", byte_size(read))
            });
            nodes![PreviewLoading::new("workspace/preview-loading").read(read).cancel(CLOSE_PREVIEW_COMMAND)]
        }
        PreviewPaneState::Ready { format, integrity, body } => {
            nodes![ready(props, *format, *integrity, body)]
        }
        PreviewPaneState::NotAuthorised => {
            refused(props, BLOCKED, Tone::Danger, Message::WorkspacePreviewNotAuthorised)
        }
        PreviewPaneState::IntegrityMismatch => {
            refused(props, BLOCKED, Tone::Danger, Message::WorkspaceIntegrityMismatch)
        }
        PreviewPaneState::Unsupported => {
            refused(props, "workspace/preview-unsupported", Tone::Neutral, Message::WorkspacePreviewUnsupported)
        }
        PreviewPaneState::TooLarge => {
            refused(props, "workspace/preview-too-large", Tone::Warning, Message::WorkspacePreviewTooLarge)
        }
        PreviewPaneState::Gone => refused(props, FAILED, Tone::Danger, Message::WorkspaceFileGone),
        PreviewPaneState::NoPermission => refused(props, FAILED, Tone::Danger, Message::WorkspaceFileNoPermission),
        PreviewPaneState::NotConverted => refused(props, FAILED, Tone::Danger, Message::WorkspacePreviewNotConverted),
        PreviewPaneState::Failed => refused(props, FAILED, Tone::Danger, Message::WorkspacePreviewFailed),
    }
}

/// The frame of a view of a connector around what stands in its place.
fn of_connector(preview: &PreviewPaneView, instead: Node) -> Node {
    PreviewFrame::new("workspace/preview-frame", title(preview)).isolated().children(vec![instead]).into()
}

/// The page of a view was kept from an address. Which one is not said: it may tell what is nobody's business.
fn blocked() -> Node {
    let know = Button::new("workspace/view-got-it", Message::ConnectorViewGotIt).press(VIEW_GOT_IT_COMMAND);
    let close = Button::new("workspace/view-close", Message::ConnectorViewClose).press(CLOSE_PREVIEW_COMMAND);
    let notice = InlineNotice::new("workspace/view-blocked", Tone::Warning, Message::ConnectorViewBlocked);
    notice.actions(nodes![know, close]).into()
}

/// What is in the file. What a native view draws has its place in here.
fn ready(props: &ViewProps, format: PreviewFormat, integrity: Option<IntegrityBadge>, body: &PreviewBodyView) -> Node {
    let preview = &props.preview;
    let is_native = *body == PreviewBodyView::NativeSurface;
    let key = if is_native { "workspace/preview-frame" } else { PREVIEW_SURFACE_KEY };
    let mut frame = PreviewFrame::new(key, title(preview));
    if let Some((status, words)) = checked(preview, integrity) {
        frame = frame.status(status, words);
    }
    let is_apart = is_native && preview.file.is_none() && preview.answer.is_none();
    if is_apart && matches!(format, PreviewFormat::HtmlSandbox | PreviewFormat::McpApp) {
        frame = frame.isolated();
    }
    let children = match body {
        PreviewBodyView::Text { text, more, laid } => {
            let note = match laid {
                _ if *more => Some(Message::WorkspacePreviewExcerpt),
                TextLaid::Table { more: true, more_columns: true, .. } => {
                    Some(Message::WorkspacePreviewRowsAndColumnsCut)
                }
                TextLaid::Table { more: true, more_columns: false, .. } => Some(Message::WorkspacePreviewRowsCut),
                TextLaid::Table { more: false, more_columns: true, .. } => Some(Message::WorkspacePreviewColumnsCut),
                TextLaid::Tree { more: true, .. } => Some(Message::WorkspacePreviewPartShown),
                TextLaid::NoJson => Some(Message::WorkspacePreviewNoJson),
                TextLaid::Lines | TextLaid::Page(_) | TextLaid::Table { .. } | TextLaid::Tree { .. } => None,
            };
            frame = frame.note(note);
            let around = |space: [u16; 4], node: Node| {
                nodes![Stack::column("workspace/preview-paper").padding(space).children(vec![node])]
            };
            let paper = |node: Node| around(PAGE, node);
            if let TextLaid::Table { rows, .. } = laid {
                paper(TableView::new("workspace/preview-table", title(preview), Arc::clone(rows)).into())
            } else if let TextLaid::Tree { rows, .. } = laid {
                paper(JsonView::new("workspace/preview-json", title(preview), rows.as_slice()).into())
            } else if format == PreviewFormat::Markdown && preview.is_drawn_block() {
                around(BLOCK_PAGE, Markdown::new(MARKDOWN_KEY, &**text).export(TABLES_KEY).into())
            } else if let (TextLaid::Page(file), false) = (laid, props.shows_source) {
                around(READ_PAGE, Markdown::of_file(MARKDOWN_KEY, file.clone()).into())
            } else {
                let language = if format == PreviewFormat::Markdown { Some("md".to_owned()) } else { ending(preview) };
                nodes![CodeView::new("workspace/preview-text", title(preview), Arc::clone(text)).language(language)]
            }
        }
        PreviewBodyView::Document { pages, more, instead } => {
            frame = frame.note(instead.then_some(Message::WorkspacePreviewNotLaidOut));
            vec![document(pages, *more)]
        }
        PreviewBodyView::Image(shown) => vec![image(preview, shown)],
        PreviewBodyView::NativeSurface => {
            let waits = preview.laying_out.then(|| Skeleton::new("workspace/preview-laying-out").lines(LAID_OUT_LINES));
            let told = preview.view.as_ref().filter(|view| view.was_blocked).map(|_| blocked());
            let waits = told.into_iter().chain(waits.map(Node::from));
            waits.chain([Node::NativeRegion { key: PREVIEW_SURFACE_KEY }]).collect()
        }
    };
    frame.children(children).into()
}
