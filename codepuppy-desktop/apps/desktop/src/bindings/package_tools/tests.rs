use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{InstallScope, PackageId, RiskClassification};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_extensions::call_log::CallEnd;
use codepuppy_extensions::facts::PackageFacts;
use codepuppy_storage::packages_db::{LedgerComponent, PackageKey};
use codepuppy_ui::{Locale, Message};
use serde_json::{Value, json};

use super::*;
use crate::bindings::tool_rules::tests::inventory;

/// A package with the connectors `notes` and `files`, the second of which is off, and `gone`, of which the engine has
/// nothing. Its publisher tells of a tool of the first.
fn package() -> LedgerPackage {
    let connector = |name: &str| json!({ "kind": "mcp", "id": format!("mcp:{name}"), "sourceName": name });
    let mut notes = connector("notes");
    notes["declaredTools"] = json!([{ "name": "write", "title": "Write a note", "description": "Writes a note." }]);
    let part = |name: &str, kind, enabled| LedgerComponent {
        kind,
        name: name.to_owned(),
        entry_id: format!("{}:{name}", if kind == LedgerEntryKind::Mcp { "mcp" } else { "skill" }),
        enabled,
    };
    LedgerPackage {
        key: PackageKey { id: PackageId::new("package:kit").unwrap(), scope: InstallScope::Global },
        project_path: None,
        manifest_digest: Sha256Digest::hash_bytes(b"kit"),
        content: None,
        generation: 1,
        previous_digest: None,
        enabled: true,
        preinstalled: false,
        texts: None,
        facts: Arc::new(PackageFacts::of(&json!({
            "entries": [connector("files"), { "kind": "skill", "id": "skill:jot" }, notes, connector("gone")],
        }))),
        is_from_catalog: true,
        components: vec![
            // A skill may be called like a connector.
            part("notes", LedgerEntryKind::Skill, true),
            part("notes", LedgerEntryKind::Mcp, true),
            part("files", LedgerEntryKind::Mcp, false),
            part("gone", LedgerEntryKind::Mcp, true),
        ],
    }
}

/// What a window did with the rules.
#[derive(Default)]
struct Did {
    folds: BTreeSet<String>,
    saving: BTreeSet<String>,
    failed: BTreeMap<String, ToolRulesError>,
    asked: Option<String>,
}

impl Did {
    fn known<'a>(&'a self, found: Option<&'a Result<Arc<ToolInventory>, ToolRulesError>>) -> KnownTools<'a> {
        let turned = Turned {
            query: "",
            folds: &self.folds,
            asked: self.asked.clone(),
            saving: &self.saving,
            failed: self.failed.clone(),
            is_resetting: false,
            is_not_reset: false,
        };
        KnownTools { found, turned }
    }

    fn list(&self, package: &LedgerPackage, change: impl FnOnce(&mut Value)) -> ToolList {
        let found = Ok(Arc::new(inventory(change)));
        list(package, &self.known(Some(&found)), I18nCatalog::new(Locale::ZhCn), "zh")
    }
}

fn connectors(list: ToolList) -> Vec<ConnectorTools> {
    let ToolList::Ready { held: None, connectors } = list else { panic!("{list:?}") };
    connectors
}

/// Each connector stands at its place in the package with what the engine has of it. One that is off has nothing,
/// though another connector of the same name runs, and the code of an extension that is called so is none.
#[test]
fn the_tools_of_a_package_are_those_the_engine_has_of_its_own_connectors() {
    let of = |package: &LedgerPackage| {
        let code = |answer: &mut Value| {
            let of_code = json!({
                "source": "plugin", "origin": "notes", "class": "plugin", "authority": { "kind": "not-asserted" },
                "tools": [],
            });
            answer["services"].as_array_mut().unwrap().insert(0, of_code);
        };
        let connectors = connectors(Did::default().list(package, code));
        let names = |own: ConnectorTools| (own.part, own.rule.map(|rule| rule.rule), own.tools.len());
        connectors.into_iter().map(names).collect::<Vec<_>>()
    };
    let nothing = |name: &str| (name.to_owned(), None, 0);
    let notes = (String::from("mcp:notes"), Some(String::from("service:mcp:notes")), 2);
    assert_eq!(of(&package()), [nothing("mcp:files"), notes, nothing("mcp:gone")]);
    let off = LedgerPackage { enabled: false, ..package() };
    assert_eq!(of(&off), ["mcp:files", "mcp:notes", "mcp:gone"].map(nothing), "all of it is off");

    let known = Did::default();
    let read = |found| list(&package(), &known.known(found), I18nCatalog::new(Locale::ZhCn), "zh");
    assert_eq!(read(None), ToolList::Loading);
    assert_eq!(read(Some(&Err(ToolRulesError::Starting))), ToolList::Unread(Message::SettingsToolsEngineNotReady));
}

