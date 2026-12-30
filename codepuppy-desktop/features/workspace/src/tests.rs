//! Workspace page states rendered headlessly, their accessibility tree and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, WorkspaceId};
use codepuppy_contracts::primitives::{
    LeaseGeneration, LeaseId, LeaseOwner, ResourceLease, RevisionToken, Sha256Digest,
};
use codepuppy_contracts::session::{ChangeSide, CommentId};
use codepuppy_contracts::terminal::{TerminalLine, TerminalLook, TerminalRun};
use codepuppy_ui::components::{
    CodeView, InlineNotice, JsonRow, JsonWords, PreviewCard, PreviewFrame, PreviewPicture, RailEmpty, Status,
    all_files_key, close_key, json_row_key, overlay_layer, popup_key, tree_row_key,
};
use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, Env, Key, KeyEvent, Mods, Runtime, col};
use codepuppy_ui::{
    Choice, ChoiceLabel, DesktopTheme, DiffFile, DiffLine, DiffLineTint, DiffPress, DiffRow, I18nCatalog, Locale,
    RenderContext, ThemeChoice, Tone, UiIntent, action_list_key, diff_part_key, list_item_key, option_key, render_node,
};

use super::*;

/// Text no refused or mismatched preview may ever show.
const SECRET: &str = "SECRET-TOKEN-7f3a";

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    let page =
        render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
            w.intents.push(intent);
        });
    col().w_full().h_full().child(page).child(overlay_layer())
}

fn runtime(node: Node, locale: Locale) -> Runtime<Window> {
    runtime_at(node, locale, 1280.0)
}

fn runtime_at(node: Node, locale: Locale, width: f32) -> Runtime<Window> {
    let window = Window { node, locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (width, 1800.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn a11y(rt: &Runtime<Window>, key: &str) -> A11yNode {
    rt.accessibility_tree()
        .nodes
        .into_iter()
        .map(|(_, node)| node)
        .find(|node| node.author_id() == Some(key))
        .unwrap_or_else(|| panic!("{key} is not in the accessibility tree"))
}

fn has(rt: &Runtime<Window>, key: &str) -> bool {
    rt.accessibility_tree().nodes.into_iter().any(|(_, node)| node.author_id() == Some(key))
}

fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let before = rt.state.intents.len();
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    (rt.state.intents.len() > before).then(|| rt.state.intents.last().copied()).flatten()
}

/// Opens the menu keyed `menu`, behind a right click when it has no button, and gives its entries: the words,
/// the key, and whether it can be pressed.
fn entries(rt: &mut Runtime<Window>, menu: &str) -> Vec<(String, String, bool)> {
    let (x, y) = rt.find(menu).unwrap_or_else(|| panic!("{menu} not drawn"));
    if menu == FOLDER_MENU_KEY {
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
    } else {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let of_menu = format!("{}#", popup_key(menu));
    let entries = rt.elements().into_iter().filter_map(|info| {
        let key = info.key.filter(|key| key.starts_with(&of_menu))?;
        Some((info.label?.to_string(), key.to_string(), !info.disabled))
    });
    entries.collect()
}

/// The words of the entries of [`entries`].
fn words(entries: &[(String, String, bool)]) -> Vec<&str> {
    entries.iter().map(|(words, ..)| words.as_str()).collect()
}

/// The entries of the menu keyed `menu` on the page of `props`. The menu is closed again: a page without a
/// window shares what is open with the next one.
fn offered(props: &ViewProps, menu: &str) -> Vec<(String, String, bool)> {
    let mut rt = runtime(view(props), Locale::ZhCn);
    let entries = entries(&mut rt, menu);
    close_menu(&mut rt);
    entries
}

fn close_menu(rt: &mut Runtime<Window>) {
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
    rt.frame(1.0 / 60.0);
}

/// Presses `words` in the menu keyed `menu` and gives what the page takes it for.
fn press_entry(props: &ViewProps, menu: &str, words: &str) -> Option<FeatureAction> {
    let mut rt = runtime(view(props), Locale::ZhCn);
    let entries = entries(&mut rt, menu);
    let (_, key, _) = entries.iter().find(|entry| entry.0 == words).unwrap_or_else(|| panic!("{words}: {entries:?}"));
    let pressed = press(&mut rt, key).and_then(|intent| intent_action(props, intent));
    close_menu(&mut rt);
    pressed
}

fn on(tab: WorkspaceTab) -> ViewProps {
    ViewProps { tab, ..page() }
}

fn directory() -> CanonicalDirectory {
    CanonicalDirectory::new("/Users/a/repo").unwrap()
}

fn lease(id: u64) -> ResourceLease {
    ResourceLease {
        lease_id: LeaseId::new(id),
        owner: LeaseOwner::Workspace { id: WorkspaceId::new("ws_repo").unwrap() },
        generation: LeaseGeneration::new(1),
    }
}

fn item(path: &str, kind: FileNodeKind) -> FileTreeItemView {
    let name = path.rsplit('/').next().unwrap().to_owned();
    FileTreeItemView { path: path.to_owned(), name, kind, dirty: false, protected: false }
}

fn page() -> ViewProps {
    let mut main = item("src/main.rs", FileNodeKind::File);
    main.dirty = true;
    ViewProps {
        has_chat: true,
        folder: String::from("src"),
        files: FilesState::Listed(vec![item("src/bin", FileNodeKind::Folder), main]),
        changes: ChangesState::Listed(vec![
            ChangedFileView {
                path: String::from("src/main.rs"),
                kind: ChangeKind::Modified,
                additions: Some(3),
                deletions: 1,
                seen: Some(RevisionToken::of_bytes(b"main")),
            },
            ChangedFileView {
                path: String::from("README.md"),
                kind: ChangeKind::Added,
                // One of many new files, which is not read for that.
                additions: None,
                deletions: 0,
                seen: Some(RevisionToken::of_bytes(b"read me")),
            },
        ]),
        selected_change: Some(String::from("src/main.rs")),
        hunks: vec![UnifiedDiffHunkView {
            header: String::from("@@ -1,2 +1,3 @@"),
            lines: vec![
                DiffLineView { kind: DiffLineKind::Context, text: String::from("fn main() {") },
                DiffLineView { kind: DiffLineKind::Removed, text: String::from("    old();") },
                DiffLineView { kind: DiffLineKind::Added, text: String::from("    new();") },
            ],
        }],
        auto_save: AutoSaveStatus::Saved,
        terminals: vec![
            TerminalTabView { lease: lease(7), title: String::from("zsh"), running: true, ended: false },
            TerminalTabView { lease: lease(8), title: String::from("cargo test"), running: true, ended: false },
        ],
        selected_terminal: Some(LeaseId::new(7)),
        preview: PreviewPaneView {
            file: Some(String::from("src/main.rs")),
            can_back: true,
            can_forward: false,
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Code,
                integrity: Some(IntegrityBadge::Verified),
                body: PreviewBodyView::Text { text: Arc::from("fn main() {}"), more: false, laid: TextLaid::Lines },
            },
            ..PreviewPaneView::default()
        },
        ..ViewProps::for_directory(Some(directory()))
    }
}

fn preview_states() -> Vec<PreviewPaneState> {
    vec![
        PreviewPaneState::Empty,
        PreviewPaneState::Loading {
            format: Some(PreviewFormat::Office(OfficeKindView::Pptx)),
            read: Some((45, Some(99))),
        },
        PreviewPaneState::Loading { format: None, read: None },
        PreviewPaneState::Ready {
            format: PreviewFormat::Markdown,
            integrity: Some(IntegrityBadge::Unverified),
            body: PreviewBodyView::Text { text: Arc::from("# notes"), more: true, laid: TextLaid::Lines },
        },
        PreviewPaneState::Ready {
            format: PreviewFormat::Office(OfficeKindView::Docx),
            integrity: Some(IntegrityBadge::Verified),
            body: PreviewBodyView::Document { pages: vec![DocumentPageView::default()], more: true, instead: true },
        },
        PreviewPaneState::Ready {
            format: PreviewFormat::Image,
            integrity: Some(IntegrityBadge::Verified),
            body: PreviewBodyView::Image(ImageView::default()),
        },
        PreviewPaneState::Ready {
            format: PreviewFormat::Image,
            integrity: Some(IntegrityBadge::Verified),
            body: PreviewBodyView::Image(ImageView {
                picture: PictureView::Drawn { width: 1, height: 1, rgba: [1, 2, 3, 255].into() },
                ..ImageView::default()
            }),
        },
        PreviewPaneState::Ready {
            format: PreviewFormat::HtmlSandbox,
            integrity: Some(IntegrityBadge::Verified),
            body: PreviewBodyView::NativeSurface,
        },
        PreviewPaneState::Ready {
            format: PreviewFormat::McpApp,
            integrity: None,
            body: PreviewBodyView::NativeSurface,
        },
        PreviewPaneState::NotAuthorised,
        PreviewPaneState::IntegrityMismatch,
        PreviewPaneState::Unsupported,
        PreviewPaneState::TooLarge,
        PreviewPaneState::Gone,
        PreviewPaneState::NoPermission,
        PreviewPaneState::NotConverted,
        PreviewPaneState::NoView(ViewProblem::Disconnected),
        PreviewPaneState::Failed,
    ]
}

#[test]
fn the_tabs_there_are_follow_from_what_the_window_has() {
    use WorkspaceTab::{Files, Preview, Review, Terminal};
    let tabs = |props: &ViewProps| props.rail().tabs().collect::<Vec<_>>();
    // Nothing changed in a chat that does not exist, and there is no terminal without a folder.
    assert_eq!(tabs(&ViewProps::for_directory(None)), [Files]);
    assert_eq!(tabs(&ViewProps::for_directory(Some(directory()))), [Files, Terminal]);
    assert_eq!(tabs(&page()), [Review, Files, Terminal, Preview]);

    // What git says of the folder is there without a chat, once the user asked for it.
    let new = ViewProps::for_directory(Some(directory()));
    assert_eq!(press_entry(&new, FOLDER_MENU_KEY, "全部改动"), Some(FeatureAction::ShowReview(ReviewShown::All)));
    let asked = ViewProps { review_shown: ReviewShown::All, ..new.clone() };
    assert_eq!(tabs(&asked), [Review, Files, Terminal]);
    assert!(!ViewProps { tab: Review, ..new }.is_on(Review), "there was no turn");

    // The one that is gone gives its place to the files.
    let closed = ViewProps { preview: PreviewPaneView::default(), ..on(Preview) };
    let rt = runtime(view(&closed), Locale::ZhCn);
    assert_eq!(a11y(&rt, "workspace/tab-files").is_selected(), Some(true));
    assert!(has(&rt, FILES_KEY) && !has(&rt, "workspace/tab-preview"));

    let mut rt = runtime(view(&page()), Locale::ZhCn);
    let row = a11y(&rt, TABS_KEY);
    assert_eq!((row.role(), row.label()), (A11yRole::TabList, Some("工作区")));
    for tab in tabs(&page()) {
        let pressed = press(&mut rt, tab.key()).and_then(|intent| intent_action(&page(), intent));
        assert_eq!(pressed, Some(FeatureAction::SelectTab(tab)));
    }
    let label = |rt: &Runtime<Window>, tab: WorkspaceTab| a11y(rt, tab.key()).label().unwrap().to_owned();
    assert!(label(&rt, Preview).starts_with("main.rs"), "the tab has the name of the file");
    let counted = ViewProps { turn: changed(false, true), ..page() };
    let counted = a11y(&runtime(view(&counted), Locale::ZhCn), Review.key());
    assert_eq!(counted.description(), Some("2"), "how many files the turn changed");
    let close = press(&mut rt, &close_key(TABS_KEY, 3)).unwrap();
    assert_eq!(intent_action(&page(), close), Some(FeatureAction::ClosePreview));
    assert_eq!(intent_action(&closed, close), None);
}

#[test]
fn every_page_state_validates_and_every_key_resolves_in_both_locales() {
    for tab in [WorkspaceTab::Review, WorkspaceTab::Files, WorkspaceTab::Terminal, WorkspaceTab::Preview] {
        for state in preview_states() {
            for directory in [None, Some(directory())] {
                for auto_save in [
                    AutoSaveStatus::Off,
                    AutoSaveStatus::Saving,
                    AutoSaveStatus::Saved,
                    AutoSaveStatus::Failed,
                    AutoSaveStatus::Unconfirmed,
                ] {
                    let props = ViewProps {
                        tab,
                        directory: directory.clone(),
                        auto_save,
                        preview: PreviewPaneView { state: state.clone(), ..PreviewPaneView::default() },
                        terminal: Some(pane("$ ")),
                        ..page()
                    };
                    let tree = view(&props);
                    assert_eq!(tree.validate(), Ok(()), "{tab:?} {state:?}");
                    for locale in Locale::ALL {
                        assert_eq!(
                            I18nCatalog::new(locale).missing_keys(&tree),
                            Vec::<&str>::new(),
                            "{tab:?} {state:?} {auto_save:?} {locale:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_files_of_one_folder_are_listed_with_the_way_back_to_the_first() {
    let props = ViewProps { folder: String::from("src/app"), ..page() };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let list = a11y(&rt, FILES_KEY);
    assert_eq!((list.role(), list.label()), (A11yRole::Tree, Some("文件")));
    let row = |name| tree_row_key(FILES_KEY, name);
    let folder = a11y(&rt, &row("bin"));
    assert_eq!((folder.role(), folder.label(), folder.is_expanded()), (A11yRole::TreeItem, Some("bin"), None));
    let file = a11y(&rt, &row("main.rs"));
    assert_eq!((file.label(), file.description()), (Some("main.rs"), Some("未保存")), "an edit is not in the file");
    let mut pressed = |key: &str| press(&mut rt, key).and_then(|intent| intent_action(&props, intent));
    let shows = |path: &str| Some(FeatureAction::ShowFolder { path: path.to_owned() });
    assert_eq!(pressed(&row("bin")), shows("src/bin"));
    assert_eq!(pressed(&row("main.rs")), Some(FeatureAction::OpenFile { path: String::from("src/main.rs") }));
    assert_eq!(pressed(&list_item_key(WAY_KEY, 0)), shows(""), "the open folder, by its name");
    assert_eq!(pressed(&list_item_key(WAY_KEY, 1)), shows("src"));
    let there = UiIntent::Choose { listbox: WAY_KEY, index: 2 };
    assert_eq!(intent_action(&props, there), None, "it is there");

    let shown = |files| ViewProps { files, ..page() };
    let failed = shown(FilesState::Failed);
    let mut rt = runtime(view(&failed), Locale::ZhCn);
    let again = press(&mut rt, "workspace/files-read").and_then(|intent| intent_action(&failed, intent));
    assert_eq!(again, Some(FeatureAction::ReadFolder));
    assert_eq!(intent_action(&page(), UiIntent::Command(READ_FOLDER_COMMAND)), None);
    for (files, key) in [
        (FilesState::Failed, "workspace/files-failed"),
        (FilesState::Reading, "workspace/files-loading"),
        (FilesState::Listed(Vec::new()), "workspace/files-empty"),
    ] {
        let rt = runtime(view(&shown(files)), Locale::ZhCn);
        assert!(
            has(&rt, key) && !has(&rt, FILES_KEY) && has(&rt, &list_item_key(WAY_KEY, 0)),
            "{key}: the way back stays"
        );
    }
}

#[test]
fn changes_offer_open_stage_and_revert_and_show_the_unified_diff() {
    let props = ViewProps { review_shown: ReviewShown::All, ..on(WorkspaceTab::Review) };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    assert!(!has(&rt, FILES_KEY), "the file tree is not drawn on the changes tab");
    let list = a11y(&rt, CHANGES_KEY);
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("改动")));
    let first = a11y(&rt, &codepuppy_ui::list_item_key(CHANGES_KEY, 0));
    assert_eq!((first.role(), first.label()), (A11yRole::ListItem, Some("M src/main.rs  +3 −1")));
    assert_eq!(a11y(&rt, &codepuppy_ui::list_item_key(CHANGES_KEY, 1)).label(), Some("A README.md"));
    assert_eq!(a11y(&rt, &action_list_key(CHANGES_KEY, 1, "stage")).role(), A11yRole::Button);

    // The press says which file was seen, for the host to leave another one alone.
    let main = Some(RevisionToken::of_bytes(b"main"));
    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 1, "stage")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change {
            path: String::from("README.md"),
            seen: Some(RevisionToken::of_bytes(b"read me")),
            action: ChangeAction::Stage
        })
    );
    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 0, "revert")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change {
            path: String::from("src/main.rs"),
            seen: main.clone(),
            action: ChangeAction::Revert
        })
    );
    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 0, "open")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change { path: String::from("src/main.rs"), seen: main, action: ChangeAction::Open })
    );

    let line = |kind, number, text: &str| DiffRow::Line(DiffLine { kind, number: Some(number), text: Arc::from(text) });
    let lines = |page: &Node| match page.find(HUNKS_KEY) {
        Some(Node::Diff { rows, .. }) => rows.to_vec(),
        other => panic!("{other:?}"),
    };
    let changed = [line(DiffLineTint::Removed, 2, "    old();"), line(DiffLineTint::Added, 2, "    new();")];
    let first = line(DiffLineTint::Same, 1, "fn main() {");
    assert_eq!(lines(&view(&props)), [&[first][..], &changed].concat());
    assert!(rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains("new();"))));
    // What lies between two places is counted.
    let mut later = props.clone();
    later.hunks.push(UnifiedDiffHunkView {
        header: String::from("@@ -40 +40,2 @@ fn other()"),
        lines: vec![DiffLineView { kind: DiffLineKind::Added, text: String::from("more();") }],
    });
    let between = [DiffRow::Fold { count: 37, opens: false }, line(DiffLineTint::Added, 40, "more();")];
    assert_eq!(lines(&view(&later))[3..], between);
    let cut = ViewProps { omitted_diff_lines: 42, ..props.clone() };
    let cut_tree = view(&cut);
    assert_eq!(cut_tree.validate(), Ok(()));
    assert!(cut_tree.find("workspace/hunks-omitted").is_some());
    let cut_rt = runtime(cut_tree, Locale::ZhCn);
    assert!(cut_rt.elements().iter().any(|info| info.text.as_deref() == Some("… +42")));
    // Without a selected change no diff is drawn.
    let unselected = view(&ViewProps { selected_change: None, ..props.clone() });
    assert!(unselected.find(HUNKS_KEY).is_none());
    assert!(unselected.find("workspace/hunks-omitted").is_none());
    let none = view(&ViewProps { changes: ChangesState::Listed(Vec::new()), ..props.clone() });
    assert!(none.find("workspace/changes-none").is_some() && none.find(CHANGES_KEY).is_none());
    // That git gave no answer is not that nothing changed. It is asked again from there.
    let unread = ViewProps {
        changes: ChangesState::Failed(Message::WorkspaceGitMissing),
        directory: page().directory,
        ..props.clone()
    };
    let failed = view(&unread);
    assert_eq!(failed.validate(), Ok(()));
    assert!(["workspace/changes-none", CHANGES_KEY].iter().all(|key| failed.find(key).is_none()));
    let again = press(&mut runtime(failed, Locale::ZhCn), "workspace/changes-read");
    let again = again.and_then(|intent| intent_action(&unread, intent));
    assert_eq!(again, Some(FeatureAction::ShowReview(ReviewShown::All)));

    let entry = |words| press_entry(&props, REVIEW_MENU_KEY, words);
    assert_eq!(entry("本回合变更"), Some(FeatureAction::ShowReview(ReviewShown::Turn)));
    assert_eq!(entry("全部改动"), Some(FeatureAction::ShowReview(ReviewShown::All)));
}

