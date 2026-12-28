use codepuppy_ui::host::{Cx, El, Env, Runtime};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, render_node};

use super::*;

fn allowed(action: &str, resource: &str, is_everywhere: bool) -> AllowedRule {
    AllowedRule {
        rule: SavedRuleView { action: action.to_owned(), resource: resource.to_owned(), is_everywhere },
        kind: Message::SettingsAllowedCommand,
        content: resource.to_owned(),
        scope: Message::SettingsScopeEverywhere.into(),
        added: Moment { words: "2026/12/24".to_owned(), millis: 1 },
        is_going: false,
    }
}

fn is_whole(node: Node) -> Node {
    assert_eq!(node.validate(), Ok(()));
    node
}

#[test]
fn each_rule_is_taken_back_from_where_it_holds() {
    let mut view = AllowedView {
        rules: vec![allowed("shell", "git *", false), allowed("shell", "git *", true)],
        ..AllowedView::default()
    };
    assert_eq!([0, 1].map(|at| rule_at(&view, at).unwrap().is_everywhere), [false, true]);
    assert_eq!(rule_at(&view, 2), None);
    view.rules[1].is_going = true;
    assert_eq!(rule_at(&view, 1), None, "it is on its way");
    let page = is_whole(rules(&view));
    assert!(page.find("settings/allowed-remove#0").is_some() && page.find("settings/allowed-failed").is_none());
    view.failed = Some((view.rules[0].rule.clone(), Message::AppDataNoPermission));
    let page = is_whole(rules(&view));
    let retry = page.component::<Button>("settings/allowed-failed:retry").unwrap();
    assert_eq!(retry.press, Some(UiIntent::Choose { listbox: ALLOWED, index: 0 }));
    view.rules.clear();
    let page = is_whole(rules(&view));
    assert!(page.find("settings/allowed-failed").is_some(), "the reason stays");
    assert!(page.find("settings/allowed-failed:retry").is_none(), "nothing is there to be taken back");
}

#[test]
fn a_folder_that_is_taken_back_is_said_to_close_with_the_next_turn() {
    let of = |rules: Vec<AllowedRule>| {
        let page = is_whole(super::rules(&AllowedView { rules, ..AllowedView::default() }));
        page.component::<DataTable>("settings/allowed").unwrap().footer.clone()
    };
    assert_eq!(of(vec![allowed("shell", "git *", false)]), None, "anything else counts from the next call on");
    let folder = allowed("external_directory", "/a/*", false);
    assert_eq!(of(vec![folder]), Some(Message::SettingsFolderRuleHint.into()));
    let page = is_whole(super::rules(&AllowedView { has_folder_taken_back: true, ..AllowedView::default() }));
    assert_eq!(
        page.component::<DataTable>("settings/allowed").unwrap().footer.clone(),
        Some(Message::SettingsFolderRuleHint.into()),
        "hint stays after removing the last folder rule while the running engine still has it open"
    );
}

#[test]
fn a_site_says_how_long_it_is_allowed_and_is_taken_back() {
    let site = |id: &str, term| SiteRow {
        id: id.to_owned(),
        site: format!("{id}.test"),
        is_domain: term == SiteTerm::Always,
        term,
        allowed: Moment::default(),
        is_going: false,
    };
    let mut view = SitesView {
        sites: vec![site("a", SiteTerm::Always), site("b", SiteTerm::ThisRun)],
        failed: Some("b".to_owned()),
        is_unsaved: true,
        ..SitesView::default()
    };
    let page = is_whole(sites(&view));
    let term = |at| page.component::<Badge>(&format!("settings/site-term#{at}")).unwrap().label.clone();
    assert_eq!([term(0), term(1)], [Message::SettingsNetworkAlways, Message::SettingsNetworkThisRun].map(Into::into));
    let below = page.component::<Text>("settings/site-below#0").unwrap();
    assert_eq!(below.words, Message::SettingsNetworkSubdomains.into(), "with the names below it");
    assert!(page.find("settings/site-below#1").is_none(), "one place, and no more");
    let retry = page.component::<Button>("settings/sites-failed:retry").unwrap();
    assert_eq!(retry.press, Some(UiIntent::Command(RETRY_SITE)), "it may have gone from the list");
    assert!(page.find("settings/sites-unsaved").is_some() && page.find("settings/passes").is_none());
    assert_eq!([site_at(&view, 0), site_at(&view, 1), site_at(&view, 2)], [Some("a"), Some("b"), None]);
    let seen = Moment::default();
    view.passes = vec![PassRow { site: "c.test:443".to_owned(), count: 2, first: seen.clone(), last: seen }];
    assert!(is_whole(sites(&view)).find("settings/passes").is_some());
}

struct TableWindow {
    node: Node,
    locale: Locale,
    font_size: u32,
    intents: Vec<UiIntent>,
}

fn table_view(window: &TableWindow, cx: &mut Cx<TableWindow>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), window.font_size);
    let catalog = I18nCatalog::new(window.locale);
    theme.dress(cx);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut TableWindow, intent| {
        w.intents.push(intent);
    })
}

