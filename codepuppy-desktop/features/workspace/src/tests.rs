//! Workspace page states rendered headlessly, their accessibility tree and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};
use codepuppy_contracts::terminal::{TerminalLine, TerminalLook, TerminalRun};
use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, Env, Runtime};
use codepuppy_ui::{
    DesktopTheme, DiffFile, DiffLine, DiffLineTint, DiffPress, DiffRow, I18nCatalog, Locale, RenderContext,
    ThemeChoice, UiIntent, action_list_key, diff_part_key, option_key, render_node,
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
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(node: Node, locale: Locale) -> Runtime<Window> {
    let window = Window { node, locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (1280.0, 1800.0), Env::new(false, 2.0));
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

fn item(path: &str, depth: u16, kind: FileNodeKind) -> FileTreeItemView {
    let name = path.rsplit('/').next().unwrap().to_owned();
    FileTreeItemView { path: path.to_owned(), name, depth, kind, dirty: false, protected: false, change: None }
}

fn page() -> ViewProps {
    let mut main = item("src/main.rs", 1, FileNodeKind::File);
    main.dirty = true;
    main.protected = true;
    ViewProps {
        files: vec![
            item("src", 0, FileNodeKind::Folder { expanded: true }),
            main,
            item("docs", 0, FileNodeKind::Folder { expanded: false }),
        ],
        selected_file: Some(String::from("src/main.rs")),
        changes: vec![
            ChangedFileView {
                path: String::from("src/main.rs"),
                kind: ChangeKind::Modified,
                additions: 3,
                deletions: 1,
            },
            ChangedFileView { path: String::from("README.md"), kind: ChangeKind::Added, additions: 12, deletions: 0 },
        ],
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
                body: PreviewBodyView::Text { text: String::from("fn main() {}") },
            },
            ..PreviewPaneView::default()
        },
        ..ViewProps::for_directory(Some(directory()))
    }
}

fn preview_states() -> Vec<PreviewPaneState> {
    vec![
        PreviewPaneState::Empty,
        PreviewPaneState::Loading { format: Some(PreviewFormat::Office(OfficeKindView::Pptx)), percent: Some(45) },
        PreviewPaneState::Loading { format: None, percent: None },
        PreviewPaneState::Ready {
            format: PreviewFormat::Markdown,
            integrity: Some(IntegrityBadge::Unverified),
            body: PreviewBodyView::Text { text: String::from("# notes") },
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
        PreviewPaneState::Failed,
    ]
}

#[test]
fn the_header_names_the_open_directory_or_offers_to_choose_one_in_both_locales() {
    for directory in [None, Some(directory())] {
        let tree = view(&ViewProps::for_directory(directory.clone()));
        assert_eq!(tree.validate(), Ok(()));
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{directory:?} {locale:?}");
        }
    }
    let open = view(&ViewProps::for_directory(Some(directory())));
    assert!(open.find("workspace/directory").is_some() && open.find("workspace/choose").is_none());
    let closed = view(&ViewProps::for_directory(None));
    assert!(closed.find("workspace/directory").is_none() && closed.find("workspace/choose").is_some());
}

#[test]
fn every_page_state_validates_and_every_key_resolves_in_both_locales() {
    for tab in WorkspaceTab::ALL {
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
fn the_file_tree_lists_rows_and_opens_or_toggles_them() {
    let props = page();
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let tabs = a11y(&rt, TABS_KEY);
    assert_eq!((tabs.role(), tabs.label()), (A11yRole::TabList, Some("工作区")));
    assert_eq!(a11y(&rt, "workspace/tab-files").is_selected(), Some(true));
    let tree = a11y(&rt, FILES_KEY);
    assert_eq!((tree.role(), tree.label()), (A11yRole::ListBox, Some("文件")));
    let choices: Vec<Choice> =
        props.files.iter().map(|row| Choice::text(FILE_OPTION_KEY, file_label(row), false, true)).collect();
    let folder = a11y(&rt, &option_key(&choices, 0));
    assert_eq!((folder.role(), folder.label()), (A11yRole::ListBoxOption, Some("▾ src")));
    let main = a11y(&rt, &option_key(&choices, 1));
    assert_eq!(
        (main.role(), main.label(), main.is_selected()),
        (A11yRole::ListBoxOption, Some("  main.rs ●"), Some(true))
    );
    assert_eq!(a11y(&rt, "workspace/file-dirty").role(), A11yRole::Status);
    assert_eq!(a11y(&rt, "workspace/file-protected").role(), A11yRole::Status);
    let auto_save = a11y(&rt, "workspace/auto-save");
    assert_eq!(auto_save.role(), A11yRole::Status);

    let intent = press(&mut rt, &option_key(&choices, 0)).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::ToggleFolder { path: String::from("src"), expand: false })
    );
    let intent = press(&mut rt, &option_key(&choices, 2)).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::ToggleFolder { path: String::from("docs"), expand: true })
    );
    let intent = press(&mut rt, &option_key(&choices, 1)).unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::OpenFile { path: String::from("src/main.rs") }));
}

