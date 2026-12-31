use codepuppy_ui::Locale;
use serde_json::{Value, json};

use super::*;

fn digest(of: &str) -> String {
    format!("sha256:{}", of.repeat(32))
}

fn tool(source: &str, origin: &str, name: &str, state: &str, reason: Value) -> Value {
    json!({
        "canonical": format!("{source}:{origin}:{name}"),
        "identity": { "source": source, "origin": origin, "name": name },
        "technicalId": format!("{origin}_{name}"), "authority": { "kind": "not-asserted" },
        "bindingDigest": digest("ab"), "newlyDiscovered": false,
        "effective": { "state": state, "action": state, "reason": reason },
    })
}

/// What the extension says of the engine's own `read` and `shell`, and of the servers `files` and `notes`, after
/// `change`.
pub(crate) fn inventory(change: impl FnOnce(&mut Value)) -> ToolInventory {
    let own = |name| tool("builtin", "", name, "enabled", json!({ "kind": "default", "class": "builtin" }));
    let asks =
        |origin, name| tool("mcp", origin, name, "ask", json!({ "kind": "default", "class": "third-party-mcp" }));
    let server = |origin: &str, tools: Vec<Value>| {
        json!({
            "source": "mcp", "origin": origin, "class": "third-party-mcp", "authority": { "kind": "not-asserted" },
            "bindingDigest": digest("cd"), "tools": tools,
        })
    };
    let mut answer = json!({
        "version": 1,
        "partition": { "account": "anonymous", "workspace": "prj_1" },
        "user": { "status": "ok" }, "managed": { "status": "ok" }, "classRecords": [],
        "services": [
            server("files", vec![asks("files", "open")]),
            {
                "source": "builtin", "origin": "", "class": "builtin",
                "authority": { "kind": "not-asserted" }, "bindingDigest": digest("ef"),
                "tools": [own("read"), own("shell")],
            },
            server("notes", vec![asks("notes", "read"), asks("notes", "write")]),
        ],
        "invalid": { "count": 0, "entries": [] },
    });
    change(&mut answer);
    serde_json::from_value(answer).unwrap()
}

/// What a window made of the rules.
#[derive(Default)]
struct Made {
    query: &'static str,
    folds: BTreeSet<String>,
    asked: Option<&'static str>,
    saving: BTreeSet<String>,
    failed: BTreeMap<String, ToolRulesError>,
}

impl Made {
    fn page(&self, inventory: &ToolInventory) -> ToolRules {
        let turned = Turned {
            query: self.query,
            folds: &self.folds,
            asked: self.asked.map(str::to_owned),
            saving: &self.saving,
            failed: self.failed.clone(),
            is_resetting: false,
            is_not_reset: false,
        };
        rules(inventory, &turned, I18nCatalog::new(Locale::ZhCn))
    }
}

fn services(group: &RuleGroup) -> &[ServiceRules] {
    let GroupRules::Services(services) = &group.rules else { panic!("{group:?}") };
    services
}

/// Every row of `page` with its rule, from the top, whether it is folded away or not.
fn rows(page: &ToolRules) -> Vec<&RuleRow> {
    let mut rows = Vec::new();
    for group in &page.groups {
        rows.push(&group.row);
        match &group.rules {
            GroupRules::Tools { tools, .. } => rows.extend(tools),
            GroupRules::Services(services) => {
                for service in services {
                    rows.push(&service.row);
                    rows.extend(&service.tools);
                }
            }
        }
    }
    rows
}

fn row<'a>(page: &'a ToolRules, rule: &str) -> &'a RuleRow {
    rows(page).into_iter().find(|row| row.rule == rule).unwrap_or_else(|| panic!("no row about {rule}"))
}

