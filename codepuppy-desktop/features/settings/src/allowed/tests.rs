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