#[test]
fn changes_offer_open_stage_and_revert_and_show_the_unified_diff() {
    let props = ViewProps { tab: WorkspaceTab::Changes, ..page() };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    assert!(!has(&rt, FILES_KEY), "the file tree is not drawn on the changes tab");
    let list = a11y(&rt, CHANGES_KEY);
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("改动")));
    let first = a11y(&rt, &codepuppy_ui::list_item_key(CHANGES_KEY, 0));
    assert_eq!((first.role(), first.label()), (A11yRole::ListItem, Some("M src/main.rs  +3 −1")));
    assert_eq!(a11y(&rt, &action_list_key(CHANGES_KEY, 1, "stage")).role(), A11yRole::Button);

    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 1, "stage")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change { path: String::from("README.md"), action: ChangeAction::Stage })
    );
    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 0, "revert")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change { path: String::from("src/main.rs"), action: ChangeAction::Revert })
    );
    let intent = press(&mut rt, &action_list_key(CHANGES_KEY, 0, "open")).unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::Change { path: String::from("src/main.rs"), action: ChangeAction::Open })
    );

    let lines: Vec<Option<String>> =
        (0..4).map(|row| a11y(&rt, &codepuppy_ui::list_item_key(HUNKS_KEY, row)).label().map(str::to_owned)).collect();
    assert_eq!(
        lines,
        [Some("@@ -1,2 +1,3 @@"), Some(" fn main() {"), Some("-    old();"), Some("+    new();")]
            .map(|line| line.map(String::from))
    );
    // Without a selected change no diff is drawn.
    let unselected = view(&ViewProps { selected_change: None, ..props });
    assert!(unselected.find(HUNKS_KEY).is_none());
}

#[test]
fn switching_tabs_keeps_every_terminal_lease() {
    let props = page();
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let strip = a11y(&rt, "workspace/terminal-strip");
    assert_eq!((strip.role(), strip.label()), (A11yRole::Group, Some("终端")));
    let terminals: Vec<Choice> = props
        .terminals
        .iter()
        .map(|terminal| Choice::text(TERMINAL_OPTION_KEY, terminal.title.clone(), false, true))
        .collect();
    let zsh = a11y(&rt, &option_key(&terminals, 0));
    assert_eq!((zsh.role(), zsh.label(), zsh.is_selected()), (A11yRole::Tab, Some("zsh"), Some(true)));

    let intent = press(&mut rt, "workspace/tab-changes").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::SelectTab(WorkspaceTab::Changes)));
    let switched = ViewProps { tab: WorkspaceTab::Changes, ..props.clone() };
    let rt_switched = runtime(view(&switched), Locale::ZhCn);
    assert_eq!(
        a11y(&rt_switched, &option_key(&terminals, 1)).label(),
        Some("cargo test"),
        "the strip outlives the tab"
    );

    let intent = press(&mut rt, &option_key(&terminals, 1)).unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::SelectTerminal { lease: LeaseId::new(8) }));
    let intent = press(&mut rt, "workspace/terminal-new").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::NewTerminal));
    let intent = press(&mut rt, "workspace/terminal-close").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::CloseTerminal { lease: lease(7) }));

    // Only the close button ever asks to close a terminal.
    let closing: Vec<UiIntent> = rt
        .state
        .intents
        .iter()
        .copied()
        .filter(|intent| matches!(intent_action(&props, *intent), Some(FeatureAction::CloseTerminal { .. })))
        .collect();
    assert_eq!(closing, [UiIntent::Command(CLOSE_TERMINAL_COMMAND)]);
    let nothing_selected = ViewProps { selected_terminal: None, ..props };
    assert_eq!(intent_action(&nothing_selected, UiIntent::Command(CLOSE_TERMINAL_COMMAND)), None);
    let rt = runtime(view(&nothing_selected), Locale::ZhCn);
    assert!(a11y(&rt, "workspace/terminal-close").is_disabled());
}

#[test]
fn an_authorised_preview_shows_its_text_format_and_history() {
    let props = page();
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let pane = a11y(&rt, "workspace/preview");
    assert_eq!((pane.role(), pane.label()), (A11yRole::Group, Some("预览")));
    let text = a11y(&rt, "workspace/preview-text");
    assert_eq!(text.label(), Some("预览"));
    assert!(text.is_read_only());
    let aria =
        rt.elements().into_iter().find(|info| info.key.as_deref() == Some("workspace/preview-text")).unwrap().role;
    assert_eq!(aria, "textbox");
    let preview_text = codepuppy_ui::widgets::preview_text_key("workspace/preview-text");
    assert_eq!(
        rt.elements()
            .into_iter()
            .find(|info| info.key.as_deref() == Some(preview_text.as_str()))
            .unwrap()
            .text
            .as_deref(),
        Some("fn main() {}")
    );
    let format = a11y(&rt, "workspace/preview-format");
    assert_eq!((format.role(), format.label()), (A11yRole::Status, Some("</>")));
    assert_eq!(a11y(&rt, "workspace/preview-integrity").role(), A11yRole::Status);
    assert_eq!(a11y(&rt, "workspace/preview-back").role(), A11yRole::Button);
    assert!(a11y(&rt, "workspace/preview-forward").is_disabled());

    let intent = press(&mut rt, "workspace/preview-back").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::PreviewBack));
    assert_eq!(press(&mut rt, "workspace/preview-forward"), None, "a disabled button asks for nothing");
    assert_eq!(intent_action(&props, UiIntent::Command(PREVIEW_FORWARD_COMMAND)), None);
}

