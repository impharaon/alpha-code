//! The pages of the gallery that show what stands in the right rail: the changes of a turn, the file tree and
//! a file in the preview. The samples are those of the released client's own previews.

use std::sync::Arc;

use codepuppy_ui::components::{
    Button, ChangesHead, CodeView, FileAction, Picture, PreviewCard, PreviewFrame, PreviewLoading, PreviewPicture,
    RailEmpty, RailPage, Stack, Status, Tree, TreeRow, file_menu,
};
use codepuppy_ui::{
    ChoiceLabel, DiffFile, DiffLine, DiffLineTint, DiffRow, IconName, Message, Node, Tone, UiIntent, nodes,
};

const PLANS: &str = r#"import { plans } from "./plans"

/** 判断账户能不能用某项云能力。 */
export function canUse(plan: string, feature: string): boolean {
  const allowed = plans[plan] ?? []
	return allowed.includes(feature) && feature !== "admin"
}
export const ENTITLEMENT_MATRIX = { free: ["chat"], pro: ["chat", "cloud", "image"], team: ["chat", "cloud", "image", "admin", "audit"] } as const"#;

fn file(folder: &str, name: &str, kind: Option<Message>, counts: (u32, u32)) -> DiffFile {
    DiffFile {
        folder: folder.into(),
        name: name.into(),
        kind: kind.map(Message::key),
        additions: counts.0,
        deletions: counts.1,
        open: true,
        whole: kind != Some(Message::WorkspaceTurnDeleted),
    }
}

fn line(kind: DiffLineTint, number: u32, text: &str) -> DiffLine {
    DiffLine { kind, number: Some(number), text: text.into() }
}

/// Changed lines, a line before and what became of it beside each other.
type Pairs = Vec<(Option<DiffLine>, Option<DiffLine>)>;

fn lines(pairs: Pairs, is_split: bool) -> Vec<DiffRow> {
    if is_split {
        return pairs.into_iter().map(|(old, new)| DiffRow::Pair(old, new)).collect();
    }
    let (old, new): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    old.into_iter().chain(new).flatten().map(DiffRow::Line).collect()
}

fn old(number: u32, text: &str) -> Option<DiffLine> {
    Some(line(DiffLineTint::Removed, number, text))
}

fn new(number: u32, text: &str) -> Option<DiffLine> {
    Some(line(DiffLineTint::Added, number, text))
}

