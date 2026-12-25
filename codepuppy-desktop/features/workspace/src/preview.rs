//! The file that is open: its tab, what can be done with it, and what is in it. While it is edited its lines
//! stand in its place.

use std::sync::Arc;

use codepuppy_ui::components::{IconButton, Item, Mark, Menu, MenuItem, Skeleton, Stack, Status, StatusMark};
use codepuppy_ui::{BrandName, Choice, ChoiceLabel, CodeFace, IconName, Message, Node, Tone};

use crate::{
    AutoSaveStatus, CLOSE_PREVIEW_COMMAND, COPY_IMAGE_COMMAND, DISCARD_FILE_COMMAND, DRAFT_KEY, DRAFT_OPTION_KEY,
    DocumentPageView, DraftRow, DraftStep, DraftView, EDIT_FILE_COMMAND, FILE_MENU_KEY, FileEdit, ImageView,
    IntegrityBadge, OPEN_WITH_COMMAND, OfficeKindView, PICTURE_KEY, PREVIEW_BACK_COMMAND, PREVIEW_FORWARD_COMMAND,
    PREVIEW_RELOAD_COMMAND, PREVIEW_SURFACE_KEY, PictureView, PreviewBodyView, PreviewFormat, PreviewPaneState,
    PreviewPaneView, QUICK_LOOK_COMMAND, REVEAL_FILE_COMMAND, SAVE_COPY_COMMAND, ViewProps, ZOOM_ACTUAL_COMMAND,
    ZOOM_FIT_COMMAND, ZOOM_IN_COMMAND, ZOOM_OUT_COMMAND, review::diff_line, typed_line,
};

/// Its tab: the mark of its kind, its name and the button that closes it.
pub(crate) fn tab(props: &ViewProps) -> Item {
    let name = props.preview.file.as_deref().map(|path| path.rsplit('/').next().unwrap_or(path));
    let label = name.map_or(ChoiceLabel::from(Message::WorkspacePreviewLabel), |name| ChoiceLabel::Text(name.into()));
    Item::new(label).mark(mark(&props.preview, name)).closes(CLOSE_PREVIEW_COMMAND)
}

/// The mark of a file by its ending, and of anything else by what it is shown as.
fn mark(preview: &PreviewPaneView, name: Option<&str>) -> Mark {
    let ending = name.and_then(|name| name.rsplit_once('.')).map(|(_, ending)| ending.to_ascii_lowercase());
    let icon = match ending.as_deref() {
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
            Some(PreviewFormat::HtmlSandbox) => IconName::Globe,
            Some(PreviewFormat::McpApp) => IconName::Plug,
            None => IconName::File,
        },
    };
    icon.into()
}

/// What stands at the end of the row of the tabs while it is seen.
pub(crate) fn actions(props: &ViewProps) -> Vec<Node> {
    vec![menu(props)]
}

/// What can be done with it, at the end of the row of the tabs: other files, the size it is seen in, the file
/// itself.
fn menu(props: &ViewProps) -> Node {
    let preview = &props.preview;
    let item = |words: Message, icon, command| MenuItem::new(words).icon(icon).press(command);
    let back = item(Message::WorkspacePreviewBack, IconName::ArrowLeft, PREVIEW_BACK_COMMAND);
    let forward = item(Message::WorkspacePreviewForward, IconName::ArrowRight, PREVIEW_FORWARD_COMMAND);
    let mut menu = Menu::new(IconButton::new(FILE_MENU_KEY, IconName::More, Message::WorkspacePreviewLabel))
        .item(back.enabled(preview.can_back))
        .item(forward.enabled(preview.can_forward));
    if preview.zoom.is_some() && props.draft.is_none() {
        let step = |words, icon, command| item(words, icon, command).enabled(preview.zoom_step(command).is_some());
        menu = menu.separator().items([
            step(Message::WorkspacePreviewZoomFit, IconName::Maximize, ZOOM_FIT_COMMAND),
            step(Message::WorkspacePreviewZoomActual, IconName::Scan, ZOOM_ACTUAL_COMMAND),
            step(Message::WorkspacePreviewZoomOut, IconName::MagnifierMinus, ZOOM_OUT_COMMAND),
            step(Message::WorkspacePreviewZoomIn, IconName::MagnifierPlus, ZOOM_IN_COMMAND),
        ]);
    }
    let mut of_file = Vec::new();
    if preview.has_picture() {
        of_file.push(item(Message::WorkspaceImageCopy, IconName::Copy, COPY_IMAGE_COMMAND));
    }
    if preview.to_hand_on().is_some() {
        if props.has_finder {
            of_file.push(item(Message::WorkspaceFileQuickLook, IconName::Eye, QUICK_LOOK_COMMAND));
        }
        let reveal = if props.has_finder { Message::WorkspaceFileRevealInFinder } else { Message::WorkspaceFileReveal };
        of_file.extend([
            item(Message::WorkspaceFileSaveCopy, IconName::Download, SAVE_COPY_COMMAND),
            item(reveal, IconName::FolderOpen, REVEAL_FILE_COMMAND),
            item(Message::WorkspaceFileOpenWith, IconName::External, OPEN_WITH_COMMAND),
        ]);
    }
    let edit = item(Message::WorkspaceFileEdit, IconName::Pencil, EDIT_FILE_COMMAND);
    match props.edit {
        FileEdit::No => {}
        FileEdit::Protected => of_file.push(edit.blocked(Message::WorkspaceFileProtected)),
        // Shown again while the line that is typed goes elsewhere: it brings it back to the file.
        FileEdit::Yes => of_file.push(edit.enabled(!props.types_file())),
    }
    if !of_file.is_empty() {
        menu = menu.separator().items(of_file);
    }
    menu.into()
}

/// Whether what is shown takes the height of the page. Anything else is as high as it is and scrolls.
pub(crate) const fn fills(props: &ViewProps) -> bool {
    use PreviewBodyView::{Document, Text};
    props.draft.is_none()
        && !matches!(&props.preview.state, PreviewPaneState::Ready { body: Text { .. } | Document { .. }, .. })
}

/// What is in the file, or the lines of it that are edited, under what is to be known of it.
pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    let said = [checked(&props.preview), saved(props.auto_save)].into_iter().flatten().collect::<Vec<Node>>();
    let said = (!said.is_empty()).then(|| Stack::row("workspace/preview-said").children(said).into());
    let waits = props.preview.laying_out && props.draft.is_none();
    let waits = waits.then(|| Skeleton::new("workspace/preview-laying-out").lines(LAID_OUT_LINES).into());
    let shown = props.draft.as_ref().map_or_else(|| body(&props.preview), |draft| editor(props, draft));
    said.into_iter().chain(waits).chain([shown]).collect()
}

/// How many lines stand for a document that is laid out, as in the released client.
const LAID_OUT_LINES: usize = 6;

/// Whether something the chat produced is what was recorded of it. A file of the folder has no record.
fn checked(preview: &PreviewPaneView) -> Option<Node> {
    let PreviewPaneState::Ready { integrity: Some(integrity), .. } = &preview.state else { return None };
    let (status, words) = match integrity {
        _ if preview.file.is_some() => return None,
        IntegrityBadge::Verified => (Status::Success, Message::WorkspacePreviewVerified),
        IntegrityBadge::Unverified => (Status::Warning, Message::WorkspacePreviewUnverified),
    };
    Some(StatusMark::new("workspace/preview-integrity", status).label(words).pill().into())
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

fn body(preview: &PreviewPaneView) -> Node {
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