#[test]
fn a_refused_or_mismatched_preview_alerts_and_shows_no_body() {
    let shows_secret = |rt: &Runtime<Window>| {
        rt.elements().into_iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains(SECRET)))
    };
    // Control: a ready preview of the same content does show it, so the scan below can see a leak.
    let mut props = page();
    props.preview.state = PreviewPaneState::Ready {
        format: PreviewFormat::Code,
        integrity: Some(IntegrityBadge::Verified),
        body: PreviewBodyView::Text { text: String::from(SECRET) },
    };
    assert!(shows_secret(&runtime(view(&props), Locale::ZhCn)));

    for (state, label) in [
        (PreviewPaneState::NotAuthorised, None),
        (PreviewPaneState::IntegrityMismatch, Some("文件内容与记录不一致，没有显示预览")),
    ] {
        props.preview.state = state.clone();
        let rt = runtime(view(&props), Locale::ZhCn);
        let alert = a11y(&rt, "workspace/preview-blocked");
        assert_eq!(alert.role(), A11yRole::Alert, "{state:?}");
        if let Some(label) = label {
            assert_eq!(alert.label(), Some(label));
        }
        assert!(!shows_secret(&rt), "{state:?} shows no body text");
        assert!(!has(&rt, "workspace/preview-text") && !has(&rt, PREVIEW_SURFACE_KEY), "{state:?}");
        assert!(!has(&rt, "workspace/preview-format") && !has(&rt, "workspace/preview-integrity"), "{state:?}");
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
        let mut props = page();
        props.preview =
            PreviewPaneView { file: Some(String::from("docs/plan.md")), state, ..PreviewPaneView::default() };
        let mut rt = runtime(view(&props), Locale::ZhCn);
        assert_eq!(has(&rt, "workspace/preview-reload"), failed, "{:?}", props.preview.state);
        let reload = UiIntent::Command(PREVIEW_RELOAD_COMMAND);
        if !failed {
            assert_eq!(intent_action(&props, reload), None);
            continue;
        }
        let alert = a11y(&rt, "workspace/preview-failed");
        assert_eq!(alert.role(), A11yRole::Alert);
        said.insert(alert.label().unwrap().to_owned());
        let again = Some(FeatureAction::OpenFile { path: String::from("docs/plan.md") });
        assert_eq!(press(&mut rt, "workspace/preview-reload").and_then(|intent| intent_action(&props, intent)), again);
        props.preview.file = None;
        assert_eq!(intent_action(&props, reload), None);
        assert!(!has(&runtime(view(&props), Locale::ZhCn), "workspace/preview-reload"));
    }
    assert_eq!(said.len(), 4, "{said:?}");
}