#[test]
fn only_the_button_of_its_tab_closes_a_terminal() {
    let props = on(WorkspaceTab::Terminal);
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let strip = a11y(&rt, TERMINALS_KEY);
    assert_eq!((strip.role(), strip.label()), (A11yRole::TabList, Some("终端")));
    let tab = |index| list_item_key(TERMINALS_KEY, index);
    let zsh = a11y(&rt, &tab(0));
    assert_eq!((zsh.role(), zsh.is_selected()), (A11yRole::Tab, Some(true)));
    assert!(zsh.label().unwrap().starts_with("zsh"));

    let mut pressed = |key: &str| press(&mut rt, key).and_then(|intent| intent_action(&props, intent));
    assert_eq!(pressed("workspace/tab-files"), Some(FeatureAction::SelectTab(WorkspaceTab::Files)));
    assert_eq!(pressed(&tab(1)), Some(FeatureAction::SelectTerminal { lease: LeaseId::new(8) }));
    assert_eq!(pressed("workspace/terminal-add"), Some(FeatureAction::NewTerminal));
    let close = |index| close_key(TERMINALS_KEY, index);
    assert_eq!(pressed(&close(1)), Some(FeatureAction::CloseTerminal { lease: lease(8) }));
    assert_eq!(pressed(&close(0)), Some(FeatureAction::CloseTerminal { lease: lease(7) }));
    let asked = rt.state.intents.iter().filter_map(|intent| intent_action(&props, *intent));
    assert_eq!(asked.filter(|action| matches!(action, FeatureAction::CloseTerminal { .. })).count(), 2);
}