#[test]
fn every_tool_stands_under_its_kind_with_what_counts_for_it() {
    let page = Made::default().page(&inventory(|_| {}));
    let names: Vec<_> = rows(&page).iter().map(|row| row.rule.as_str()).collect();
    assert_eq!(
        names,
        [
            "class:builtin",
            "tool:builtin::read",
            "tool:builtin::shell",
            "class:third-party-mcp",
            "service:mcp:files",
            "tool:mcp:files:open",
            "service:mcp:notes",
            "tool:mcp:notes:read",
            "tool:mcp:notes:write",
        ]
    );
    let [own, servers] = page.groups.as_slice() else { panic!("{page:?}") };
    assert_eq!((own.count, own.is_verified, servers.count), (2, false, 3));
    assert_eq!(
        (&row(&page, names[1]).title, row(&page, names[1]).shown),
        (&Message::ToolTitleRead.into(), ToolState::Enabled)
    );
    // A server that calls its tool like ours keeps that name.
    assert_eq!(row(&page, "tool:mcp:notes:read").title, ChoiceLabel::Text("read".to_owned()));
    assert_eq!(row(&page, "class:third-party-mcp").shown, ToolState::Ask);
    let open: Vec<bool> = services(servers).iter().map(|service| service.is_open).collect();
    assert_eq!(open, [true, false], "only the first is unfolded at first");
    let folds = BTreeSet::from(["service:mcp:files".to_owned(), "service:mcp:notes".to_owned()]);
    let page = Made { folds, ..Made::default() }.page(&inventory(|_| {}));
    let open: Vec<bool> = services(&page.groups[1]).iter().map(|service| service.is_open).collect();
    assert_eq!(open, [false, true]);
}

#[test]
fn a_row_says_what_it_would_go_by_without_a_choice_of_its_own() {
    let page = Made::default().page(&inventory(|answer| {
        let off = json!({ "selector": { "level": "class", "class": "third-party-mcp" }, "state": "disabled" });
        answer["classRecords"] = json!([off]);
        let on = json!({ "selector": { "level": "service", "source": "mcp", "origin": "notes" }, "state": "enabled", "bindingDigest": digest("cd") });
        answer["services"][2]["record"] = on;
    }));
    let of = |rule: &str| {
        let row = row(&page, rule);
        let ChoiceLabel::Text(inherited) = &row.inherited else { panic!("{row:?}") };
        (row.shown, row.chosen, inherited.clone())
    };
    let (on, ask, off) = (ToolState::Enabled, ToolState::Ask, ToolState::Disabled);
    let inherited = |shown, words: &str| (shown, ToolChoice::Inherit, words.to_owned());
    let chosen = |state, words: &str| (state, ToolChoice::State(state), words.to_owned());
    assert_eq!(of("class:builtin"), inherited(on, "默认（当前：启用）"));
    assert_eq!(of("tool:builtin::read"), inherited(on, "跟随整类（当前：启用）"));
    assert_eq!(of("class:third-party-mcp"), chosen(off, "默认（当前：询问）"));
    assert_eq!(of("service:mcp:files"), inherited(off, "跟随整类（当前：已停用）"));
    assert_eq!(
        of("tool:mcp:files:open"),
        inherited(ask, "跟随 files（当前：已停用）"),
        "what counts is what the engine says"
    );
    assert_eq!(of("service:mcp:notes"), chosen(on, "跟随整类（当前：已停用）"));
    assert_eq!(of("tool:mcp:notes:write"), inherited(ask, "跟随 notes（当前：启用）"));
}