#[test]
fn loading_shows_progress_and_web_previews_reserve_the_native_surface() {
    let loading = ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Loading {
                format: Some(PreviewFormat::Office(OfficeKindView::Pptx)),
                percent: Some(45),
            },
            ..PreviewPaneView::default()
        },
        ..page()
    };
    let rt = runtime(view(&loading), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/preview-loading").label(), Some("Loading…"));
    assert_eq!(a11y(&rt, "workspace/preview-progress").label(), Some("45%"));
    assert_eq!(a11y(&rt, "workspace/preview-format").label(), Some("PPTX"));

    let mcp = ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Ready {
                format: PreviewFormat::McpApp,
                integrity: None,
                body: PreviewBodyView::NativeSurface,
            },
            ..PreviewPaneView::default()
        },
        ..page()
    };
    let rt = runtime(view(&mcp), Locale::EnUs);
    assert!(rt.find(PREVIEW_SURFACE_KEY).is_some(), "the surface region is laid out for the native view");
    assert_eq!(a11y(&rt, "workspace/preview-format").label(), Some("MCP"));
    assert!(!has(&rt, "workspace/preview-integrity"), "a live view claims no verification");

    let ready = |format, body| ViewProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Ready { format, integrity: Some(IntegrityBadge::Verified), body },
            ..PreviewPaneView::default()
        },
        ..page()
    };
    // The surface holds what is shown, so an accessibility client finds it there too.
    let in_surface = |rt: &Runtime<Window>, key: &str| {
        let nodes = rt.accessibility_tree().nodes;
        let child = nodes.iter().find(|(_, node)| node.author_id() == Some(key)).unwrap().0;
        let surface = nodes.iter().find(|(_, node)| node.author_id() == Some(PREVIEW_SURFACE_KEY));
        assert!(surface.is_none_or(|(_, node)| node.children().contains(&child)), "{key}");
        assert!(rt.find(key).is_some() && rt.find(PREVIEW_SURFACE_KEY).is_some(), "{key}");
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
    assert_eq!(a11y(&rt, "workspace/preview-text-only").label(), Some("TXT"));
    let said = "The original layout couldn’t be shown. This is the text and tables of the document.";
    assert_eq!(a11y(&rt, "workspace/preview-not-laid-out").label(), Some(said));

    let png = ImageView { media_type: Some("image/png"), size: Some((48, 32)), bytes: 1_587, ..ImageView::default() };
    let facts = "image/png · 48 × 32 · 1.5 KB";
    let pictured = |picture| ImageView { picture, ..png.clone() };
    let drawing = ImageView { bytes: 80, words: String::from("title"), more: true, ..ImageView::default() };
    let shown = |image| runtime(view(&ready(PreviewFormat::Image, PreviewBodyView::Image(image))), Locale::EnUs);
    let parts = [PICTURE_KEY, "workspace/preview-picture-loading", "workspace/preview-picture-failed"];
    let rgba: std::sync::Arc<[u8]> = (0..48 * 32 * 4).map(|at| at as u8).collect();
    let drawn = PictureView::Drawn { width: 48, height: 32, rgba: std::sync::Arc::clone(&rgba) };
    assert!(!format!("{drawn:?}").contains("[0"), "pixels stay out of what is written of a page");
    let states = [
        (PictureView::None, None),
        (drawn, Some(PICTURE_KEY)),
        (PictureView::Decoding, Some("workspace/preview-picture-loading")),
        (PictureView::Unreadable, Some("workspace/preview-picture-failed")),
    ];
    for (picture, part) in states {
        let page = view(&ready(PreviewFormat::Image, PreviewBodyView::Image(pictured(picture))));
        if let Some(Node::RasterImage { alt, width, height, rgba: mounted, .. }) = page.find(PICTURE_KEY) {
            assert_eq!((alt.as_str(), *width, *height), (facts, 48, 32));
            assert!(std::sync::Arc::ptr_eq(mounted, &rgba), "the pixels are handed on, not copied");
        }
        let rt = runtime(page, Locale::EnUs);
        in_surface(&rt, "workspace/preview-image");
        assert_eq!(a11y(&rt, "workspace/preview-image").value(), Some(facts));
        assert_eq!(parts.into_iter().filter(|key| has(&rt, key)).collect::<Vec<_>>(), Vec::from_iter(part));
        part.into_iter().for_each(|key| in_surface(&rt, key));
        assert!(!has(&rt, "workspace/preview-image-words"));
    }
    let rt = shown(drawing);
    assert_eq!(a11y(&rt, "workspace/preview-image").value(), Some("80 B"));
    assert_eq!(a11y(&rt, "workspace/preview-image-words").value(), Some("title\n…"));

    let empty = ViewProps::for_directory(None);
    let rt = runtime(view(&empty), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/preview-empty").label(), Some("Choose a file to preview it here"));
    assert_eq!(a11y(&rt, "workspace/choose").label(), Some("Open project…"));
    assert!(!has(&rt, TABS_KEY) && !has(&rt, "workspace/terminal-strip"));
}

#[test]
fn a_document_offers_the_sizes_there_are_from_where_it_stands() {
    const COMMANDS: [(&str, &str, ZoomStep); 4] = [
        ("workspace/preview-zoom-out", ZOOM_OUT_COMMAND, ZoomStep::Smaller),
        ("workspace/preview-zoom-in", ZOOM_IN_COMMAND, ZoomStep::Larger),
        ("workspace/preview-zoom-fit", ZOOM_FIT_COMMAND, ZoomStep::FitWidth),
        ("workspace/preview-zoom-actual", ZOOM_ACTUAL_COMMAND, ZoomStep::ActualSize),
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
        ..page()
    };
    let at = |percent, can_shrink, can_grow| Some(ZoomView { percent, can_shrink, can_grow });
    // The four commands in their order: whether each has something to do.
    let cases = [
        (at(None, true, true), "Fit width", [true, true, false, true]),
        (at(Some(100), true, true), "100%", [true, true, true, false]),
        (at(Some(50), false, true), "50%", [false, true, true, true]),
        (at(Some(300), true, false), "300%", [true, false, true, true]),
    ];
    for (zoom, size, offered) in cases {
        let props = shown(zoom, false);
        let rt = runtime(view(&props), Locale::EnUs);
        assert_eq!(a11y(&rt, "workspace/preview-size").label(), Some(size));
        assert!(!has(&rt, "workspace/preview-laying-out"));
        for ((key, command, step), offered) in COMMANDS.into_iter().zip(offered) {
            assert_eq!(a11y(&rt, key).is_disabled(), !offered, "{size} {key}");
            let taken = intent_action(&props, UiIntent::Command(command));
            assert_eq!(taken, offered.then_some(FeatureAction::Zoom(step)), "{size} {key}");
        }
    }
    let rt = runtime(view(&shown(at(None, true, true), true)), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/preview-laying-out").label(), Some("Loading…"));

    // Text has no size of its own, and neither has a document behind the lines that are typed.
    let editing = ViewProps { draft: Some(DraftView::default()), ..shown(at(None, true, true), false) };
    for props in [page(), editing] {
        assert!(!has(&runtime(view(&props), Locale::EnUs), "workspace/preview-zoom"));
        for (_, command, _) in COMMANDS {
            assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{command}");
        }
    }
}

#[test]
fn the_list_of_files_has_them_all_or_the_documents_the_chat_wrote() {
    let listed =
        |produced| ViewProps { tab: WorkspaceTab::Files, files_shown: FilesShown::Produced, produced, ..page() };
    let choose = |listbox, index| UiIntent::Choose { listbox, index };
    let all = ViewProps { tab: WorkspaceTab::Files, ..page() };
    for (index, shown) in FilesShown::ALL.into_iter().enumerate() {
        let taken = intent_action(&all, choose(FILES_SHOWN_KEY, index));
        assert_eq!(taken, Some(FeatureAction::ShowFiles(shown)));
    }
    assert_eq!(intent_action(&all, choose(PRODUCED_KEY, 0)), None);

    let file = |path: &str| ProducedFileView { path: path.to_owned(), label: format!("{path} · Checked") };
    let files = listed(ProducedState::Files(vec![file("out/plan.docx"), file("notes.md")]));
    let rt = runtime(view(&files), Locale::EnUs);
    assert_eq!(a11y(&rt, PRODUCED_KEY).label(), Some("Files written on this Mac"));
    assert!(!has(&rt, FILES_KEY));
    let opened = |index| intent_action(&files, choose(PRODUCED_KEY, index));
    assert_eq!(opened(1), Some(FeatureAction::OpenFile { path: String::from("notes.md") }));
    assert_eq!((opened(2), intent_action(&files, choose(FILES_KEY, 0))), (None, None));

    let states = [
        (ProducedState::Reading, "Loading…", false),
        (ProducedState::Files(Vec::new()), "This chat hasn’t written any files yet", false),
        (ProducedState::Failed, "Couldn’t read the files this chat wrote", true),
    ];
    for (state, says, reads_again) in states {
        let props = listed(state);
        let page = view(&props);
        assert_eq!(page.validate(), Ok(()));
        assert_eq!(a11y(&runtime(page, Locale::EnUs), "workspace/produced-state").label(), Some(says));
        let taken = intent_action(&props, UiIntent::Command(PRODUCED_READ_COMMAND));
        assert_eq!(taken, reads_again.then_some(FeatureAction::ReadProduced), "{says}");
    }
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
        ..page()
    };
    let drawn = || PictureView::Drawn { width: 1, height: 1, rgba: [1, 2, 3, 255].into() };
    // With and without a file, which another program could open, too.
    for (props, copies, opens) in [
        (shown(drawn(), Some("a.png")), true, true),
        (shown(drawn(), None), true, false),
        (shown(PictureView::Unreadable, Some("a.png")), false, true),
        (shown(PictureView::Decoding, None), false, false),
        (page(), false, true),
    ] {
        let page = view(&props);
        assert_eq!(page.find("workspace/image-copy").is_some(), copies);
        assert_eq!(page.find("workspace/file-open-with").is_some(), opens);
        let taken = intent_action(&props, UiIntent::Command(COPY_IMAGE_COMMAND));
        assert_eq!(taken, copies.then_some(FeatureAction::CopyImage));
        if let Some(Node::RasterImage { open, .. }) = page.find(PICTURE_KEY) {
            assert_eq!(*open, opens.then_some(OPEN_WITH_COMMAND));
        }
    }
}

#[test]
fn intents_only_apply_to_the_state_shown() {
    let props = page();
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
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TABS_KEY, index: 3 }), None);
    let changes = ViewProps { tab: WorkspaceTab::Changes, ..props.clone() };
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: FILES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: CHANGES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: CHANGES_KEY, index: 6 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FILES_KEY, index: 3 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TERMINALS_KEY, index: 2 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: HUNKS_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None);
}