#[test]
fn an_authorised_preview_shows_its_text_and_the_way_through_the_files_that_were_open() {
    let props = on(WorkspaceTab::Preview);
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let page = view(&props);
    let shown = <&CodeView>::try_from(page.find("workspace/preview-text").unwrap()).unwrap();
    assert_eq!(shown.language.as_deref(), Some("rs"));
    assert_eq!(shown.label, ChoiceLabel::Text(String::from("main.rs")));
    assert!(rt.elements().into_iter().any(|info| info.text.as_deref() == Some("fn main() {}")));
    let status =
        |page: &Node| <&PreviewFrame>::try_from(page.find(PREVIEW_SURFACE_KEY).unwrap()).unwrap().status.clone();
    assert_eq!(status(&page), None, "nobody recorded what a file of the folder says");

    let entries = entries(&mut rt, FILE_MENU_KEY);
    assert_eq!(entries.iter().map(|(_, _, can)| *can).take(2).collect::<Vec<_>>(), [true, false], "{entries:?}");
    let back = press(&mut rt, &entries[0].1).unwrap();
    assert_eq!(intent_action(&props, back), Some(FeatureAction::PreviewBack));
    assert_eq!(intent_action(&props, UiIntent::Command(PREVIEW_FORWARD_COMMAND)), None);

    // What the chat produced says whether it is what was recorded of it.
    let mut product = props;
    product.preview.file = None;
    for (integrity, says) in [
        (IntegrityBadge::Verified, (Status::Success, Message::WorkspacePreviewVerified)),
        (IntegrityBadge::Unverified, (Status::Warning, Message::WorkspacePreviewUnverified)),
    ] {
        let body = PreviewBodyView::Text { text: Arc::from("a"), more: false, laid: TextLaid::Lines };
        product.preview.state =
            PreviewPaneState::Ready { format: PreviewFormat::Code, integrity: Some(integrity), body };
        assert_eq!(status(&view(&product)), Some((says.0, says.1.into())));
    }
    // What a call handed over goes by its name, and nobody recorded it.
    product.preview.given = Some(String::from("说明.rs"));
    let page = view(&product);
    assert_eq!(status(&page), None);
    let shown = <&CodeView>::try_from(page.find("workspace/preview-text").unwrap()).unwrap();
    assert_eq!((&shown.label, shown.language.as_deref()), (&ChoiceLabel::Text(String::from("说明.rs")), Some("rs")));
}

/// What became of a save stands with the file, whether it is still edited or not.
#[test]
fn what_became_of_a_save_is_said_with_the_file() {
    for (save, says) in [
        (AutoSaveStatus::Off, None),
        (AutoSaveStatus::Saving, Some("正在保存…")),
        (AutoSaveStatus::Saved, Some("已保存")),
        (AutoSaveStatus::Failed, Some("没有保存下来")),
        (AutoSaveStatus::Unconfirmed, Some("保存结果未确认")),
    ] {
        for draft in [None, Some(DraftView::default())] {
            let rt = runtime(view(&ViewProps { auto_save: save, draft, ..on(WorkspaceTab::Preview) }), Locale::ZhCn);
            assert_eq!(has(&rt, "workspace/auto-save"), says.is_some());
            assert!(says.is_none_or(|says| a11y(&rt, "workspace/auto-save").label() == Some(says)), "{save:?}");
        }
    }
}

#[test]
fn a_refused_or_mismatched_preview_alerts_and_shows_no_body() {
    let shows_secret = |rt: &Runtime<Window>| {
        rt.elements().into_iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains(SECRET)))
    };
    // Control: a ready preview of the same content does show it, so the scan below can see a leak.
    let mut props = on(WorkspaceTab::Preview);
    props.preview.state = PreviewPaneState::Ready {
        format: PreviewFormat::Code,
        integrity: Some(IntegrityBadge::Verified),
        body: PreviewBodyView::Text { text: Arc::from(SECRET), more: false, laid: TextLaid::Lines },
    };
    assert!(shows_secret(&runtime(view(&props), Locale::ZhCn)));

    for (state, label) in [
        (PreviewPaneState::NotAuthorised, None),
        (PreviewPaneState::IntegrityMismatch, Some("文件内容与记录不一致，没有显示预览")),
    ] {
        props.preview.state = state.clone();
        let rt = runtime(view(&props), Locale::ZhCn);
        let card = a11y(&rt, "workspace/preview-blocked");
        assert!(label.is_none_or(|label| card.label() == Some(label)), "{state:?}");
        assert!(!shows_secret(&rt), "{state:?} shows no body text");
        assert!(!has(&rt, "workspace/preview-text") && !has(&rt, PREVIEW_SURFACE_KEY), "{state:?}");
        assert!(!has(&rt, "workspace/preview-open-with"), "{state:?} is handed to nobody");
    }
}

/// Each reason has words of its own. The button loads the entry that failed, not the file chosen in the
/// tree; what is no file of the folder has none.
#[test]
fn a_preview_that_did_not_load_says_why_and_loads_the_same_file_again() {
    let mut said = BTreeSet::new();
    for state in preview_states() {
        let failed = matches!(
            state,
            PreviewPaneState::Gone
                | PreviewPaneState::NoPermission
                | PreviewPaneState::NotConverted
                | PreviewPaneState::Failed
        );
        let mut props = on(WorkspaceTab::Preview);
        props.preview =
            PreviewPaneView { file: Some(String::from("docs/plan.md")), state, ..PreviewPaneView::default() };
        let mut rt = runtime(view(&props), Locale::ZhCn);
        assert_eq!(has(&rt, "workspace/preview-reload"), failed, "{:?}", props.preview.state);
        let reload = UiIntent::Command(PREVIEW_RELOAD_COMMAND);
        if !failed {
            assert_eq!(intent_action(&props, reload), None);
            continue;
        }
        said.insert(a11y(&rt, "workspace/preview-failed").label().unwrap().to_owned());
        let again = Some(FeatureAction::OpenFile { path: String::from("docs/plan.md") });
        assert_eq!(press(&mut rt, "workspace/preview-reload").and_then(|intent| intent_action(&props, intent)), again);
        props.preview.file = None;
        assert_eq!(intent_action(&props, reload), None);
        assert!(!has(&runtime(view(&props), Locale::ZhCn), "workspace/preview-reload"));
    }
    assert_eq!(said.len(), 4, "{said:?}");
}

/// As in `packages/ui-mac/src/renderer/features/preview/preview-pane.tsx`.
#[test]
fn the_view_of_a_connector_says_that_it_opens_why_it_does_not_and_what_it_was_kept_from() {
    let of = |state: PreviewPaneState, was_blocked: bool| {
        let known = ConnectorViewFacts { title: Some(String::from("Sales")), was_blocked };
        let preview = PreviewPaneView { state, view: Some(known), ..PreviewPaneView::default() };
        ViewProps { preview, ..on(WorkspaceTab::Preview) }
    };
    let drawn = |props: &ViewProps| {
        let page = view(props);
        let frame = <&PreviewFrame>::try_from(page.find("workspace/preview-frame").unwrap()).unwrap().clone();
        assert_eq!((frame.title, frame.is_isolated), (ChoiceLabel::Text(String::from("Sales")), true));
        runtime(page, Locale::ZhCn)
    };
    let loading = of(PreviewPaneState::Loading { format: Some(PreviewFormat::McpApp), read: None }, false);
    let rt = drawn(&loading);
    assert!(has(&rt, "workspace/view-loading") && !has(&rt, "workspace/view-failed"));

    let problems = [
        (ViewProblem::Invalid, "这个应用的资源无效"),
        (ViewProblem::Disconnected, "连接器已断开，重新连接后再打开"),
        (ViewProblem::Denied, "没有权限打开这个应用"),
        (ViewProblem::NotDrawn, "当前系统版本打不开应用视图"),
    ];
    for (problem, words) in problems {
        let rt = drawn(&of(PreviewPaneState::NoView(problem), false));
        assert_eq!(a11y(&rt, "workspace/view-failed").label(), Some("无法打开应用"));
        let said: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
        assert!(said.iter().any(|said| said == words), "{said:?}");
        assert!(rt.find(PREVIEW_SURFACE_KEY).is_none(), "nothing of it is drawn");
    }

    let open = |was_blocked| {
        let body = PreviewBodyView::NativeSurface;
        of(PreviewPaneState::Ready { format: PreviewFormat::McpApp, integrity: None, body }, was_blocked)
    };
    let (quiet, blocked) = (open(false), open(true));
    assert!(!has(&drawn(&quiet), "workspace/view-blocked"));
    let mut rt = drawn(&blocked);
    assert!(rt.find(PREVIEW_SURFACE_KEY).is_some(), "it stays open below the notice");
    let known = press(&mut rt, "workspace/view-got-it").unwrap();
    assert_eq!(intent_action(&blocked, known), Some(FeatureAction::KnowViewBlocked));
    let closed = press(&mut rt, "workspace/view-close").unwrap();
    assert_eq!(intent_action(&blocked, closed), Some(FeatureAction::ClosePreview));
    assert_eq!(intent_action(&quiet, UiIntent::Command(VIEW_GOT_IT_COMMAND)), None);
}