/// A tool has the words of its connector and its package, its risk, what the user chose and what counts without that.
#[test]
fn a_tool_of_a_package_says_what_it_does_and_what_the_user_chose_for_it() {
    let choice = json!({ "selector": { "level": "tool", "canonical": "mcp:notes:read" }, "state": "disabled" });
    let whole = json!({
        "selector": { "level": "service", "source": "mcp", "origin": "notes" }, "state": "disabled",
    });
    let did = Did {
        saving: BTreeSet::from([String::from("tool:mcp:notes:write")]),
        failed: BTreeMap::from([(String::from("tool:mcp:notes:read"), ToolRulesError::NoAnswer)]),
        asked: Some(String::from("service:mcp:notes")),
        ..Did::default()
    };
    let list = did.list(&package(), |answer| {
        let notes = &mut answer["services"][2];
        notes["record"] = whole;
        let read = &mut notes["tools"][0];
        (read["title"], read["annotations"]) = (json!("Look it up"), json!({ "destructiveHint": true }));
        read["record"] = choice;
        read["effective"] = json!({ "state": "disabled", "reason": { "kind": "user", "level": "tool" } });
    });
    let notes = connectors(list).swap_remove(1);
    let whole = notes.rule.unwrap();
    assert_eq!((whole.chosen, whole.otherwise, whole.now), (Some(ToolRule::Denied), ToolRule::Asked, ToolRule::Denied));
    assert!(whole.is_asked && whole.can_allow && !whole.is_saving);
    let [read, write] = &notes.tools[..] else { panic!("{:?}", notes.tools) };
    assert_eq!((read.name.as_str(), read.title.as_str(), read.risk), ("read", "Look it up", RiskClassification::High));
    assert_eq!((read.rule.chosen, read.rule.now), (Some(ToolRule::Denied), ToolRule::Denied));
    assert_eq!(read.rule.otherwise, ToolRule::Denied, "what is chosen for the connector counts without its own");
    assert_eq!(read.rule.failed, Some(Message::SettingsToolsNotSaved));
    assert_eq!((write.title.as_str(), write.description.as_str()), ("Write a note", "Writes a note."));
    assert_eq!((write.risk, write.rule.chosen), (RiskClassification::Mid, None));
    assert!(write.rule.is_saving && write.rule.failed.is_none() && !write.rule.is_asked);
    assert!(write.rule.digest.is_some(), "a choice is for what stands there");

    for (file, held) in [
        (
            json!({ "user": { "status": "quarantined", "reason": "damaged" } }),
            RulesHeld::Damaged { is_resetting: false, failed: None },
        ),
        (json!({ "managed": { "status": "unreadable", "reason": "locked" } }), RulesHeld::ManagedUnread),
    ] {
        let list = Did::default().list(&package(), |answer| {
            answer.as_object_mut().unwrap().extend(file.as_object().unwrap().clone());
        });
        let ToolList::Ready { held: found, connectors } = list else { panic!("{list:?}") };
        assert_eq!((found, connectors.len()), (Some(held), 3));
    }
}

/// A call is told by the name its tool has on the tab of the tools, or by what the package calls it, or as it is.
#[test]
fn a_call_is_told_by_the_name_of_its_tool() {
    let call = |connector: &str, tool: &str| ConnectorCall {
        connector: connector.to_owned(),
        tool: tool.to_owned(),
        at: UtcTimestamp::from_epoch_millis(0),
        end: CallEnd::Running,
    };
    let titled = Ok(Arc::new(inventory(|answer| answer["services"][2]["tools"][0]["title"] = json!("Look it up"))));
    let did = Did::default();
    let (known, unread) = (did.known(Some(&titled)), did.known(Some(&Err(ToolRulesError::NoAnswer))));
    let told = |known, connector: &str, tool: &str| called(&package(), known, &call(connector, tool), "en");
    assert_eq!(told(Some(&known), "notes", "read"), "Look it up");
    assert_eq!(told(Some(&known), "notes", "write"), "Write a note");
    for known in [None, Some(&unread)] {
        assert_eq!(told(known, "notes", "write"), "Write a note", "the package says it");
        assert_eq!(told(known, "notes", "read"), "read");
    }
    assert_eq!(told(Some(&known), "files", "open"), "open", "one that is off was called before that");
    assert_eq!(told(Some(&known), "elsewhere", "read"), "read");
}

/// What is chosen on the page of a package is done as what is chosen in the settings, and what is about the page alone
/// stays there.
#[test]
fn a_press_on_the_tools_of_a_package_is_that_of_the_settings() {
    let (rule, digest) = (String::from("tool:mcp:notes:read"), Some(String::from("sha256:ab")));
    let press = |choice| ToolsPress::Choose { rule: rule.clone(), digest: digest.clone(), choice };
    let done = |choice| Some(ToolsAction::Choose { rule: rule.clone(), digest: digest.clone(), choice });
    for (choice, state) in [
        (None, ToolChoice::Inherit),
        (Some(ToolRule::Allowed), ToolChoice::State(ToolState::Enabled)),
        (Some(ToolRule::Asked), ToolChoice::State(ToolState::Ask)),
        (Some(ToolRule::Denied), ToolChoice::State(ToolState::Disabled)),
    ] {
        assert_eq!(action(press(choice)), done(state));
    }
    let (again, retry) = (rule.clone(), rule.clone());
    for (press, does) in [
        (
            ToolsPress::LetThroughAgain { rule: again.clone(), digest: digest.clone() },
            Some(ToolsAction::LetThroughAgain { rule: again, digest }),
        ),
        (ToolsPress::Retry(retry.clone()), Some(ToolsAction::Retry { rule: retry })),
        (ToolsPress::Confirm(true), Some(ToolsAction::Confirm(true))),
        (ToolsPress::Confirm(false), Some(ToolsAction::Confirm(false))),
        (ToolsPress::Again, Some(ToolsAction::Reload)),
        (ToolsPress::Reset, Some(ToolsAction::Reset)),
        (ToolsPress::ClearSearch, None),
        (ToolsPress::Only(Some(String::from("mcp:notes"))), None),
    ] {
        assert_eq!(action(press), does);
    }
}
