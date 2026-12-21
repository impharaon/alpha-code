//! Workspace page states rendered headlessly, their accessibility tree and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{CanonicalDirectory, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};
use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, Env, Runtime};
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, UiIntent, action_list_key, option_key, render_node,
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
    FileTreeItemView { path: path.to_owned(), name, depth, kind, dirty: false, protected: false }
}

fn page() -> WorkspacePageProps {
    let mut main = item("src/main.rs", 1, FileNodeKind::File);
    main.dirty = true;
    main.protected = true;
    WorkspacePageProps {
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
            TerminalTabView { lease: lease(7), title: String::from("zsh"), running: true },
            TerminalTabView { lease: lease(8), title: String::from("cargo test"), running: true },
        ],
        selected_terminal: Some(LeaseId::new(7)),
        preview: PreviewPaneView {
            can_back: true,
            can_forward: false,
            state: PreviewPaneState::Ready {
                format: PreviewFormat::Code,
                integrity: Some(IntegrityBadge::Verified),
                body: PreviewBodyView::Text { text: String::from("fn main() {}") },
            },
        },
        ..WorkspacePageProps::for_directory(Some(directory()))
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
            body: PreviewBodyView::Canvas,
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
        PreviewPaneState::Failed,
    ]
}

#[test]
fn the_shell_header_resolves_in_both_locales() {
    for directory in [None, Some(directory())] {
        let tree = view(&ViewProps { directory: directory.clone() });
        assert_eq!(tree.validate(), Ok(()));
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{directory:?} {locale:?}");
        }
    }
    let open = view(&ViewProps { directory: Some(directory()) });
    assert!(open.find("workspace/directory").is_some() && open.find("workspace/choose").is_none());
}

#[test]
fn every_page_state_validates_and_misses_only_the_declared_pending_copy() {
    let mut seen_missing = std::collections::BTreeSet::new();
    for tab in WorkspaceTab::ALL {
        for state in preview_states() {
            for directory in [None, Some(directory())] {
                let props = WorkspacePageProps {
                    tab,
                    directory: directory.clone(),
                    preview: PreviewPaneView { state: state.clone(), ..PreviewPaneView::default() },
                    ..page()
                };
                let tree = view_page(&props);
                assert_eq!(tree.validate(), Ok(()), "{tab:?} {state:?}");
                for locale in Locale::ALL {
                    for key in I18nCatalog::new(locale).missing_keys(&tree) {
                        assert!(pending::ALL.contains(&key), "{key} is missing but not declared pending");
                        seen_missing.insert(key);
                    }
                }
            }
        }
    }
    let declared: std::collections::BTreeSet<&str> = pending::ALL.iter().copied().collect();
    let unused: Vec<&&str> = declared.iter().filter(|key| !seen_missing.contains(**key)).collect();
    // Every pending key except auto-save states other than the page's own is drawn by some state.
    assert!(
        unused.iter().all(|key| key.starts_with("workspace.auto-save.")),
        "declared pending copy no state draws: {unused:?}"
    );
}

#[test]
fn pending_copy_is_not_in_the_catalog_yet() {
    // Ratchet: once the design-system catalog translates a key, it leaves `pending::ALL`.
    for key in pending::ALL {
        for locale in Locale::ALL {
            assert_eq!(
                I18nCatalog::new(locale).resolve_str(key),
                None,
                "{key} is translated now; drop it from pending"
            );
        }
    }
}

#[test]
fn the_file_tree_lists_rows_and_opens_or_toggles_them() {
    let props = page();
    let mut rt = runtime(view_page(&props), Locale::ZhCn);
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
    let props = WorkspacePageProps { tab: WorkspaceTab::Changes, ..page() };
    let mut rt = runtime(view_page(&props), Locale::ZhCn);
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
    let unselected = view_page(&WorkspacePageProps { selected_change: None, ..props });
    assert!(unselected.find(HUNKS_KEY).is_none());
}