#[test]
fn a_typed_path_opens_a_folder_and_an_open_one_can_be_closed() {
    let nothing_typed = ViewProps::for_directory(None);
    let mut rt = runtime(view(&nothing_typed), Locale::ZhCn);
    assert!(has(&rt, FOLDER_INPUT_KEY) && !has(&rt, "workspace/close"));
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
    let mut rt = runtime(view(&open), Locale::ZhCn);
    assert!(!has(&rt, "workspace/open-folder"));
    assert_eq!(intent_action(&open, UiIntent::Command(OPEN_FOLDER_COMMAND)), None);
    let intent = press(&mut rt, "workspace/close").unwrap();
    assert_eq!(intent_action(&open, intent), Some(FeatureAction::CloseWorkspace));
}

#[test]
fn an_open_folder_can_be_left_for_another_one_that_is_typed() {
    let open = ViewProps { typed: String::from("ls"), ..page() };
    let mut rt = runtime(view(&open), Locale::ZhCn);
    assert_eq!(a11y(&rt, "workspace/switch").label(), Some("切换文件夹"));
    let intent = press(&mut rt, "workspace/switch").unwrap();
    assert_eq!(intent_action(&open, intent), Some(FeatureAction::SwitchDirectory));

    let choosing = ViewProps { switching: true, typed: String::from(" /Users/a/other "), ..page() };
    let mut rt = runtime(view(&choosing), Locale::ZhCn);
    assert!(a11y(&rt, "workspace/switch").is_disabled());
    assert_eq!(intent_action(&choosing, UiIntent::Command(SWITCH_FOLDER_COMMAND)), None);
    let intent = press(&mut rt, "workspace/open-project").unwrap();
    assert_eq!(intent_action(&choosing, intent), Some(FeatureAction::ChooseDirectory));
    assert!(has(&rt, "workspace/directory") && has(&rt, FILES_KEY), "the open folder stays until the other is found");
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
        ..page()
    };
    let path = || String::from("a.bin");
    let buttons = [
        ("workspace/file-save-copy", "保存到…", FeatureAction::SaveCopy { path: path() }),
        ("workspace/file-open-with", "用默认应用打开", FeatureAction::OpenWith { path: path() }),
        ("workspace/file-quick-look", "快速查看", FeatureAction::QuickLook { path: path() }),
        ("workspace/file-reveal", "在访达中显示", FeatureAction::RevealFile { path: path() }),
    ];
    use PreviewPaneState::{Empty, Failed, Gone, IntegrityMismatch, NotAuthorised, TooLarge, Unsupported};
    for state in [Unsupported, TooLarge, Failed] {
        let props = shown(state);
        let mut rt = runtime(view(&props), Locale::ZhCn);
        for (key, label, action) in &buttons {
            assert_eq!(a11y(&rt, key).label(), Some(*label));
            let intent = press(&mut rt, key).unwrap();
            assert_eq!(intent_action(&props, intent).as_ref(), Some(action));
        }
    }
    let elsewhere = ViewProps { has_finder: false, ..shown(Unsupported) };
    let rt = runtime(view(&elsewhere), Locale::ZhCn);
    assert_eq!(a11y(&rt, "workspace/file-reveal").label(), Some("打开所在目录"));
    for state in [Empty, Gone, NotAuthorised, IntegrityMismatch] {
        let props = shown(state);
        assert!(!has(&runtime(view(&props), Locale::ZhCn), "workspace/file-actions"), "{:?}", props.preview.state);
        for command in [OPEN_WITH_COMMAND, REVEAL_FILE_COMMAND, SAVE_COPY_COMMAND] {
            assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{:?}", props.preview.state);
        }
    }
}