#[test]
fn what_is_shown_stands_in_the_surface_that_a_native_view_covers() {
    let loading = ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Loading { format: None, read: None },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let mut rt = runtime(view(&loading), Locale::EnUs);
    assert!(has(&rt, "workspace/preview-loading"));
    let given_up = press(&mut rt, "workspace/preview-loading:cancel").unwrap();
    assert_eq!(intent_action(&loading, given_up), Some(FeatureAction::ClosePreview));

    let mcp = ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Ready {
                format: PreviewFormat::McpApp,
                integrity: None,
                body: PreviewBodyView::NativeSurface,
            },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let rt = runtime(view(&mcp), Locale::EnUs);
    assert!(rt.find(PREVIEW_SURFACE_KEY).is_some(), "the surface region is laid out for the native view");
    let page = view(&mcp);
    let frame = <&PreviewFrame>::try_from(page.find("workspace/preview-frame").unwrap()).unwrap();
    assert_eq!((frame.status.is_none(), frame.is_isolated), (true, true), "a live view claims no verification");

    let ready = |format, body| ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Ready { format, integrity: Some(IntegrityBadge::Verified), body },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    // The surface holds what is shown, so an accessibility client finds it there too.
    let in_surface = |rt: &Runtime<Window>, key: &str| {
        let nodes = rt.accessibility_tree().nodes;
        let child = nodes.iter().find(|(_, node)| node.author_id() == Some(key)).unwrap().0;
        let surface = nodes.iter().find(|(_, node)| node.author_id() == Some(PREVIEW_SURFACE_KEY));
        let mut inside = surface.unwrap().1.children().to_vec();
        while let Some(id) = inside.pop() {
            if id == child {
                return;
            }
            inside.extend(nodes.iter().find(|(at, _)| *at == id).unwrap().1.children());
        }
        panic!("{key} is not in the surface");
    };
    let sheet =
        |title: Option<&str>, text: &str| DocumentPageView { title: title.map(str::to_owned), text: text.into() };
    let pages = vec![sheet(Some("预算"), "Item │ Cost"), sheet(None, "")];
    let office = PreviewFormat::Office(OfficeKindView::Xlsx);
    let rt =
        runtime(view(&ready(office, PreviewBodyView::Document { pages, more: true, instead: true })), Locale::EnUs);
    in_surface(&rt, "workspace/preview-pages");
    assert_eq!(
        a11y(&rt, "workspace/preview-pages").value(),
        Some("━━ 1 · 预算 ━━\n\nItem │ Cost\n\n━━ 2 ━━\n\n—\n\n…")
    );
    let said = "The original layout couldn’t be shown. This is the text and tables of the document.";
    assert!(rt.elements().into_iter().any(|info| info.text.as_deref() == Some(said)));

    let png = ImageView { media_type: Some("image/png"), size: Some((48, 32)), bytes: 1_587, ..ImageView::default() };
    let facts = "image/png · 48 × 32 · 1.5 KB";
    let pictured = |picture| ImageView { picture, ..png.clone() };
    let drawing = ImageView { bytes: 80, words: String::from("title"), more: true, ..ImageView::default() };
    let shown = |image| view(&ready(PreviewFormat::Image, PreviewBodyView::Image(image)));
    let rgba: Arc<[u8]> = (0..48 * 32 * 4).map(|at| at as u8).collect();
    let drawn = PictureView::Drawn { width: 48, height: 32, rgba: Arc::clone(&rgba) };
    assert!(!format!("{drawn:?}").contains("[0"), "pixels stay out of what is written of a page");
    let page = shown(pictured(drawn));
    let picture = <&PreviewPicture>::try_from(page.find(PICTURE_KEY).unwrap()).unwrap();
    assert_eq!((&picture.alt, picture.picture.width), (&ChoiceLabel::Text(facts.to_owned()), 48));
    assert!(Arc::ptr_eq(&picture.picture.rgba, &rgba), "the pixels are handed on, not copied");
    in_surface(&runtime(page, Locale::EnUs), PICTURE_KEY);
    let cut = shown(pictured(PictureView::Unreadable));
    let card = <&PreviewCard>::try_from(cut.find("workspace/preview-picture-failed").unwrap()).unwrap();
    assert_eq!(card.fact, Some(ChoiceLabel::Text(facts.to_owned())));
    in_surface(&runtime(cut, Locale::EnUs), "workspace/preview-picture-failed");
    in_surface(&runtime(shown(pictured(PictureView::Decoding)), Locale::EnUs), "workspace/preview-loading");
    let page = shown(drawing);
    let words = <&CodeView>::try_from(page.find("workspace/preview-image-words").unwrap()).unwrap();
    assert_eq!((&*words.code, &words.label), ("title\n…", &ChoiceLabel::Text(String::from("80 B"))));

    let empty = ViewProps::for_directory(None);
    let rt = runtime(view(&empty), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/choose").label(), Some("Open project…"));
    assert!(!has(&rt, FILES_KEY) && rt.find(FOLDER_MENU_KEY).is_none());
}

#[test]
fn a_document_offers_the_sizes_there_are_from_where_it_stands() {
    const COMMANDS: [(&str, &str, ZoomStep); 4] = [
        ("适合宽度", ZOOM_FIT_COMMAND, ZoomStep::FitWidth),
        ("原始大小", ZOOM_ACTUAL_COMMAND, ZoomStep::ActualSize),
        ("缩小", ZOOM_OUT_COMMAND, ZoomStep::Smaller),
        ("放大", ZOOM_IN_COMMAND, ZoomStep::Larger),
    ];
    let shown = |zoom, laying_out| ViewProps {
        preview: PreviewPaneView {
            zoom,
            laying_out,
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Office(OfficeKindView::Docx),
                integrity: Some(IntegrityBadge::Verified),
                body: PreviewBodyView::NativeSurface,
            },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let at = |percent, can_shrink, can_grow| Some(ZoomView { percent, can_shrink, can_grow });
    // The four commands in their order: whether each has something to do.
    let cases = [
        (at(None, true, true), [false, true, true, true]),
        (at(Some(100), true, true), [true, false, true, true]),
        (at(Some(50), false, true), [true, true, false, true]),
        (at(Some(300), true, false), [true, true, true, false]),
    ];
    for (zoom, can) in cases {
        let props = shown(zoom, false);
        assert!(view(&props).find("workspace/preview-laying-out").is_none());
        let entries = offered(&props, FILE_MENU_KEY);
        for ((words, command, step), can) in COMMANDS.into_iter().zip(can) {
            assert!(entries.iter().any(|entry| entry.0 == words && entry.2 == can), "{zoom:?} {entries:?}");
            let taken = intent_action(&props, UiIntent::Command(command));
            assert_eq!(taken, can.then_some(FeatureAction::Zoom(step)), "{zoom:?} {words}");
        }
    }
    let waiting = runtime(view(&shown(at(None, true, true), true)), Locale::ZhCn);
    assert!(waiting.find("workspace/preview-laying-out").is_some() && waiting.find(PREVIEW_SURFACE_KEY).is_some());

    // Text has no size of its own, and neither has a document behind the lines that are typed.
    let editing = ViewProps { draft: Some(DraftView::default()), ..shown(at(None, true, true), false) };
    for props in [on(WorkspaceTab::Preview), editing] {
        assert!(!words(&offered(&props, FILE_MENU_KEY)).contains(&"适合宽度"));
        for (_, command, _) in COMMANDS {
            assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{command}");
        }
    }
}

#[test]
fn the_list_of_files_has_them_all_or_the_documents_the_chat_wrote() {
    let nothing = || TasksView {
        scope: ProducedScope::Chat,
        runs: RunsState::Read { usage: String::from("0 B · 0 files"), runs: Vec::new() },
    };
    let listed = |produced| ViewProps {
        tab: WorkspaceTab::Files,
        files_shown: FilesShown::Produced,
        produced,
        tasks: nothing(),
        ..page()
    };
    let choose = |listbox, index| UiIntent::Choose { listbox, index };
    let all = ViewProps { tab: WorkspaceTab::Files, ..page() };
    for (index, shown) in FilesShown::ALL.into_iter().enumerate() {
        let taken = intent_action(&all, choose(FILES_SHOWN_KEY, index));
        assert_eq!(taken, Some(FeatureAction::ShowFiles(shown)));
    }
    assert_eq!(intent_action(&all, choose(PRODUCED_KEY, 0)), None);

    let file = |path: &str, is_checked| ProducedFileView { path: path.to_owned(), is_checked };
    let files = listed(ProducedState::Files(vec![file("out/plan.docx", true), file("notes.md", false)]));
    let mut rt = runtime(view(&files), Locale::ZhCn);
    assert!(!has(&rt, FILES_KEY));
    let row = |index| list_item_key(PRODUCED_KEY, index);
    let check = |index| a11y(&rt, &format!("{}:check", row(index))).label().unwrap().to_owned();
    assert_ne!(check(0), check(1), "whether its structure was checked");
    let opened = press(&mut rt, &row(1)).and_then(|intent| intent_action(&files, intent));
    assert_eq!(opened, Some(FeatureAction::OpenFile { path: String::from("notes.md") }));
    let chosen = |listbox, index| intent_action(&files, choose(listbox, index));
    assert_eq!((chosen(PRODUCED_KEY, 2), chosen(FILES_KEY, 0)), (None, None));

    for (state, key, reads_again) in [
        (ProducedState::Reading, "workspace/produced-loading", false),
        (ProducedState::Files(Vec::new()), "workspace/produced-state", false),
        (ProducedState::Failed, "workspace/produced-read", true),
    ] {
        let props = listed(state);
        let page = view(&props);
        assert_eq!(page.validate(), Ok(()));
        assert!(page.find(key).is_some(), "{key}");
        let taken = intent_action(&props, UiIntent::Command(PRODUCED_READ_COMMAND));
        assert_eq!(taken, reads_again.then_some(FeatureAction::ReadProduced), "{key}");
    }
}

/// The page of the project has the tasks alone. What is pressed is the row that is seen, whichever task it is of, and what
/// could not be had or read is said where it is missing.
#[test]
fn what_tasks_made_is_listed_by_task_for_the_chat_or_the_whole_project() {
    let file = |name: &str, state| RunFileView {
        name: name.to_owned(),
        path: format!(".codepuppy/runs/job/artifacts/{name}"),
        size: Some(String::from("1.0 KiB")),
        state,
    };
    let run = |run: &str, files, trouble| RunView {
        run: run.to_owned(),
        title: format!("the task {run}"),
        files,
        is_readable: trouble != Some(Message::WorkspaceDiskFull),
        trouble,
    };
    let late = Some(Message::WorkspaceRunOwed);
    let runs = vec![
        run("job_2", Vec::new(), late),
        run("job_1", vec![file("a.md", RunFileState::Verified), file("b.md", RunFileState::Mismatch)], None),
        run("job_0", vec![file("c.md", RunFileState::Unlisted)], Some(Message::WorkspaceDiskFull)),
    ];
    let listed = |scope, runs| ViewProps {
        tab: WorkspaceTab::Files,
        files_shown: FilesShown::Produced,
        produced: ProducedState::Files(vec![ProducedFileView { path: String::from("plan.md"), is_checked: true }]),
        tasks: TasksView { scope, runs },
        ..page()
    };
    let choose = |listbox, index| UiIntent::Choose { listbox, index };
    let all = RunsState::Read { usage: String::from("3.0 KiB · 3 files"), runs };
    let project = listed(ProducedScope::Project, all.clone());
    assert_eq!(view(&project).validate(), Ok(()));
    let mut rt = runtime(view(&project), Locale::ZhCn);
    assert!(!has(&rt, &list_item_key(PRODUCED_KEY, 0)), "what the chat wrote is not of the project");
    let opens = |path: &str| Some(FeatureAction::OpenFile { path: format!(".codepuppy/runs/job/artifacts/{path}") });
    for (index, name) in ["a.md", "b.md", "c.md"].into_iter().enumerate() {
        let row = press(&mut rt, &list_item_key(RUN_FILES_KEY, index));
        assert_eq!(row.and_then(|intent| intent_action(&project, intent)), opens(name));
    }
    let again = |index| format!("{}:again", list_item_key(RUN_FETCH_KEY, index));
    let fetched = press(&mut rt, &again(0)).and_then(|intent| intent_action(&project, intent));
    assert_eq!(fetched, Some(FeatureAction::FetchRun { run: String::from("job_2") }));
    assert!(!has(&rt, &again(1)) && has(&rt, &again(2)));
    assert_eq!(intent_action(&project, choose(RUN_FETCH_KEY, 1)), None, "nothing of it is missing");
    assert!(has(&rt, &format!("{}:unreadable", list_item_key(RUN_FETCH_KEY, 2))));
    assert_eq!(intent_action(&project, choose(PRODUCED_KEY, 0)), None);

    let chat = listed(ProducedScope::Chat, all);
    assert!(has(&runtime(view(&chat), Locale::ZhCn), &list_item_key(PRODUCED_KEY, 0)));
    for (index, scope) in ProducedScope::ALL.into_iter().enumerate() {
        let taken = intent_action(&chat, choose(PRODUCED_SCOPE_KEY, index));
        assert_eq!(taken, Some(FeatureAction::ShowProduced(scope)));
    }

    // The documents of the chat are there though those of the tasks cannot be read.
    let failed = listed(ProducedScope::Chat, RunsState::Failed);
    let mut rt = runtime(view(&failed), Locale::ZhCn);
    assert!(has(&rt, &list_item_key(PRODUCED_KEY, 0)));
    let read = press(&mut rt, "workspace/project-read").and_then(|intent| intent_action(&failed, intent));
    assert_eq!(read, Some(FeatureAction::ReadProduced));
    let none = RunsState::Read { usage: String::from("0 B · 0 files"), runs: Vec::new() };
    let none = runtime(view(&listed(ProducedScope::Project, none)), Locale::ZhCn);
    assert_eq!(a11y(&none, "workspace/produced-state").label(), Some("这个项目还没有产出文件"));
}

#[test]
fn a_picture_that_is_drawn_can_be_copied_wherever_it_is_from() {
    let shown = |picture, file: Option<&str>| ViewProps {
        preview: PreviewPaneView {
            file: file.map(str::to_owned),
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Image,
                integrity: Some(IntegrityBadge::Verified),
                body: PreviewBodyView::Image(ImageView { picture, ..ImageView::default() }),
            },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let drawn = || PictureView::Drawn { width: 1, height: 1, rgba: [1, 2, 3, 255].into() };
    // One that moves, a drawing and AVIF are in the native view.
    let in_view = |format, laying_out| {
        let mut props = shown(PictureView::None, Some("a.gif"));
        let body = PreviewBodyView::NativeSurface;
        props.preview.laying_out = laying_out;
        props.preview.state = PreviewPaneState::Ready { format, integrity: Some(IntegrityBadge::Verified), body };
        props
    };
    // With and without a file, which another program could open, too.
    for (props, copies, opens) in [
        (in_view(PreviewFormat::Image, false), true, true),
        (in_view(PreviewFormat::Image, true), false, true),
        (in_view(PreviewFormat::Film, false), false, true),
        (in_view(PreviewFormat::HtmlSandbox, false), false, true),
        (shown(drawn(), Some("a.png")), true, true),
        (shown(drawn(), None), true, false),
        (shown(PictureView::Unreadable, Some("a.png")), false, true),
        (shown(PictureView::Decoding, None), false, false),
        (on(WorkspaceTab::Preview), false, true),
    ] {
        let page = view(&props);
        let entries = offered(&props, FILE_MENU_KEY);
        assert_eq!(words(&entries).contains(&"复制图片"), copies, "{entries:?}");
        assert_eq!(words(&entries).contains(&"用默认应用打开"), opens, "{entries:?}");
        let taken = intent_action(&props, UiIntent::Command(COPY_IMAGE_COMMAND));
        assert_eq!(taken, copies.then_some(FeatureAction::CopyImage));
        if let Some(picture) = page.find(PICTURE_KEY) {
            let picture = <&PreviewPicture>::try_from(picture).unwrap();
            assert_eq!(picture.open, opens.then_some(UiIntent::Command(OPEN_WITH_COMMAND)));
        }
    }
}

#[test]
fn intents_only_apply_to_the_state_shown() {
    let props = on(WorkspaceTab::Files);
    let closed = ViewProps::for_directory(None);
    assert_eq!(intent_action(&closed, UiIntent::Command("workspace.choose")), Some(FeatureAction::ChooseDirectory));
    // With a folder open the same command goes on to another one.
    assert_eq!(intent_action(&props, UiIntent::Command("workspace.choose")), Some(FeatureAction::ChooseDirectory));
    assert_eq!(intent_action(&props, UiIntent::Command(KEEP_FOLDER_COMMAND)), None, "nothing else is chosen");
    for command in [EDIT_FILE_COMMAND, SAVE_FILE_COMMAND, DISCARD_FILE_COMMAND] {
        assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{command}: no file is edited");
    }
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: DRAFT_KEY, index: 0 }), None);
    assert_eq!(intent_action(&closed, UiIntent::Command(NEW_TERMINAL_COMMAND)), None);
    assert_eq!(intent_action(&closed, UiIntent::Choose { listbox: TABS_KEY, index: 1 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TABS_KEY, index: 4 }), None);
    let changes = ViewProps { review_shown: ReviewShown::All, ..on(WorkspaceTab::Review) };
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: FILES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: CHANGES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: CHANGES_KEY, index: 6 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FILES_KEY, index: 2 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TERMINALS_KEY, index: 2 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: HUNKS_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None);
}

