use super::*;

fn row(rule: &str) -> RuleRow {
    RuleRow {
        rule: rule.to_owned(),
        digest: Some(format!("{rule} as it is")),
        title: rule.to_owned().into(),
        label: rule.to_owned().into(),
        icon: None,
        badges: Vec::new(),
        why: None,
        is_locked: false,
        can_enable: true,
        is_changed: false,
        shown: ToolState::Ask,
        chosen: ToolChoice::Inherit,
        inherited: Message::SettingsToolsStateAsk.into(),
        saving: SaveStatus::Idle,
        failed: None,
        confirm: None,
    }
}

fn service(rule: &str, is_open: bool, tools: &[&str]) -> ServiceRules {
    let tools = tools.iter().map(|tool| row(tool)).collect();
    ServiceRules { row: row(rule), is_open, fold: rule.to_owned().into(), tools, details: vec![rule.to_owned()] }
}

/// The kind of the application's own tools and the kind of the connectors, whose first service is closed.
pub(crate) fn rules() -> ToolRules {
    let group = |rule, rules| RuleGroup {
        kind: Message::SettingsToolsClassMcp,
        is_billed: false,
        is_verified: false,
        count: 1,
        row: row(rule),
        rules,
    };
    let own = GroupRules::Tools { tools: vec![row("read"), row("shell")], details: vec!["read".to_owned()] };
    let connectors = GroupRules::Services(vec![service("shut", false, &["hidden"]), service("open", true, &["seen"])]);
    ToolRules { groups: vec![group("own", own), group("connectors", connectors)], ..ToolRules::default() }
}

pub(crate) fn view(rules: ToolRules) -> ToolsView {
    ToolsView { list: ToolList::Ready(rules), ..ToolsView::default() }
}

fn change(rules: &mut ToolRules, rule: &str, change: impl FnOnce(&mut RuleRow)) {
    let rows = rules.groups.iter_mut().flat_map(|group| {
        let (tools, services) = match &mut group.rules {
            GroupRules::Tools { tools, .. } => (tools.as_mut_slice(), Default::default()),
            GroupRules::Services(services) => (Default::default(), services.as_mut_slice()),
        };
        let services =
            services.iter_mut().flat_map(|service| std::iter::once(&mut service.row).chain(&mut service.tools));
        std::iter::once(&mut group.row).chain(tools).chain(services)
    });
    change(rows.into_iter().find(|row| row.rule == rule).unwrap());
}

fn page(view: &ToolsView) -> Node {
    let page = Stack::column("test/page").children(head(view).into_iter().chain(cards(view)).collect()).into();
    let page: Node = page;
    assert_eq!(page.validate(), Ok(()));
    page
}

/// The control whose name is `rule`, as it stands on the page of `view`.
fn control(view: &ToolsView, rule: &str) -> Option<(usize, Select)> {
    let page = page(view);
    let named = |at: &usize| page.component::<Select>(&format!("{RULE}#{at}"));
    (0..20).find_map(|at| {
        named(&at).filter(|select| select.label == rule.to_owned().into()).map(|select| (at, select.clone()))
    })
}

#[test]
fn every_choice_reaches_the_row_it_was_made_in() {
    let view = view(rules());
    for rule in ["own", "read", "shell", "connectors", "shut", "open", "seen"] {
        let (at, _) = control(&view, rule).unwrap_or_else(|| panic!("{rule} has no control"));
        for (index, choice) in ToolChoice::ALL.into_iter().enumerate() {
            let chosen = choose(&view, RULE, at * ToolChoice::ALL.len() + index);
            let digest = Some(format!("{rule} as it is"));
            assert_eq!(chosen, Some(ToolsAction::Choose { rule: rule.to_owned(), digest, choice }), "{rule}");
        }
    }
    assert!(control(&view, "hidden").is_none(), "its service is closed");
    let (at, _) = control(&view, "shut").unwrap();
    assert_eq!(choose(&view, FOLD, at), Some(ToolsAction::Fold { rule: "shut".to_owned() }));
    assert_eq!(choose(&view, RULE, 7 * ToolChoice::ALL.len()), None, "there is no such row");
}

#[test]
fn what_counts_is_on_the_control_and_the_users_own_choice_is_ticked_in_its_list() {
    let mut rules = rules();
    change(&mut rules, "read", |row| {
        (row.shown, row.chosen) = (ToolState::Disabled, ToolChoice::State(ToolState::Ask))
    });
    let view = view(rules);
    let (_, read) = control(&view, "read").unwrap();
    assert_eq!((read.display, read.chosen), (Some(Message::SettingsToolsStateDisabled.into()), Some(1)));
    let (_, shell) = control(&view, "shell").unwrap();
    assert_eq!((shell.display, shell.chosen), (Some(Message::SettingsToolsStateAsk.into()), Some(3)));
}