#[test]
fn the_previewed_file_is_edited_line_by_line_and_saved_or_given_up() {
    let shown = ViewProps { editable: true, ..page() };
    let mut rt = runtime(view(&shown), Locale::ZhCn);
    assert!(has(&rt, "workspace/preview-text") && !has(&rt, DRAFT_KEY));
    let intent = press(&mut rt, "workspace/file-edit").unwrap();
    assert_eq!(intent_action(&shown, intent), Some(FeatureAction::EditFile));

    let line = |index: usize, text: &str| (index, text.to_owned());
    let draft = DraftView {
        path: String::from("src/main.rs"),
        lines: vec![line(2, "two"), line(3, "3")],
        line_count: 9,
        selected: Some(3),
        changed: true,
        saving: false,
        problem: None,
        diff: vec![
            DiffLineView { kind: DiffLineKind::Removed, text: String::from("three") },
            DiffLineView { kind: DiffLineKind::Added, text: String::from("3") },
        ],
    };
    let edited = ViewProps { typed: String::from("3"), draft: Some(draft.clone()), ..shown };
    let mut rt = runtime(view(&edited), Locale::ZhCn);
    assert!(!has(&rt, "workspace/preview-text") && !has(&rt, "workspace/file-edit"));
    assert_eq!(a11y(&rt, FOLDER_INPUT_KEY).label(), Some("编辑文件"));
    let code = rt.elements().into_iter().find(|info| info.key.as_deref() == Some("workspace/draft-diff"));
    assert_eq!(code.unwrap().text.as_deref(), Some("-three\n+3"));

    let expected = [
        ("… −2", FeatureAction::ListLines { from: 0 }),
        ("3  two", FeatureAction::EditLine { index: 2 }),
        ("4  3", FeatureAction::EditLine { index: 3 }),
        ("    ＋ ↵", FeatureAction::InsertLine),
        ("    － ↵", FeatureAction::RemoveLine),
        ("… +5", FeatureAction::ListLines { from: 4 }),
    ];
    let choices = expected.clone().map(|(label, _)| Choice::text(DRAFT_OPTION_KEY, label.to_owned(), false, true));
    for (index, (label, action)) in expected.into_iter().enumerate() {
        assert_eq!(a11y(&rt, &option_key(&choices, index)).label(), Some(label));
        let intent = press(&mut rt, &option_key(&choices, index)).unwrap();
        assert_eq!(intent_action(&edited, intent), Some(action));
    }
    let intent = press(&mut rt, "workspace/file-save").unwrap();
    assert_eq!(intent_action(&edited, intent), Some(FeatureAction::SaveFile));
    let intent = press(&mut rt, "workspace/file-discard").unwrap();
    assert_eq!(intent_action(&edited, intent), Some(FeatureAction::DiscardFile));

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
    assert_eq!(intent_action(&away, UiIntent::Command(EDIT_FILE_COMMAND)), Some(FeatureAction::EditFile));
}