/// The changes of a turn, the two sides beside each other or not.
pub fn changes(is_split: bool) -> Node {
    let plans = vec![
        (old(2, r#"export const pro = ["chat", "cloud"]"#), new(2, r#"export const pro = ["chat", "cloud", "image"]"#)),
        (None, new(3, r#"export const team = [...pro, "admin", "audit", "export", "sso", "scim"] as const"#)),
    ];
    let allowed = "\treturn allowed.includes(feature)";
    let allowed = (old(31, allowed), new(32, &format!("{allowed} && feature !== \"admin\"")));
    let mut rows = vec![DiffRow::File(file("src/entitlement/", "plans.ts", None, (3, 2)))];
    rows.push(DiffRow::Blocks { at: 0, count: 2 });
    rows.push(DiffRow::Fold { count: 1, opens: true });
    rows.extend(lines(plans, is_split));
    rows.push(DiffRow::Fold { count: 28, opens: true });
    rows.extend(lines(vec![allowed], is_split));
    rows.push(DiffRow::File(file("docs/", "季度复盘.md", Some(Message::WorkspaceTurnAdded), (2, 0))));
    rows.extend(lines(vec![(None, new(1, "# 季度复盘")), (None, new(2, "价格带与渠道。"))], is_split));
    rows.push(DiffRow::File(file("src/", "old.ts", Some(Message::WorkspaceTurnDeleted), (0, 2))));
    rows.extend(lines(vec![(old(1, "export const old = 1"), None), (old(2, "export default old"), None)], is_split));
    rows.push(DiffRow::File(file("assets/", "logo.png", Some(Message::WorkspaceTurnAdded), (0, 0))));
    rows.push(DiffRow::Note { message: Message::WorkspaceTurnNoText.key() });
    let folder = "packages/desktop/src/renderer/features/preview/";
    rows.push(DiffRow::File(file(folder, "very-long-name-of-a-fixture.json", None, (9000, 4000))));
    rows.push(DiffRow::Note { message: Message::WorkspaceTurnTooLarge.key() });
    let head = ChangesHead::new("gallery/changes-head", 5, 9005, 4004);
    let rows: Arc<[DiffRow]> = rows.into();
    page(nodes![
        head.sides("gallery/changes-sides", is_split, true).all("gallery.press", true),
        Node::Diff { key: "gallery/changes", label_message: Message::WorkspaceTurnLabel.key(), rows, notes: None },
    ])
}

/// A page of the rail, which goes to its edges.
fn page(children: Vec<Node>) -> Node {
    Stack::column("gallery/rail").gap(0).children(children).into()
}

pub fn code() -> Node {
    let code = CodeView::new("gallery/code", "plans.ts".to_owned(), PLANS).language("ts".to_owned());
    let frame = PreviewFrame::new("gallery/frame", "plans.ts".to_owned());
    page(nodes![frame.status(Status::Success, "已校验".to_owned()).isolated().children(nodes![code])])
}

pub fn tree(chosen: usize) -> Node {
    let file = |name: &str, icon: IconName, size: &str| {
        TreeRow::new(name.to_owned()).depth(1).mark(icon).meta(size.to_owned())
    };
    let rows = [
        TreeRow::new("docs".to_owned()).folder(false).mark(IconName::Folder),
        TreeRow::new("src".to_owned()).folder(true).mark(IconName::Folder),
        file("plans.ts", IconName::FileCode, "1.1 KB"),
        file("一个名字很长很长很长很长很长很长很长很长的文件.json", IconName::FileCode, "12 KB").depth(0),
    ];
    page(nodes![Tree::new("gallery/tree", "文件".to_owned(), rows, Some(chosen))])
}

const PRESS: &str = "gallery.press";

/// What is said while a file is read, and when it cannot be shown.
pub fn cards() -> Node {
    let open = |key: &'static str| Button::new(key, "在系统中打开".to_owned()).press(PRESS);
    let loading = PreviewLoading::new("gallery/loading").read("已读取 1.5 MiB".to_owned()).cancel(PRESS);
    let large = PreviewCard::new("gallery/large", "这个文件太大，无法完整预览".to_owned())
        .tone(Tone::Warning)
        .detail("可以查看文件开头的节选，或在系统应用中打开完整文件。".to_owned())
        .fact("plans.ts · 22.9 MiB".to_owned())
        .actions(vec![
            Button::primary("gallery/part", "查看开头节选".to_owned()).press(PRESS),
            open("gallery/large-open"),
        ]);
    let failed = PreviewCard::new("gallery/failed", "读取失败".to_owned())
        .tone(Tone::Danger)
        .detail("读取过程中出错，文件本身可能没有问题。".to_owned())
        .fact("read-failed".to_owned())
        .actions(vec![Button::primary("gallery/again", "重试".to_owned()).press(PRESS), open("gallery/failed-open")]);
    let binary = PreviewCard::new("gallery/binary", "该格式暂不支持内联预览".to_owned())
        .detail("这是一个二进制文件，不会伪装成文本显示。".to_owned())
        .fact("plans.ts · 117 KiB".to_owned())
        .actions(vec![
            open("gallery/binary-open"),
            Button::new("gallery/folder", "打开所在目录".to_owned()).press(PRESS),
        ]);
    page(nodes![loading, large, failed, binary])
}

/// The beginning of a file that is too large, and the menu of the file.
pub fn excerpt() -> Node {
    let press = Some(UiIntent::Command(PRESS));
    let menu = file_menu(
        "gallery/file-menu",
        [
            (FileAction::Previous, None),
            (FileAction::Next, press),
            (FileAction::FitWidth, press),
            (FileAction::ActualSize, press),
            (FileAction::ZoomOut, press),
            (FileAction::ZoomIn, None),
            (FileAction::CopyPicture, press),
            (FileAction::QuickLook, press),
            (FileAction::SaveCopy, press),
            (FileAction::Reveal, press),
            (FileAction::OpenDefault, press),
            (FileAction::OpenWindow, press),
        ],
    );
    let note = "只显示了文件开头的节选（全文 22.9 MiB）。".to_owned();
    let code = CodeView::new("gallery/excerpt", "plans.ts".to_owned(), PLANS).language("ts".to_owned());
    page(nodes![
        Stack::row("gallery/tabs").children(nodes![menu]),
        PreviewFrame::new("gallery/frame", "plans.ts".to_owned()).note(note).children(nodes![code]),
    ])
}

/// A picture wider than the rail: a light field between a red and a blue band.
pub fn picture() -> Node {
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 400;
    let row = |y: u32| match y {
        0..32 => [200, 30, 40, 255],
        368.. => [30, 60, 200, 255],
        _ => [236, 228, 210, 255],
    };
    let rgba = (0..HEIGHT).flat_map(|y| row(y).repeat(WIDTH as usize)).collect::<Vec<u8>>().into();
    let picture = Picture { width: WIDTH, height: HEIGHT, rgba };
    let picture = PreviewPicture::new("gallery/picture", "一张图".to_owned(), picture).open(PRESS);
    page(nodes![PreviewFrame::new("gallery/frame", "logo.png".to_owned()).children(nodes![picture])])
}

/// The pages of the rail that have nothing to show.
pub fn empty(chosen: usize) -> Node {
    let (rail, title, description): (_, ChoiceLabel, ChoiceLabel) = match chosen {
        0 => (
            RailPage::NoRepository,
            Message::WorkspaceTurnNoRepository.into(),
            Message::WorkspaceTurnNoRepositoryNext.into(),
        ),
        1 => (RailPage::Changes, Message::WorkspaceTurnClean.into(), Message::WorkspaceTurnCleanNext.into()),
        2 => (RailPage::Terminal, "还没有终端".to_owned().into(), "在这个项目里运行命令。".to_owned().into()),
        _ => (RailPage::Files, "没有文件".to_owned().into(), "这个文件夹是空的。".to_owned().into()),
    };
    let empty = RailEmpty::new("gallery/empty", rail, title).description(description);
    let first = (rail == RailPage::Terminal)
        .then(|| Button::new("gallery/terminal", Message::WorkspaceTerminalNew).sm().icon(IconName::Plus).press(PRESS));
    page(nodes![empty.actions(first.into_iter().map(Node::from).collect())])
}