#[test]
fn switching_tabs_keeps_every_terminal_lease() {
    let props = page();
    let mut rt = runtime(view_page(&props), Locale::ZhCn);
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
    let switched = WorkspacePageProps { tab: WorkspaceTab::Changes, ..props.clone() };
    let rt_switched = runtime(view_page(&switched), Locale::ZhCn);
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
    let nothing_selected = WorkspacePageProps { selected_terminal: None, ..props };
    assert_eq!(intent_action(&nothing_selected, UiIntent::Command(CLOSE_TERMINAL_COMMAND)), None);
    let rt = runtime(view_page(&nothing_selected), Locale::ZhCn);
    assert!(a11y(&rt, "workspace/terminal-close").is_disabled());
}

#[test]
fn an_authorised_preview_shows_its_text_format_and_history() {
    let props = page();
    let mut rt = runtime(view_page(&props), Locale::ZhCn);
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
    assert!(shows_secret(&runtime(view_page(&props), Locale::ZhCn)));

    for (state, label) in [
        (PreviewPaneState::NotAuthorised, None),
        (PreviewPaneState::IntegrityMismatch, Some("文件内容与记录不一致，没有显示预览")),
    ] {
        props.preview.state = state.clone();
        let rt = runtime(view_page(&props), Locale::ZhCn);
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

#[test]
fn loading_shows_progress_and_web_previews_reserve_the_native_surface() {
    let loading = WorkspacePageProps {
        preview: PreviewPaneView {
            state: PreviewPaneState::Loading {
                format: Some(PreviewFormat::Office(OfficeKindView::Pptx)),
                percent: Some(45),
            },
            ..PreviewPaneView::default()
        },
        ..page()
    };
    let rt = runtime(view_page(&loading), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/preview-loading").label(), Some("Loading…"));
    assert_eq!(a11y(&rt, "workspace/preview-progress").label(), Some("45%"));
    assert_eq!(a11y(&rt, "workspace/preview-format").label(), Some("PPTX"));

    let mcp = WorkspacePageProps {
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
    let rt = runtime(view_page(&mcp), Locale::EnUs);
    assert!(rt.find(PREVIEW_SURFACE_KEY).is_some(), "the surface region is laid out for the native view");
    assert_eq!(a11y(&rt, "workspace/preview-format").label(), Some("MCP"));
    assert!(!has(&rt, "workspace/preview-integrity"), "a live view claims no verification");

    let empty = WorkspacePageProps::for_directory(None);
    let rt = runtime(view_page(&empty), Locale::EnUs);
    assert_eq!(a11y(&rt, "workspace/preview-empty").label(), Some("Choose a file to preview it here"));
    assert_eq!(a11y(&rt, "workspace/choose").label(), Some("Choose a folder"));
    assert!(!has(&rt, TABS_KEY) && !has(&rt, "workspace/terminal-strip"));
}

#[test]
fn intents_only_apply_to_the_state_shown() {
    let props = page();
    let closed = WorkspacePageProps::for_directory(None);
    assert_eq!(intent_action(&closed, UiIntent::Command("workspace.choose")), Some(FeatureAction::ChooseDirectory));
    assert_eq!(intent_action(&props, UiIntent::Command("workspace.choose")), None);
    assert_eq!(intent_action(&closed, UiIntent::Command(NEW_TERMINAL_COMMAND)), None);
    assert_eq!(intent_action(&closed, UiIntent::Choose { listbox: TABS_KEY, index: 1 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TABS_KEY, index: 2 }), None);
    let changes = WorkspacePageProps { tab: WorkspaceTab::Changes, ..props.clone() };
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: FILES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: CHANGES_KEY, index: 0 }), None);
    assert_eq!(intent_action(&changes, UiIntent::Choose { listbox: CHANGES_KEY, index: 6 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FILES_KEY, index: 3 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: TERMINALS_KEY, index: 2 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: HUNKS_KEY, index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None);
}