/// 「询问」 stands on the control of a tool nobody chose anything for, and in the tier every chat begins in nobody is asked
/// for it, also not before the assistant clicks in another program. The row says so, as the released client does
/// (`toolsReasonDefault` in its `settings-tools.tsx`). Red before: it said 「当前：询问」 and nothing else.
#[test]
fn a_tool_that_asks_by_default_says_in_which_tiers_it_does_not() {
    let page = Made::default().page(&inventory(|answer| {
        let effective = |index: usize| format!("/services/2/tools/{index}/effective");
        *answer.pointer_mut(&effective(0)).unwrap() =
            json!({ "state": "ask", "action": "ask", "reason": { "kind": "user", "level": "tool" } });
        // The package it comes with says that it is off.
        answer.pointer_mut(&effective(1)).unwrap()["state"] = json!("disabled");
    }));
    let why = |rule: &str| row(&page, rule).why.clone();
    let words = Message::SettingsToolsReasonDefault;
    assert_eq!(why("tool:mcp:files:open"), Some(words.into()));
    assert_eq!(I18nCatalog::new(Locale::ZhCn).text(words), "默认，自动和全部批准档直接执行，其它档询问");
    let others = ["tool:builtin::read", "tool:mcp:notes:read", "tool:mcp:notes:write"];
    assert_eq!(others.map(why), [None, None, None], "it is so in every tier");
    // The user is asked for each install, in every tier.
    let install = json!({ "source": "plugin", "origin": "", "name": "codepuppy_hub_install" });
    let page = Made::default().page(&inventory(|answer| answer["services"][0]["tools"][0]["identity"] = install));
    assert_eq!(row(&page, "tool:mcp:files:open").why, None);
    // A click of our own driver is refused in read-only. Red before: the row said that it is asked for there.
    let page = Made::default().page(&inventory(|answer| {
        let tool = &mut answer["services"][0]["tools"][0];
        tool["identity"] = json!({ "source": "mcp", "origin": "codepuppy-computer-use", "name": "click" });
        tool["authority"] = json!({ "kind": "codepuppy-bundled", "bindingId": "b", "evidenceDigest": digest("ab") });
    }));
    let words = Message::SettingsToolsReasonNotInReadOnly;
    assert_eq!(row(&page, "tool:mcp:files:open").why, Some(words.into()));
    let said = I18nCatalog::new(Locale::ZhCn).text(words);
    assert_eq!(said, "默认，自动和全部批准档直接执行，请求审批档询问，只读档不执行");
}

/// A project has rules of its own beside those of every place, and a service may have changed since it was let
/// through: the page says what the engine goes by then.
#[test]
fn a_row_says_what_counts_where_every_place_decides_and_where_a_service_has_changed() {
    let service = |of: &str| json!({ "selector": { "level": "service", "source": "mcp", "origin": "notes" }, "state": "enabled", "bindingDigest": digest(of) });
    let everywhere = inventory(|answer| {
        answer["partition"]["workspace"] = json!("user-global");
        answer["classRecords"] = json!([{ "selector": { "level": "class", "class": "builtin" }, "state": "disabled" }]);
        answer["services"][2]["record"] = service("cd");
    });
    let of = |inventory: &ToolInventory, rule: &str| {
        let page = Made::default().page(inventory);
        let row = row(&page, rule);
        let ChoiceLabel::Text(inherited) = &row.inherited else { panic!("{row:?}") };
        (row.shown, inherited.clone())
    };
    let project = inventory(|_| {}).before(everywhere);
    let (on, ask, off) = (ToolState::Enabled, ToolState::Ask, ToolState::Disabled);
    assert_eq!(of(&project, "class:builtin"), (off, "默认（当前：已停用）".to_owned()));
    assert_eq!(of(&project, "service:mcp:notes"), (on, "跟随整类（当前：启用）".to_owned()));
    assert_eq!(of(&project, "service:mcp:files"), (ask, "跟随整类（当前：询问）".to_owned()));

    let changed = inventory(|answer| answer["services"][2]["record"] = service("ef"));
    assert_eq!(of(&changed, "service:mcp:notes").0, ask, "it is asked about until it is let through again");
    assert_eq!(of(&changed, "tool:mcp:notes:read").1, "跟随 notes（当前：询问）");
    assert!(row(&Made::default().page(&changed), "service:mcp:notes").is_changed);
}