#[test]
fn an_edit_that_is_not_in_its_file_says_why_and_offers_the_one_way_out() {
    use DraftStep::{LookUp, Overwrite, Recreate, Save};
    for (step, key, label, discard, action) in [
        (Save, "workspace/file-save", "保存文件", "放弃修改", FeatureAction::SaveFile),
        (LookUp, "workspace/file-save", "核对保存结果", "放弃修改", FeatureAction::SaveFile),
        (Overwrite, "workspace/file-overwrite", "覆盖保存", "使用磁盘版本", FeatureAction::OverwriteFile),
        (Recreate, "workspace/file-overwrite", "重新创建", "放弃修改", FeatureAction::OverwriteFile),
    ] {
        let problem = Some(DraftProblemView { message: Message::WorkspaceDiskFull, step });
        // What is typed may say what the disk does by now: the way out is there all the same.
        let draft = DraftView { lines: vec![(0, String::new())], line_count: 1, problem, ..DraftView::default() };
        let props = ViewProps { draft: Some(draft.clone()), ..page() };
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

/// No save is offered where every one would be refused again, and nothing else asks for one.
#[test]
fn an_edit_of_a_file_that_takes_none_offers_to_give_it_up_or_to_go_elsewhere() {
    let problem = DraftProblemView { message: Message::WorkspaceFileOutside, step: DraftStep::Elsewhere };
    let draft = DraftView { changed: true, line_count: 1, problem: Some(problem), ..DraftView::default() };
    let props = ViewProps { draft: Some(draft), ..page() };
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
    assert_eq!(intent_action(&props, discard), Some(FeatureAction::DiscardFile));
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
    let props = ViewProps { terminal: Some(pane("$ make")), ..page() };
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
    let mut props = ViewProps { terminal: Some(pane("bye")), ..page() };
    assert!(!has(&runtime(view(&props), Locale::ZhCn), "workspace/terminal-ended"));
    (props.terminals[0].running, props.terminals[0].ended) = (false, true);
    let rt = runtime(view(&props), Locale::ZhCn);
    let tabs = ["zsh ○", "cargo test"].map(|title| Choice::text(TERMINAL_OPTION_KEY, title.to_owned(), false, true));
    assert_eq!(a11y(&rt, &option_key(&tabs, 0)).label(), Some("zsh ○"));
    assert!(has(&rt, "workspace/terminal-ended") && has(&rt, TERMINAL_SCREEN_KEY));
    assert!(foot(&rt).unwrap().starts_with("空闲 · zsh"), "{:?}", foot(&rt));
    assert_eq!(
        intent_action(&props, UiIntent::Command(CLOSE_TERMINAL_COMMAND)),
        Some(FeatureAction::CloseTerminal { lease: lease(7) })
    );
}

#[test]
fn a_folder_without_a_terminal_says_how_to_get_one() {
    let props = ViewProps { terminals: Vec::new(), selected_terminal: None, ..page() };
    let mut rt = runtime(view(&props), Locale::ZhCn);
    assert!(has(&rt, "workspace/terminal-none") && !has(&rt, "workspace/terminal-close"));
    let intent = press(&mut rt, "workspace/terminal-new").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::NewTerminal));
}