#[test]
fn every_remove_button_lies_inside_578_with_a_long_folder_or_site_and_keeps_the_whole_text() {
    let folder = "/Users/Shared/cp-t05-very-long-workspace-folder-path/projects/outside/opened/deeply/nested/directory";
    let project = "cp-t05-75553-2-t22-project-with-a-long-folder-name";
    let allowed_view = AllowedView {
        rules: vec![
            AllowedRule {
                rule: SavedRuleView {
                    action: FOLDER_RULE.to_owned(),
                    resource: format!("{folder}/*"),
                    is_everywhere: false,
                },
                kind: Message::SettingsAllowedFolder,
                content: folder.to_owned(),
                scope: ChoiceLabel::from(project.to_owned()),
                added: Moment { words: "2026/12/26".to_owned(), millis: 2 },
                is_going: false,
            },
            allowed("shell", "cargo test --workspace --locked --offline -- --nocapture", true),
        ],
        ..AllowedView::default()
    };
    let when = Moment { words: "2026/12/26 23:45:12".to_owned(), millis: 3 };
    let sites_view = SitesView {
        sites: vec![
            SiteRow {
                id: "domain:very-long-subdomain-and-gateway-host.internal.corporate.example.com".to_owned(),
                site: "very-long-subdomain-and-gateway-host.internal.corporate.example.com".to_owned(),
                is_domain: true,
                term: SiteTerm::Always,
                allowed: when.clone(),
                is_going: false,
            },
            SiteRow {
                id: "run:7".to_owned(),
                site: "artifacts-mirror-cdn-us-west-2.storage.googleapis.example.com:8443".to_owned(),
                is_domain: false,
                term: SiteTerm::ThisRun,
                allowed: when.clone(),
                is_going: false,
            },
        ],
        passes: vec![PassRow {
            site: "packages-registry-mirror-cdn-edge.internal.corporate.example.com:443".to_owned(),
            count: 12,
            first: when.clone(),
            last: when,
        }],
        ..SitesView::default()
    };
    let sizes = [
        *codepuppy_ui::theme::FONT_SIZE_RANGE.start(),
        codepuppy_ui::theme::DEFAULT_FONT_SIZE,
        17,
        23,
        *codepuppy_ui::theme::FONT_SIZE_RANGE.end(),
    ];
    for locale in Locale::ALL {
        for font_size in sizes {
            let node = codepuppy_ui::components::Stack::column("test/settings")
                .gap(16)
                .children(nodes![rules(&allowed_view), sites(&sites_view)])
                .into();
            let window = TableWindow { node, locale, font_size, intents: Vec::new() };
            let mut rt = Runtime::new(window, table_view, (578.0, 4800.0), Env::new(false, 2.0));
            rt.frame(1.0 / 60.0);
            rt.settle_all();
            rt.frame(0.0);

            let rect = |rt: &Runtime<TableWindow>, key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|info| info.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("{locale:?}@{font_size}: {key} not drawn"))
                    .rect
            };
            for (table_key, button_list, count) in
                [("settings/allowed", ALLOWED, 2usize), ("settings/sites", SITES, 2usize)]
            {
                let [table_x, _, table_w, _] = rect(&rt, table_key);
                assert!(table_w <= 578.5, "{locale:?}@{font_size}: {table_key} wider than 578: {table_w}");
                for at in 0..count {
                    let button_key = format!("{button_list}#{at}");
                    let [bx, by, bw, bh] = rect(&rt, &button_key);
                    assert!(
                        bx >= table_x - 0.5 && bx + bw <= table_x + table_w + 0.5,
                        "{locale:?}@{font_size}: {button_key} at {bx} + {bw} lies outside {table_key} ({table_x} + {table_w})"
                    );
                    if font_size <= 17 {
                        let [_, _, _, row_h] = rect(&rt, &format!("{table_key}#{at}"));
                        assert!(row_h < 48.0, "{locale:?}@{font_size}: {table_key}#{at} wrapped to {row_h}");
                    }
                    let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
                    rt.pointer_move(cx, cy);
                    rt.pointer_down(cx, cy);
                    rt.pointer_up(cx, cy);
                    rt.frame(1.0 / 60.0);
                    assert_eq!(
                        rt.state.intents.last(),
                        Some(&UiIntent::Choose { listbox: button_list, index: at }),
                        "{locale:?}@{font_size}: {button_key} could not be pressed"
                    );
                }
            }
            let [px, _, pw, _] = rect(&rt, "settings/passes");
            assert!(pw <= 578.5, "{locale:?}@{font_size}: settings/passes wider than 578: {pw}");
            for col in 0..4 {
                let [lx, _, lw, _] = rect(&rt, &format!("settings/passes#0:cell{col}"));
                assert!(
                    lx >= px - 0.5 && lx + lw <= px + pw + 0.5,
                    "{locale:?}@{font_size}: settings/passes column {col} at {lx} + {lw} lies outside {px} + {pw}"
                );
            }

            let [fx, fy, fw, fh] = rect(&rt, "settings/allowed-content#0");
            rt.pointer_move(fx + fw.min(40.0) / 2.0, fy + fh / 2.0);
            for _ in 0..90 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(
                rt.help_tooltip().map(|(words, _)| words),
                Some(folder),
                "{locale:?}@{font_size}: full folder stays in tooltip"
            );
        }
    }
}