#[test]
fn a_tool_says_why_nothing_can_be_chosen_and_when_it_has_changed() {
    let page = Made::default().page(&inventory(|answer| {
        let locked = json!({ "state": "disabled", "action": "deny", "reason": { "kind": "cap-managed" } });
        answer["services"][1]["tools"][1]["effective"] = locked;
        let of_tool = json!({ "kind": "binding-changed", "level": "tool" });
        answer["services"][0]["tools"][0]["effective"]["reason"] = of_tool;
        answer["services"][2]["tools"][0]["effective"]["reason"] =
            json!({ "kind": "binding-changed", "level": "service" });
        answer["services"][2]["tools"][1]["newlyDiscovered"] = json!(true);
        answer["services"][2]["tools"][1]["bindingDigest"] = Value::Null;
    }));
    let shell = row(&page, "tool:builtin::shell");
    assert!(shell.is_locked && shell.shown == ToolState::Disabled);
    assert_eq!(shell.why, Some(Message::SettingsToolsReasonManaged.into()));
    assert!(row(&page, "tool:mcp:files:open").is_changed && !row(&page, "service:mcp:files").is_changed);
    let (notes, read) = (row(&page, "service:mcp:notes"), row(&page, "tool:mcp:notes:read"));
    assert!(notes.is_changed && !read.is_changed && !read.is_locked, "the service is what is let through again");
    let badges: Vec<_> = notes.badges.iter().map(|(words, _)| words.clone()).collect();
    assert_eq!(badges, [Message::SettingsToolsChanged.into(), ChoiceLabel::Text("1 项新发现".to_owned())]);
    let write = row(&page, "tool:mcp:notes:write");
    assert!(!write.can_enable, "nobody can check what is let through");
    assert_eq!(write.badges, [(Message::SettingsToolsNew.into(), Tone::Info)]);
}

#[test]
fn a_search_finds_a_tool_by_either_name_and_all_tools_of_a_service() {
    let found = |query| {
        let page = Made { query, ..Made::default() }.page(&inventory(|_| {}));
        let tools = rows(&page).into_iter().filter(|row| row.rule.starts_with("tool:"));
        let tools = tools.map(|row| row.rule.rsplit(':').next().unwrap().to_owned()).collect::<Vec<_>>();
        (tools, page.no_match)
    };
    assert_eq!(found(" SHELL "), (vec!["shell".to_owned()], None));
    assert_eq!(found("命令"), (vec!["shell".to_owned()], None), "as it is called here");
    assert_eq!(found("notes"), (vec!["read".to_owned(), "write".to_owned()], None));
    let (tools, words) = found("nothing");
    assert!(tools.is_empty() && words.is_some_and(|words| words.contains("nothing")));
    let page = Made { query: "write", ..Made::default() }.page(&inventory(|_| {}));
    assert!(services(&page.groups[0]).iter().all(|service| service.is_open), "what was found is shown");
}

#[test]
fn a_choice_on_its_way_or_not_saved_stands_beside_what_still_counts() {
    let rule = "tool:builtin::shell";
    let of = |made: Made| {
        let page = made.page(&inventory(|_| {}));
        let row = row(&page, rule);
        (row.shown, row.saving, row.failed)
    };
    let saving = || BTreeSet::from([rule.to_owned()]);
    let failed = |error| BTreeMap::from([(rule.to_owned(), error)]);
    assert_eq!(of(Made { saving: saving(), ..Made::default() }), (ToolState::Enabled, SaveStatus::Saving, None));
    for (error, words) in [
        (ToolRulesError::NotWritten, Message::SettingsToolsNotSaved),
        (ToolRulesError::Quarantined, Message::SettingsToolsNotSavedDamaged),
    ] {
        let made = Made { failed: failed(error), ..Made::default() };
        assert_eq!(of(made), (ToolState::Enabled, SaveStatus::Error, Some(words)));
    }
    let page = Made { asked: Some("class:third-party-mcp"), ..Made::default() }.page(&inventory(|_| {}));
    let asked: Vec<_> = rows(&page).into_iter().filter(|row| row.confirm.is_some()).map(|row| &row.rule).collect();
    assert_eq!(asked, ["class:third-party-mcp"]);
}

#[test]
fn a_damaged_document_and_an_unread_one_of_the_administrator_hold_everything() {
    let held = |part: &str, status: &str| {
        let status = json!({ "status": status, "reason": "damaged" });
        Made::default().page(&inventory(|answer| answer[part] = status)).held
    };
    assert_eq!(held("user", "quarantined"), Some(RulesHeld::Damaged { is_resetting: false, failed: None }));
    assert_eq!(held("managed", "unreadable"), Some(RulesHeld::ManagedUnread));
    assert_eq!(Made::default().page(&inventory(|_| {})).held, None);
}