#[test]
fn a_typed_path_opens_a_folder_and_an_open_one_can_be_closed() {
    let nothing_typed = ViewProps::for_directory(None);
    let mut rt = runtime(view(&nothing_typed), Locale::ZhCn);
    assert!(has(&rt, FOLDER_INPUT_KEY) && rt.find(FOLDER_MENU_KEY).is_none());
    assert!(a11y(&rt, "workspace/open-folder").is_disabled());
    assert_eq!(press(&mut rt, "workspace/open-folder"), None);
    for blank in ["", "  "] {
        let props = ViewProps { typed: String::from(blank), ..nothing_typed.clone() };
        assert_eq!(intent_action(&props, UiIntent::Command(OPEN_FOLDER_COMMAND)), None);
    }

    let typed = ViewProps { typed: String::from(" /Users/a/repo "), ..nothing_typed };
    let mut rt = runtime(view(&typed), Locale::ZhCn);
    let intent = press(&mut rt, "workspace/open-folder").unwrap();
    assert_eq!(
        intent_action(&typed, intent),
        Some(FeatureAction::OpenDirectory { path: String::from("/Users/a/repo") })
    );
    assert_eq!(intent_action(&typed, UiIntent::Command(CLOSE_FOLDER_COMMAND)), None);

    // With a folder open there is no such line, so nothing typed is taken for a path.
    let open = ViewProps { typed: String::from("/etc"), ..page() };
    assert!(!has(&runtime(view(&open), Locale::ZhCn), "workspace/open-folder"));
    assert_eq!(intent_action(&open, UiIntent::Command(OPEN_FOLDER_COMMAND)), None);
    assert_eq!(press_entry(&open, FOLDER_MENU_KEY, "关闭工作目录"), Some(FeatureAction::CloseWorkspace));
}

/// A folder far down with names nobody can shorten: whatever names it stays inside the narrowest rail there is,
/// and inside the usual one.
#[test]
fn a_long_way_to_a_folder_stays_inside_the_rail() {
    let long = "a-project-with-a-name-that-nobody-would-want-to-type-twice-2026-12-24";
    let deep = format!("/Users/someone/{long}/{long}/{long}");
    let directory = CanonicalDirectory::new(deep.as_str()).unwrap();
    let folder = |label: String| FolderChoiceView { directory: directory.clone(), label };
    let named = ProducedFileView { path: format!("{long}/{long}/{long}.docx"), is_checked: true };
    let change = |path: &str| ChangedFileView {
        path: format!("{long}/{long}/{path}"),
        kind: ChangeKind::Modified,
        additions: Some(1200),
        deletions: 3400,
        seen: None,
    };
    let far = ViewProps {
        directory: Some(directory.clone()),
        folder: format!("{long}/{long}"),
        folders: vec![folder(format!("{long} · {deep}")), folder(String::from("Code Puppy · 默认工作区"))],
        typed: deep.clone(),
        files: FilesState::Listed(vec![item(&format!("{long}/{long}/{long}.rs"), FileNodeKind::File)]),
        produced: ProducedState::Files(vec![named]),
        changes: ChangesState::Listed(vec![change("a.rs"), change(&format!("{long}.rs"))]),
        ..page()
    };
    let review = |review_shown| ViewProps { tab: WorkspaceTab::Review, review_shown, ..far.clone() };
    let shown = |state| {
        let file = Some(format!("{long}/{long}/{long}.pptx"));
        let preview = PreviewPaneView { state, file, ..PreviewPaneView::default() };
        ViewProps { tab: WorkspaceTab::Preview, preview, ..far.clone() }
    };
    let mut pages = vec![
        ("the files", ViewProps { tab: WorkspaceTab::Files, ..far.clone() }),
        ("the folders", ViewProps { tab: WorkspaceTab::Files, switching: true, ..far.clone() }),
        ("the documents", ViewProps { tab: WorkspaceTab::Files, files_shown: FilesShown::Produced, ..far.clone() }),
        ("no folder", ViewProps { directory: None, ..far.clone() }),
        ("every change", review(ReviewShown::All)),
        ("the turn", review(ReviewShown::Turn)),
    ];
    pages.extend(preview_states().into_iter().map(|state| ("a file", shown(state))));
    for (what, props) in pages {
        for (locale, width) in [(Locale::ZhCn, 320.0), (Locale::ZhCn, 400.0), (Locale::EnUs, 320.0)] {
            let rt = runtime_at(view(&props), locale, width);
            let is_outside = |rect: [f32; 4]| rect[0] < -0.5 || rect[0] + rect[2] > width + 0.5;
            // What gleams over a page that is read runs over its edges, and nobody sees it there.
            let is_seen = |info: &codepuppy_ui::host::ElementInfo| info.key.is_some() || info.text.is_some();
            let outside = rt.elements().into_iter().filter(|info| is_seen(info) && is_outside(info.rect));
            let outside: Vec<_> = outside.map(|info| (info.role, info.key, info.text, info.rect)).collect();
            assert!(outside.is_empty(), "{what} {locale:?} {width}: {outside:?}");
        }
    }
}

#[test]
fn an_open_folder_can_be_left_for_another_one_that_is_typed() {
    let open = ViewProps { typed: String::from("ls"), ..page() };
    assert_eq!(press_entry(&open, FOLDER_MENU_KEY, "切换文件夹"), Some(FeatureAction::SwitchDirectory));

    let choosing = ViewProps { switching: true, typed: String::from(" /Users/a/other "), ..page() };
    assert_eq!(press_entry(&choosing, FOLDER_MENU_KEY, "切换文件夹"), None);
    let mut rt = runtime(view(&choosing), Locale::ZhCn);
    assert_eq!(intent_action(&choosing, UiIntent::Command(SWITCH_FOLDER_COMMAND)), None);
    let intent = press(&mut rt, "workspace/open-project").unwrap();
    assert_eq!(intent_action(&choosing, intent), Some(FeatureAction::ChooseDirectory));
    assert!(
        rt.find(FOLDER_MENU_KEY).is_some() && has(&rt, FILES_KEY),
        "the open folder stays until the other is found"
    );
    assert_eq!(a11y(&rt, FOLDER_INPUT_KEY).label(), Some("工作目录路径"));
    let intent = press(&mut rt, "workspace/open-folder").unwrap();
    let other = FeatureAction::OpenDirectory { path: String::from("/Users/a/other") };
    assert_eq!(intent_action(&choosing, intent), Some(other));
    let intent = press(&mut rt, "workspace/keep-folder").unwrap();
    assert_eq!(intent_action(&choosing, intent), Some(FeatureAction::KeepDirectory));
}

#[test]
fn a_folder_is_picked_from_the_list_only_while_one_is_chosen() {
    let folder = |path: &str, label: &str| FolderChoiceView {
        directory: CanonicalDirectory::new(path).unwrap(),
        label: label.to_owned(),
    };
    let folders = vec![folder("/Users/a/code-puppy", "Code Puppy · 默认工作区"), folder("/Users/a/repo", "repo")];
    let none = ViewProps { folders: folders.clone(), ..ViewProps::for_directory(None) };
    let mut rt = runtime(view(&none), Locale::ZhCn);
    let row = |index| format!("{FOLDER_OPTION_KEY}#{index}");
    assert_eq!(a11y(&rt, &row(0)).label(), Some("Code Puppy · 默认工作区"));
    let intent = press(&mut rt, &row(1)).unwrap();
    let repo = FeatureAction::OpenDirectory { path: String::from("/Users/a/repo") };
    assert_eq!(intent_action(&none, intent), Some(repo));
    assert_eq!(intent_action(&none, UiIntent::Choose { listbox: FOLDERS_KEY, index: 2 }), None);

    let open = ViewProps { folders, ..page() };
    assert!(!has(&runtime(view(&open), Locale::ZhCn), &row(0)));
    assert_eq!(intent_action(&open, UiIntent::Choose { listbox: FOLDERS_KEY, index: 0 }), None);
}