#[test]
fn the_row_that_counts_unlisted_entries_lists_the_next_batch_while_there_is_one() {
    let mut props = page();
    let omitted = |path: &str, name: &str, more| FileTreeItemView {
        name: name.to_owned(),
        ..item(path, 1, FileNodeKind::Omitted { more })
    };
    let rows = [omitted("src/", "… +12", true), omitted("", "… +7", true), omitted("docs/", "… +1", false)];
    props.files.extend(rows);
    let choices: Vec<Choice> =
        props.files.iter().map(|row| Choice::text(FILE_OPTION_KEY, file_label(row), false, true)).collect();
    let mut rt = runtime(view(&props), Locale::ZhCn);
    for (index, label, folder) in [(3, "  … +12", "src"), (4, "  … +7", "")] {
        let row = a11y(&rt, &option_key(&choices, index));
        assert_eq!((row.label(), row.is_disabled()), (Some(label), false));
        let intent = press(&mut rt, &option_key(&choices, index)).unwrap();
        let more = FeatureAction::LoadMoreFiles { folder: folder.to_owned() };
        assert_eq!(intent_action(&props, intent), Some(more));
    }
    // What no listing can name offers nothing.
    assert!(a11y(&rt, &option_key(&choices, 5)).is_disabled());
    assert_eq!(press(&mut rt, &option_key(&choices, 5)), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FILES_KEY, index: 5 }), None);
}

fn turn(state: TurnState) -> ViewProps {
    ViewProps { tab: WorkspaceTab::Turn, turn: state, ..page() }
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
    let path: Arc<str> = Arc::from("src/main.rs");
    let (rows, places): (Vec<_>, Vec<_>) =
        rows.into_iter().map(|(row, segment)| (row, TurnPlace { path: Arc::clone(&path), segment })).unzip();
    let summary = String::from("2");
    TurnState::Changed(TurnChangesView {
        summary,
        split,
        can_split,
        all_open: false,
        rows: rows.into(),
        places: places.into(),
    })
}

#[test]
fn the_changes_of_a_turn_say_what_they_are_and_every_part_of_them_does_one_thing() {
    let says = |state: TurnState, key: &str| {
        let page = view(&turn(state));
        page.validate().unwrap();
        for locale in [Locale::ZhCn, Locale::EnUs] {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&page), Vec::<&str>::new());
        }
        match page.find(key) {
            Some(Node::Notice { message, .. } | Node::Alert { message, .. } | Node::Button { message, .. }) => {
                Some(*message)
            }
            _ => None,
        }
    };
    let state = "workspace/turn-state";
    assert_eq!(says(TurnState::Reading, state), Some(Message::CommonLoading.key()));
    assert_eq!(says(TurnState::NoRepository, state), Some(Message::WorkspaceTurnNoRepository.key()));
    assert_eq!(says(TurnState::Clean, "workspace/turn-next"), Some(Message::WorkspaceTurnCleanNext.key()));
    assert_eq!(says(TurnState::Failed, state), Some(Message::WorkspaceTurnFailed.key()));
    assert_eq!(says(changed(false, true), "workspace/turn-all"), Some(Message::WorkspaceTurnExpandAll.key()));

    let asked = |state: TurnState, key: &str| {
        let props = turn(state);
        let mut rt = runtime(view(&props), Locale::ZhCn);
        let action = press(&mut rt, key).and_then(|intent| intent_action(&props, intent));
        match action {
            Some(FeatureAction::Review(action)) => Some(action),
            Some(FeatureAction::OpenFile { path }) => Some(TurnAction::ShowFile { path: Arc::from(path) }),
            None => None,
            other => panic!("{other:?}"),
        }
    };
    let path: Arc<str> = Arc::from("src/main.rs");
    let row = |row, press| diff_part_key(TURN_KEY, row, press);
    let shown = || changed(false, true);
    assert_eq!(asked(TurnState::Failed, "workspace/turn-read"), Some(TurnAction::Read));
    assert_eq!(asked(shown(), "workspace/turn-all"), Some(TurnAction::ToggleAll));
    assert_eq!(asked(shown(), "workspace/turn-split"), Some(TurnAction::Split(true)));
    assert_eq!(asked(changed(true, true), "workspace/turn-unified"), Some(TurnAction::Split(false)));
    assert_eq!(asked(changed(false, false), "workspace/turn-split"), None, "there is no room");
    let toggle = TurnAction::ToggleFile { path: Arc::clone(&path) };
    assert_eq!(asked(shown(), &row(0, DiffPress::Open)), Some(toggle));
    let whole = TurnAction::ShowFile { path: Arc::clone(&path) };
    assert_eq!(asked(shown(), &row(0, DiffPress::Whole)), Some(whole));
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

#[test]
fn a_file_the_turn_changed_says_so_in_the_list_and_leads_to_its_lines() {
    let mut props = page();
    props.files[1].change = Some(String::from("修改"));
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let row = option_key(
        match view(&props).find(FILES_KEY) {
            Some(Node::Listbox { choices, .. }) => choices.clone(),
            other => panic!("{other:?}"),
        }
        .as_slice(),
        1,
    );
    assert_eq!(a11y(&rt, &row).label(), Some("  main.rs ● · 修改"));
    let action = press(&mut rt, &row).and_then(|intent| intent_action(&props, intent));
    let path = Arc::from("src/main.rs");
    assert_eq!(action, Some(FeatureAction::Review(TurnAction::ShowFile { path })));
}