#[test]
fn a_row_that_is_locked_or_being_saved_takes_no_choice_and_one_that_cannot_be_checked_is_not_let_through() {
    let mut rules = rules();
    change(&mut rules, "read", |row| (row.is_locked, row.why) = (true, Some(Message::SettingsToolsReasonPlan.into())));
    change(&mut rules, "shell", |row| row.saving = SaveStatus::Saving);
    change(&mut rules, "seen", |row| row.can_enable = false);
    change(&mut rules, "open", |row| {
        (row.saving, row.failed) = (SaveStatus::Error, Some(Message::SettingsToolsNotSaved))
    });
    let view = view(rules);
    let of = |rule: &str, index| {
        let (at, select) = control(&view, rule).unwrap();
        (select.is_usable(), choose(&view, RULE, at * ToolChoice::ALL.len() + index).is_some())
    };
    assert_eq!([of("read", 1), of("shell", 1)], [(false, false); 2]);
    assert_eq!([of("seen", 0), of("seen", 1)], [(true, false), (true, true)]);
    // Only what was not saved is sent again.
    let retry = |rule| choose(&view, RETRY, control(&view, rule).unwrap().0);
    assert_eq!([retry("open"), retry("seen")], [Some(ToolsAction::Retry { rule: "open".to_owned() }), None]);
}

#[test]
fn what_changed_since_it_was_let_through_has_a_button_that_lets_it_through_as_it_is_now() {
    let mut rules = rules();
    change(&mut rules, "seen", |row| row.is_changed = true);
    let mut view = view(rules);
    let at = |view: &ToolsView| control(view, "seen").unwrap().0;
    let again = ToolsAction::LetThroughAgain { rule: "seen".to_owned(), digest: Some("seen as it is".to_owned()) };
    assert!(page(&view).find("settings/tool-reenable:seen").is_some());
    assert_eq!(choose(&view, REENABLE, at(&view)), Some(again));
    assert_eq!(choose(&view, REENABLE, 0), None);
    let ToolList::Ready(rules) = &mut view.list else { unreachable!() };
    change(rules, "seen", |row| row.can_enable = false);
    assert_eq!(choose(&view, REENABLE, at(&view)), None, "nobody can say what it is");
}

#[test]
fn a_whole_kind_is_let_through_only_after_it_was_asked() {
    let quiet = view(rules());
    assert_eq!([CONFIRM, CANCEL].map(|id| command(&quiet, id)), [None, None]);
    let mut rules = rules();
    let words = [Message::SettingsToolsConfirmClass, Message::SettingsToolsConfirmClassDetail];
    change(&mut rules, "connectors", |row| row.confirm = Some(words));
    let view = view(rules);
    assert!(page(&view).find("settings/tool-confirm").is_some());
    assert_eq!(
        [true, false].map(|yes| command(&view, if yes { CONFIRM } else { CANCEL })),
        [true, false].map(|yes| Some(ToolsAction::Confirm(yes)))
    );
}

#[test]
fn while_the_document_is_damaged_nothing_is_chosen_and_it_can_be_put_aside() {
    let held = |held| view(ToolRules { held: Some(held), ..rules() });
    let damaged = |is_resetting, failed| held(RulesHeld::Damaged { is_resetting, failed });
    for (shown, can_reset) in [
        (damaged(false, None), true),
        (damaged(true, None), false),
        (damaged(false, Some(Message::SettingsToolsNotSaved)), true),
        (held(RulesHeld::ManagedUnread), false),
    ] {
        assert!(!control(&shown, "read").unwrap().1.is_usable());
        assert_eq!(choose(&shown, RULE, 5), None);
        assert_eq!(command(&shown, RESET).is_some(), can_reset);
    }
    assert!(page(&damaged(false, Some(Message::SettingsToolsNotSaved))).find("settings/tools-reset-retry").is_some());
    assert_eq!(command(&view(rules()), RESET), None, "a document that is whole is not thrown away");
}

#[test]
fn whose_rules_are_shown_is_chosen_only_where_a_project_has_its_own() {
    let mut view = view(rules());
    assert_eq!(page(&view).find(SCOPE), None);
    assert_eq!(choose(&view, SCOPE, 0), None);
    view.project = Some("notes".to_owned());
    assert_eq!(page(&view).component::<Segmented>(SCOPE).unwrap().chosen, Some(1));
    assert_eq!(
        [0, 1].map(|at| choose(&view, SCOPE, at)),
        [true, false].map(|all| Some(ToolsAction::ShowEverywhere(all)))
    );
    view.is_everywhere = true;
    assert_eq!(page(&view).component::<Segmented>(SCOPE).unwrap().chosen, Some(0));
}

#[test]
fn a_list_that_cannot_be_read_says_so_and_is_read_again_on_a_press() {
    let of = |list| ToolsView { list, ..ToolsView::default() };
    let unread = of(ToolList::Unread(Message::SettingsToolsEngineNotReady));
    let notice = page(&unread).component::<InlineNotice>("settings/tools-unread").unwrap().title.clone();
    assert_eq!(notice, Some(Message::SettingsToolsEngineNotReady.into()));
    assert_eq!(command(&unread, RELOAD), Some(ToolsAction::Reload));
    assert_eq!(command(&of(ToolList::Loading), RELOAD), None);
    assert!(page(&of(ToolList::Loading)).find("settings/tools-lines").is_some());
}