#[test]
fn a_file_is_handed_on_unless_it_may_not_be_shown_or_is_gone() {
    let shown = |state| ViewProps {
        preview: PreviewPaneView { file: Some(String::from("a.bin")), state, ..PreviewPaneView::default() },
        has_finder: true,
        ..on(WorkspaceTab::Preview)
    };
    let path = || String::from("a.bin");
    let ways = [
        ("快速查看", FeatureAction::QuickLook { path: path() }),
        ("保存到…", FeatureAction::SaveCopy { path: path() }),
        ("在访达中显示", FeatureAction::RevealFile { path: path() }),
        ("用默认应用打开", FeatureAction::OpenWith { path: path() }),
    ];
    use PreviewPaneState::{Empty, Failed, Gone, IntegrityMismatch, NotAuthorised, TooLarge, Unsupported};
    for state in [Unsupported, TooLarge, Failed] {
        let props = shown(state);
        for (words, action) in &ways {
            assert_eq!(press_entry(&props, FILE_MENU_KEY, words).as_ref(), Some(action));
        }
    }
    let elsewhere = offered(&ViewProps { has_finder: false, ..shown(Unsupported) }, FILE_MENU_KEY);
    assert!(!words(&elsewhere).contains(&"快速查看") && words(&elsewhere).contains(&"保存到…"), "{elsewhere:?}");
    for state in [Empty, Gone, NotAuthorised, IntegrityMismatch] {
        let props = shown(state);
        if props.rail().has_preview {
            let other =
                ViewProps { preview: PreviewPaneView { can_back: true, ..props.preview.clone() }, ..props.clone() };
            let entries = offered(&other, FILE_MENU_KEY);
            assert_eq!(entries.len(), 2, "only the way to other files: {entries:?}");
        }
        for command in [OPEN_WITH_COMMAND, REVEAL_FILE_COMMAND, SAVE_COPY_COMMAND] {
            assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{:?}", props.preview.state);
        }
    }
}

#[test]
fn the_previewed_file_is_edited_line_by_line_and_saved_or_given_up() {
    let shown = ViewProps { edit: FileEdit::Yes, ..on(WorkspaceTab::Preview) };
    let rt = runtime(view(&shown), Locale::ZhCn);
    assert!(has(&rt, "workspace/preview-text") && !has(&rt, DRAFT_KEY));
    let main_path = || String::from("src/main.rs");
    assert_eq!(press_entry(&shown, FILE_MENU_KEY, "编辑文件"), Some(FeatureAction::EditFile { path: main_path() }));
    // The app keeps a protected file itself. The entry stays and says why.
    for (edit, offers) in [(FileEdit::No, None), (FileEdit::Protected, Some(false))] {
        let props = ViewProps { edit, ..shown.clone() };
        let entries = offered(&props, FILE_MENU_KEY);
        assert_eq!(entries.iter().find(|entry| entry.0 == "编辑文件").map(|entry| entry.2), offers);
        assert_eq!(intent_action(&props, UiIntent::Command(EDIT_FILE_COMMAND)), None);
    }

    let line = |index: usize, text: &str| (index, text.to_owned());
    let draft = DraftView {
        path: String::from("src/main.rs"),
        lines: vec![line(2, "two"), line(3, "3")],
        line_count: 9,
        selected: Some(3),
        changed: true,
        saving: false,
        problem: None,
        diff: vec![UnifiedDiffHunkView {
            header: String::from("@@ -4 +4 @@"),
            lines: vec![
                DiffLineView { kind: DiffLineKind::Removed, text: String::from("three") },
                DiffLineView { kind: DiffLineKind::Added, text: String::from("3") },
            ],
        }],
        incomparable: false,
        outside: None,
    };
    let edited = ViewProps { typed: String::from("3"), draft: Some(draft.clone()), ..shown };
    let mut rt = runtime(view(&edited), Locale::ZhCn);
    assert!(!has(&rt, "workspace/preview-text"));
    assert_eq!(a11y(&rt, FOLDER_INPUT_KEY).label(), Some("编辑文件"));
    let line = |kind, text: &str| DiffRow::Line(DiffLine { kind, number: Some(4), text: Arc::from(text) });
    let diff = [
        DiffRow::Fold { count: 3, opens: false },
        line(DiffLineTint::Removed, "three"),
        line(DiffLineTint::Added, "3"),
    ];
    assert!(matches!(view(&edited).find(DRAFT_DIFF_KEY), Some(Node::Diff { rows, .. }) if rows[..] == diff));
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("three")));

    let expected = [
        ("… −2", FeatureAction::ListLines { path: main_path(), from: 0 }),
        ("3  two", FeatureAction::EditLine { path: main_path(), index: 2 }),
        ("4  3", FeatureAction::EditLine { path: main_path(), index: 3 }),
        ("    ＋ ↵", FeatureAction::InsertLine { path: main_path() }),
        ("    － ↵", FeatureAction::RemoveLine { path: main_path() }),
        ("… +5", FeatureAction::ListLines { path: main_path(), from: 4 }),
    ];
    let choices = expected.clone().map(|(label, _)| Choice::text(DRAFT_OPTION_KEY, label.to_owned(), false, true));
    for (index, (label, action)) in expected.into_iter().enumerate() {
        assert_eq!(a11y(&rt, &option_key(&choices, index)).label(), Some(label));
        let intent = press(&mut rt, &option_key(&choices, index)).unwrap();
        assert_eq!(intent_action(&edited, intent), Some(action));
    }
    let intent = press(&mut rt, "workspace/file-save").unwrap();
    assert_eq!(intent_action(&edited, intent), Some(FeatureAction::SaveFile { path: main_path() }));
    let intent = press(&mut rt, "workspace/file-discard").unwrap();
    assert_eq!(intent_action(&edited, intent), Some(FeatureAction::DiscardFile { path: main_path() }));

    // Nothing to save, or a save on its way: neither starts another one.
    for draft in [DraftView { changed: false, ..draft.clone() }, DraftView { saving: true, ..draft.clone() }] {
        let props = ViewProps { draft: Some(draft), ..edited.clone() };
        assert!(a11y(&runtime(view(&props), Locale::ZhCn), "workspace/file-save").is_disabled());
        assert_eq!(intent_action(&props, UiIntent::Command(SAVE_FILE_COMMAND)), None);
    }
    // With no line of it selected there is none to type in, and the file can be gone back to.
    let away = ViewProps { draft: Some(DraftView { selected: None, ..draft }), ..edited };
    let rt = runtime(view(&away), Locale::ZhCn);
    assert!(!has(&rt, FOLDER_INPUT_KEY));
    assert_eq!(
        intent_action(&away, UiIntent::Command(EDIT_FILE_COMMAND)),
        Some(FeatureAction::EditFile { path: main_path() }),
    );
}

#[test]
fn an_edit_that_is_not_in_its_file_says_why_and_offers_the_one_way_out() {
    use DraftStep::{LookUp, Overwrite, Recreate, Save};
    let main_path = || String::from("src/main.rs");
    for (step, key, label, discard, action) in [
        (Save, "workspace/file-save", "保存文件", "放弃修改", FeatureAction::SaveFile { path: main_path() }),
        (LookUp, "workspace/file-save", "核对保存结果", "放弃修改", FeatureAction::SaveFile { path: main_path() }),
        (
            Overwrite,
            "workspace/file-overwrite",
            "覆盖保存",
            "使用磁盘版本",
            FeatureAction::OverwriteFile { path: main_path() },
        ),
        (
            Recreate,
            "workspace/file-overwrite",
            "重新创建",
            "放弃修改",
            FeatureAction::OverwriteFile { path: main_path() },
        ),
    ] {
        let problem = Some(DraftProblemView { message: Message::WorkspaceDiskFull, step });
        // What is typed may say what the disk does by now: the way out is there all the same.
        let draft = DraftView {
            path: main_path(),
            lines: vec![(0, String::new())],
            line_count: 1,
            problem,
            ..DraftView::default()
        };
        let props = ViewProps { draft: Some(draft.clone()), ..on(WorkspaceTab::Preview) };
        let tree = view(&props);
        assert_eq!((tree.validate(), I18nCatalog::new(Locale::EnUs).missing_keys(&tree)), (Ok(()), Vec::new()));
        let mut rt = runtime(tree, Locale::ZhCn);
        let said = a11y(&rt, "workspace/draft-problem");
        assert_eq!((said.role(), said.label()), (A11yRole::Alert, Some("磁盘空间不足，腾出空间后再试")));
        assert_eq!((a11y(&rt, key).label(), a11y(&rt, "workspace/file-discard").label()), (Some(label), Some(discard)));
        let intent = press(&mut rt, key).unwrap();
        assert_eq!(intent_action(&props, intent), Some(action), "{step:?}");

        // The other command writes over something the page does not show, so nothing asks for it.
        let other = if key == "workspace/file-save" { OVERWRITE_FILE_COMMAND } else { SAVE_FILE_COMMAND };
        assert_eq!(intent_action(&props, UiIntent::Command(other)), None, "{step:?}");
        let saving = ViewProps { draft: Some(DraftView { saving: true, ..draft }), ..props };
        assert_eq!(intent_action(&saving, intent), None, "one at a time");
    }
}

/// In the words of the conflict, once, and with the places: whether the file is read or edited. Of a version that a save
/// took the place of it says that it was saved, and nothing of a conflict.
#[test]
fn the_page_of_a_file_says_where_the_versions_lie_that_are_not_in_it() {
    let words = ChoiceLabel::from(Message::WorkspaceFileChangedOutside);
    let places = ["docs/.codepuppy-stage-1", "docs/.codepuppy-aside-2"].map(String::from).to_vec();
    let file = Some(String::from("docs/plan.md"));
    let preview = PreviewPaneView { file, state: PreviewPaneState::Gone, ..PreviewPaneView::default() };
    let read = ViewProps { preview, beside: places.clone(), ..on(WorkspaceTab::Preview) };
    let problem = DraftProblemView { message: Message::WorkspaceFileChangedOutside, step: DraftStep::Overwrite };
    let draft = DraftView {
        path: String::from("docs/plan.md"),
        lines: vec![(0, String::new())],
        line_count: 1,
        problem: Some(problem),
        ..DraftView::default()
    };
    let edited = ViewProps { draft: Some(draft), ..read.clone() };
    for props in [read, edited] {
        let tree = view(&props);
        assert_eq!((tree.validate(), I18nCatalog::new(Locale::EnUs).missing_keys(&tree)), (Ok(()), Vec::new()));
        let notice = <&InlineNotice>::try_from(tree.find("workspace/file-beside").unwrap()).unwrap();
        assert_eq!((&notice.words, notice.tone), (&words, Tone::Warning));
        assert!(tree.find("workspace/draft-problem").is_none());
        let rt = runtime(tree, Locale::ZhCn);
        let said: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
        assert!(places.iter().all(|place| said.contains(place)), "{said:?}");

        let alone = view(&ViewProps { beside: Vec::new(), ..props.clone() });
        assert!(alone.find("workspace/file-beside").is_none());
        assert_eq!(alone.find("workspace/draft-problem").is_some(), props.draft.is_some());

        let still_open = I18nCatalog::new(Locale::ZhCn).filled(Message::WorkspaceFileStillOpen, &places[0]);
        let saved = view(&ViewProps { beside: Vec::new(), still_open: vec![still_open], ..props.clone() });
        assert_eq!((saved.validate(), I18nCatalog::new(Locale::EnUs).missing_keys(&saved)), (Ok(()), Vec::new()));
        let notice = <&InlineNotice>::try_from(saved.find("workspace/file-still-open:0").unwrap()).unwrap();
        let words = "已保存。另一个程序还开着原来的文件，它的内容留在：docs/.codepuppy-stage-1";
        assert_eq!((&notice.words, notice.tone), (&ChoiceLabel::Text(words.to_owned()), Tone::Info));
        assert!(saved.find("workspace/file-beside").is_none());
        assert_eq!(saved.find("workspace/draft-problem").is_some(), props.draft.is_some(), "a conflict is one still");
    }
}

/// No save is offered where every one would be refused again, and nothing else asks for one.
#[test]
fn an_edit_of_a_file_that_takes_none_offers_to_give_it_up_or_to_go_elsewhere() {
    let problem = DraftProblemView { message: Message::WorkspaceFileOutside, step: DraftStep::Elsewhere };
    let draft = DraftView {
        path: String::from("src/main.rs"),
        changed: true,
        line_count: 1,
        problem: Some(problem),
        ..DraftView::default()
    };
    let props = ViewProps { draft: Some(draft), ..on(WorkspaceTab::Preview) };
    let tree = view(&props);
    assert_eq!((tree.validate(), I18nCatalog::new(Locale::EnUs).missing_keys(&tree)), (Ok(()), Vec::new()));
    let mut rt = runtime(tree, Locale::ZhCn);
    assert!(!has(&rt, "workspace/file-save") && !has(&rt, "workspace/file-overwrite"));
    for save in [SAVE_FILE_COMMAND, OVERWRITE_FILE_COMMAND] {
        assert_eq!(intent_action(&props, UiIntent::Command(save)), None);
    }
    assert_eq!(a11y(&rt, "workspace/draft-elsewhere").label(), Some("修改还在，可以放弃修改或选择其他文件"));
    assert_eq!(a11y(&rt, "workspace/file-discard").label(), Some("放弃修改"));
    let discard = press(&mut rt, "workspace/file-discard").unwrap();
    assert_eq!(intent_action(&props, discard), Some(FeatureAction::DiscardFile { path: String::from("src/main.rs") }));
}

/// A terminal that shows `text`.
fn pane(text: &str) -> TerminalPane {
    let run =
        TerminalRun { text: text.to_owned(), columns: text.len() as u16, column: 0, look: TerminalLook::default() };
    let lines = vec![Arc::new(TerminalLine { runs: vec![run], wraps: false })];
    let view = Arc::new(TerminalView { columns: 80, rows: 1, lines, ..TerminalView::default() });
    TerminalPane { view, has_focus: false, shell: Some(String::from("zsh")), fenced: true }
}

/// The line under the terminal.
fn foot(rt: &Runtime<Window>) -> Option<String> {
    let key = codepuppy_ui::terminal_foot_key(TERMINAL_SCREEN_KEY);
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key.as_str()))?.text.map(|text| text.to_string())
}

#[test]
fn the_selected_terminal_shows_its_screen_and_hears_what_is_done_on_it() {
    let props = ViewProps { terminal: Some(pane("$ make")), ..on(WorkspaceTab::Terminal) };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let screen = a11y(&rt, TERMINAL_SCREEN_KEY);
    assert_eq!((screen.role(), screen.label()), (A11yRole::Terminal, Some("zsh")));
    assert_eq!(foot(&rt).as_deref(), Some("运行中 · zsh · 沙箱开启 · 你的部分终端配置可能不生效 · 80×1"));
    assert!(press(&mut rt, TERMINAL_SCREEN_KEY).is_some());
    let heard = |props: &ViewProps| {
        let acts = rt.state.intents.iter().filter_map(|intent| intent_action(props, *intent));
        acts.filter_map(|action| match action {
            FeatureAction::ActOnTerminal { lease, act } => Some((lease, act)),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let acts = heard(&props);
    assert!(acts.iter().any(|(_, act)| matches!(act, TerminalAct::Fits { columns: 2.., rows: 2.. })), "{acts:?}");
    assert!(acts.iter().any(|(_, act)| matches!(act, TerminalAct::Press { clicks: 1, .. })), "{acts:?}");
    assert!(acts.iter().all(|(on, _)| *on == lease(7)));
    // Another one selected: it is the one that hears.
    let other = ViewProps { selected_terminal: Some(LeaseId::new(8)), ..props.clone() };
    assert!(heard(&other).iter().all(|(on, _)| *on == lease(8)));
    // None selected: no screen of another terminal, and nobody hears.
    let none = ViewProps { selected_terminal: None, ..props };
    assert_eq!(heard(&none), []);
    assert!(!has(&runtime(view(&none), Locale::ZhCn), TERMINAL_SCREEN_KEY));
}

#[test]
fn a_terminal_that_ended_says_so_and_keeps_its_screen() {
    let mut props = ViewProps { terminal: Some(pane("bye")), ..on(WorkspaceTab::Terminal) };
    assert!(!has(&runtime(view(&props), Locale::ZhCn), "workspace/terminal-ended"));
    (props.terminals[0].running, props.terminals[0].ended) = (false, true);
    let rt = runtime(view(&props), Locale::ZhCn);
    assert!(has(&rt, "workspace/terminal-ended") && has(&rt, TERMINAL_SCREEN_KEY));
    assert!(foot(&rt).unwrap().starts_with("空闲 · zsh"), "{:?}", foot(&rt));
}

#[test]
fn a_folder_without_a_terminal_says_how_to_get_one() {
    let props = ViewProps { terminals: Vec::new(), selected_terminal: None, ..on(WorkspaceTab::Terminal) };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    assert!(has(&rt, "workspace/terminal-none") && !has(&rt, TERMINALS_KEY));
    let intent = press(&mut rt, "workspace/terminal-new").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::NewTerminal));
}

#[test]
fn the_row_that_counts_unlisted_entries_lists_the_next_batch_while_there_is_one() {
    let mut props = page();
    let omitted = |path: &str, name: &str, more| FileTreeItemView {
        name: name.to_owned(),
        ..item(path, FileNodeKind::Omitted { more })
    };
    let rows = vec![omitted("src/", "… +12", true), omitted("", "… +7", true), omitted("docs/", "… +1", false)];
    props.files = FilesState::Listed(rows);
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let key = |label| tree_row_key(FILES_KEY, label);
    for (label, folder) in [("… +12", "src"), ("… +7", "")] {
        assert!(!a11y(&rt, &key(label)).is_disabled());
        let intent = press(&mut rt, &key(label)).unwrap();
        let more = FeatureAction::LoadMoreFiles { folder: folder.to_owned() };
        assert_eq!(intent_action(&props, intent), Some(more));
    }
    // What no listing can name offers nothing.
    assert!(a11y(&rt, &key("… +1")).is_disabled());
    assert_eq!(press(&mut rt, &key("… +1")), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FILES_KEY, index: 2 }), None);
}

fn turn(state: TurnState) -> ViewProps {
    ViewProps { turn: state, ..on(WorkspaceTab::Review) }
}

fn changed(split: bool, can_split: bool) -> TurnState {
    let head = |name: &str, whole: bool| {
        DiffRow::File(DiffFile {
            folder: Arc::from("src/"),
            name: Arc::from(name),
            kind: (!whole).then(|| Message::WorkspaceTurnDeleted.key()),
            additions: 1,
            deletions: 1,
            open: whole,
            whole,
        })
    };
    let line = |kind| DiffLine { kind, number: Some(7), text: Arc::from("let a = 1;") };
    let rows = [
        (head("main.rs", true), None),
        (DiffRow::Blocks { at: 0, count: 2 }, None),
        (DiffRow::Fold { count: 6, opens: true }, Some(0)),
        (DiffRow::Line(line(DiffLineTint::Added)), Some(1)),
        (DiffRow::Pair(Some(line(DiffLineTint::Removed)), None), Some(1)),
        (DiffRow::Fold { count: 6, opens: false }, Some(2)),
        (head("old.rs", false), None),
        (DiffRow::Note { message: Message::WorkspaceTurnNoText.key() }, None),
    ];
    let (path, patch): (Arc<str>, _) = (Arc::from("src/main.rs"), Sha256Digest::hash_bytes(b"patch"));
    let place = |segment| TurnPlace { path: Arc::clone(&path), patch, segment };
    let (rows, places): (Vec<_>, Vec<_>) = rows.into_iter().map(|(row, segment)| (row, place(segment))).unzip();
    TurnState::Changed(TurnChangesView {
        turn: Some(MessageId::new("msg_1").unwrap()),
        files: 2,
        additions: 2,
        deletions: 2,
        split,
        can_split,
        all_open: false,
        rows: rows.into(),
        places: places.into(),
        notes: Vec::new(),
    })
}

/// The same with a comment under the added line, and one that is written under the pair.
fn commented(text: &str) -> TurnState {
    let TurnState::Changed(mut shown) = changed(false, true) else { unreachable!() };
    let label = String::from("评论第 7 行");
    let editor = TurnNote::Edited { label, text: text.to_owned(), is_new: true };
    shown.notes = vec![TurnNote::Written { id: CommentId(3), text: String::from("为什么？") }, editor];
    let mut rows = shown.rows.to_vec();
    rows.insert(4, DiffRow::Notes(vec![0]));
    rows.insert(6, DiffRow::PairNotes([vec![1], Vec::new()]));
    let mut places = shown.places.to_vec();
    places.insert(4, places[3].clone());
    places.insert(6, places[5].clone());
    (shown.rows, shown.places) = (rows.into(), places.into());
    TurnState::Changed(shown)
}

#[test]
fn a_line_is_written_about_and_what_is_written_is_changed_and_taken_away() {
    let asked = |state: TurnState, key: &str| {
        let props = turn(state);
        let page = view(&props);
        page.validate().unwrap();
        let action = press(&mut runtime(page, Locale::ZhCn), key).and_then(|intent| intent_action(&props, intent));
        action.map(|action| match action {
            FeatureAction::Review(action) => action,
            other => panic!("{other:?}"),
        })
    };
    let path: Arc<str> = Arc::from("src/main.rs");
    let way = |row, side| diff_part_key(TURN_KEY, row, DiffPress::Comment(side));
    let (of, patch) = (MessageId::new("msg_1").unwrap(), Sha256Digest::hash_bytes(b"patch"));
    let on = |side| Some(TurnAction::Comment { turn: of.clone(), path: Arc::clone(&path), patch, side, line: 7 });
    assert_eq!(asked(changed(false, true), &way(3, ChangeSide::New)), on(ChangeSide::New));
    assert_eq!(asked(changed(false, true), &way(4, ChangeSide::Old)), on(ChangeSide::Old));
    let part = |part: &str| format!("{TURN_COMMENTS_KEY}-3:{part}");
    assert_eq!(asked(commented(""), &part("edit")), Some(TurnAction::EditComment(CommentId(3))));
    assert_eq!(asked(commented(""), &part("remove")), Some(TurnAction::RemoveComment(CommentId(3))));
    let (save, cancel) = ("workspace/turn-comment-save", "workspace/turn-comment-cancel");
    assert_eq!(asked(commented("看这里"), save), Some(TurnAction::SaveComment));
    assert_eq!(asked(commented(" \n"), save), None, "nothing is written yet");
    assert_eq!(asked(commented(""), cancel), Some(TurnAction::CancelComment));
    // Nothing is being written there.
    let press = |command| intent_action(&turn(changed(false, true)), UiIntent::Command(command));
    assert_eq!([TURN_COMMENT_SAVE_COMMAND, TURN_COMMENT_CANCEL_COMMAND].map(press), [None, None]);
}

#[test]
fn the_changes_of_a_turn_say_what_they_are_and_every_part_of_them_does_one_thing() {
    let says = |state: TurnState| -> Option<(ChoiceLabel, Option<ChoiceLabel>)> {
        let page = view(&turn(state));
        page.validate().unwrap();
        for locale in [Locale::ZhCn, Locale::EnUs] {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&page), Vec::<&str>::new());
        }
        let empty = page.find("workspace/turn-state").and_then(|node| <&RailEmpty>::try_from(node).ok());
        empty.map(|empty| (empty.title.clone(), empty.description.clone()))
    };
    let words = |title: Message, next: Message| Some((title.into(), Some(next.into())));
    let none = words(Message::WorkspaceTurnNoRepository, Message::WorkspaceTurnNoRepositoryNext);
    assert_eq!(says(TurnState::NoRepository), none);
    let clean = words(Message::WorkspaceTurnClean, Message::WorkspaceTurnCleanNext);
    assert_eq!(says(TurnState::Clean), clean);
    for state in [TurnState::Reading, TurnState::Failed, changed(false, true)] {
        assert_eq!(says(state), None);
    }

    let asked = |state: TurnState, key: &str| {
        let props = turn(state);
        let mut rt = runtime(view(&props), Locale::ZhCn);
        let action = press(&mut rt, key).and_then(|intent| intent_action(&props, intent));
        match action {
            Some(FeatureAction::Review(action)) => Some(action),
            None => None,
            other => panic!("{other:?}"),
        }
    };
    let path: Arc<str> = Arc::from("src/main.rs");
    let row = |row, press| diff_part_key(TURN_KEY, row, press);
    let shown = || changed(false, true);
    assert_eq!(asked(TurnState::Failed, "workspace/turn-read"), Some(TurnAction::Read));
    let all = all_files_key("workspace/turn-head");
    assert_eq!(asked(shown(), &all), Some(TurnAction::ToggleAll));
    let sides = |split: usize| list_item_key(TURN_LAYOUT_KEY, split);
    assert_eq!(asked(shown(), &sides(1)), Some(TurnAction::Split(true)));
    assert_eq!(asked(changed(true, true), &sides(0)), Some(TurnAction::Split(false)));
    assert_eq!(asked(changed(false, false), &sides(1)), None, "there is no room");
    let toggle = TurnAction::ToggleFile { path: Arc::clone(&path) };
    assert_eq!(asked(shown(), &row(0, DiffPress::Open)), Some(toggle));
    let props = turn(shown());
    let whole = press(&mut runtime(view(&props), Locale::ZhCn), &row(0, DiffPress::Whole)).unwrap();
    assert_eq!(intent_action(&props, whole), Some(FeatureAction::OpenFile { path: path.to_string() }));
    let on = |onwards| Some(TurnAction::GoOn { path: Arc::clone(&path), onwards });
    assert_eq!(asked(shown(), &row(1, DiffPress::NextBlock)), on(true));
    assert_eq!(asked(shown(), &row(1, DiffPress::PreviousBlock)), on(false), "it brings the first one into view again");
    let unfold = TurnAction::Unfold { path, segment: 0 };
    assert_eq!(asked(shown(), &row(2, DiffPress::Open)), Some(unfold));
    assert_eq!(asked(shown(), &row(5, DiffPress::Open)), None, "nobody knows these lines");
    // A press on a page that shows something else by now asks for nothing.
    let next = UiIntent::Diff { diff: TURN_KEY, row: 1, press: DiffPress::NextBlock };
    assert_eq!(intent_action(&page(), next), None);
}

/// A table stands in rows and a JSON document as its tree; what is cut or no JSON says so.
#[test]
fn a_file_of_data_stands_as_what_it_is() {
    let props = |laid: TextLaid, more: bool| ViewProps {
        preview: PreviewPaneView {
            file: Some(String::from("data/a.csv")),
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Code,
                integrity: None,
                body: PreviewBodyView::Text { text: Arc::from("a,b"), more, laid },
            },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let note = |page: &Node| <&PreviewFrame>::try_from(page.find(PREVIEW_SURFACE_KEY).unwrap()).unwrap().note.clone();
    let rows: Arc<[Vec<String>]> =
        [["Region", "Total"], ["North", "12"]].map(|row| row.map(str::to_owned).to_vec()).into();
    let table = |more, more_columns| TextLaid::Table { rows: Arc::clone(&rows), more, more_columns };
    let page = view(&props(table(false, false), false));
    assert_eq!(note(&page), None);
    let rt = runtime(page, Locale::ZhCn);
    assert!(has(&rt, "workspace/preview-table") && rt.find("workspace/preview-text").is_none());
    let words = |rt: &Runtime<Window>| rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<_>>();
    assert!(["Region", "Total", "North", "12"].iter().all(|cell| words(&rt).iter().any(|word| word == cell)));
    assert_eq!(note(&view(&props(table(true, false), false))), Some(Message::WorkspacePreviewRowsCut.into()));
    assert_eq!(note(&view(&props(table(false, true), false))), Some(Message::WorkspacePreviewColumnsCut.into()));
    assert_eq!(note(&view(&props(table(true, true), false))), Some(Message::WorkspacePreviewRowsAndColumnsCut.into()));

    let row = |depth, name: Option<&str>, value| JsonRow { depth, name: name.map(str::to_owned), value };
    let tree = vec![row(0, None, JsonWords::Object(1)), row(1, Some("name"), JsonWords::Word("null"))];
    let tree = |more| TextLaid::Tree { rows: tree.clone(), more };
    let mut rt = runtime(view(&props(tree(false), false)), Locale::ZhCn);
    let is_open = |rt: &Runtime<Window>| words(rt).iter().any(|word| word.contains("null"));
    assert!(is_open(&rt), "it is open at first");
    assert_eq!(press(&mut rt, &json_row_key("workspace/preview-json", 0)), None, "the page itself folds it");
    assert!(!is_open(&rt));

    assert_eq!(note(&view(&props(tree(true), false))), Some(Message::WorkspacePreviewPartShown.into()));
    assert_eq!(note(&view(&props(TextLaid::NoJson, false))), Some(Message::WorkspacePreviewNoJson.into()));
    let cut = view(&props(TextLaid::NoJson, true));
    assert_eq!(note(&cut), Some(Message::WorkspacePreviewExcerpt.into()), "it was cut before it was read");
    assert!(cut.find("workspace/preview-text").is_some());
}

/// A chart that is open by itself has the button for its numbers. In a file it is code, as in the released client.
#[test]
fn the_numbers_of_a_chart_that_is_open_by_itself_are_saved() {
    let chart = "```chart\n{\"type\":\"bar\",\"labels\":[\"A\"],\"series\":[{\"name\":\"B\",\"values\":[3]}]}\n```\n";
    let props = |answer: Option<&str>, laid| ViewProps {
        preview: PreviewPaneView {
            answer: answer.map(str::to_owned),
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Markdown,
                integrity: None,
                body: PreviewBodyView::Text { text: Arc::from(chart), more: false, laid },
            },
            ..PreviewPaneView::default()
        },
        ..on(WorkspaceTab::Preview)
    };
    let save = format!("{MARKDOWN_KEY}:block0:save");
    let block = props(Some("chart"), TextLaid::Lines);
    let pressed = press(&mut runtime(view(&block), Locale::ZhCn), &save).unwrap();
    let wanted = FeatureAction::SaveTable { text: chart.to_owned(), number: 0 };
    assert_eq!(intent_action(&block, pressed), Some(wanted));

    let file = props(None, TextLaid::Page(MarkdownFile::read(chart)));
    assert!(runtime(view(&file), Locale::ZhCn).find(&save).is_none());
    assert_eq!(intent_action(&file, pressed), None);
}

/// A text in Markdown is seen as it reads, with its links, or as it is written. Another text has one way only.
#[test]
fn a_text_in_markdown_is_read_or_seen_as_it_is_written() {
    let text = |format, text: &str, shows_source| ViewProps {
        preview: PreviewPaneView {
            file: Some(String::from("docs/plan.md")),
            state: PreviewPaneState::Ready {
                format,
                integrity: None,
                body: PreviewBodyView::Text {
                    text: Arc::from(text),
                    more: false,
                    laid: match format {
                        PreviewFormat::Markdown => TextLaid::Page(MarkdownFile::read(text)),
                        _ => TextLaid::Lines,
                    },
                },
            },
            ..PreviewPaneView::default()
        },
        shows_source,
        ..on(WorkspaceTab::Preview)
    };
    let choose = |listbox, index| UiIntent::Choose { listbox, index };
    let read = text(PreviewFormat::Markdown, "[one](a.md) [two](https://b.test)", false);
    let mut rt = runtime(view(&read), Locale::ZhCn);
    assert!(has(&rt, MARKDOWN_KEY) && rt.find("workspace/preview-text").is_none());
    let link = |rt: &mut Runtime<Window>, number: usize| press(rt, &format!("{MARKDOWN_KEY}:link{number}")).unwrap();
    for (number, address) in ["a.md", "https://b.test"].into_iter().enumerate() {
        let pressed = link(&mut rt, number);
        assert_eq!(intent_action(&read, pressed), Some(FeatureAction::OpenLink(address.to_owned())));
    }
    let ways = |rt: &mut Runtime<Window>, index: usize| press(rt, &list_item_key(READ_AS_KEY, index)).unwrap();
    let as_written = ways(&mut rt, 1);
    assert_eq!(intent_action(&read, as_written), Some(FeatureAction::ShowSource(true)));

    let written = text(PreviewFormat::Markdown, "[one](a.md)", true);
    let page = view(&written);
    let shown = <&CodeView>::try_from(page.find("workspace/preview-text").unwrap()).unwrap();
    assert_eq!((&*shown.code, shown.language.as_deref()), ("[one](a.md)", Some("md")));
    let as_read = ways(&mut runtime(page, Locale::ZhCn), 0);
    assert_eq!(intent_action(&written, as_read), Some(FeatureAction::ShowSource(false)));
    assert_eq!(intent_action(&written, choose(MARKDOWN_KEY, 0)), None, "no link is drawn");

    let code = text(PreviewFormat::Code, "[one](a.md)", false);
    let editing = ViewProps { draft: Some(DraftView::default()), ..read };
    for props in [code, editing] {
        assert!(runtime(view(&props), Locale::ZhCn).find(READ_AS_KEY).is_none());
        for listbox in [READ_AS_KEY, MARKDOWN_KEY] {
            assert_eq!(intent_action(&props, choose(listbox, 0)), None, "{listbox}");
        }
    }
}
