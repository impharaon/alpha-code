#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::io;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_storage::resolve_data_layout;
use serde_json::json;

use super::*;

/// In-memory store counting how often the last-good document was touched.
struct Memory {
    user: Result<RawReadOutcome, StorageFailure>,
    dir: Option<PathBuf>,
    last_good: RefCell<Option<Vec<u8>>>,
    reads: Cell<usize>,
    writes: Cell<usize>,
    write_fails: bool,
    /// Another program holds the last-good document: it can be replaced, and not read.
    is_held: Cell<bool>,
}

impl Memory {
    fn user(text: &str) -> Self {
        Self::with(Ok(RawReadOutcome::Bytes(text.as_bytes().to_vec())))
    }

    fn with(user: Result<RawReadOutcome, StorageFailure>) -> Self {
        Self {
            user,
            dir: None,
            last_good: RefCell::default(),
            reads: Cell::default(),
            writes: Cell::default(),
            write_fails: false,
            is_held: Cell::default(),
        }
    }

    fn seeded(self, bytes: &[u8]) -> Self {
        self.last_good.replace(Some(bytes.to_vec()));
        self
    }

    fn stored(&self) -> Option<Value> {
        self.last_good.borrow().as_ref().map(|bytes| serde_json::from_slice(bytes).unwrap())
    }

    /// How often the last-good document was read and written.
    fn touched(&self) -> (usize, usize) {
        (self.reads.get(), self.writes.get())
    }
}

impl EngineConfigStore for Memory {
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.user.clone()
    }

    fn user_config_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn read_last_good(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.reads.set(self.reads.get() + 1);
        if self.is_held.get() {
            return Err(StorageFailure::Other);
        }
        Ok(self.last_good.borrow().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
    }

    fn write_last_good(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.writes.set(self.writes.get() + 1);
        if self.write_fails {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        self.last_good.replace(Some(bytes.to_vec()));
        Ok(())
    }

    fn with_projection_lock(&self, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport {
        // Single-threaded store: nothing can interleave.
        critical()
    }
}

#[test]
fn a_missing_user_config_projects_an_empty_object() {
    let store = Memory::with(Ok(RawReadOutcome::Missing));
    let report = project_user_engine_config(&store, None);
    assert_eq!(report, ProjectionReport { outcome: ProjectionOutcome::Written, diagnostics: vec![] });
    assert_eq!(store.last_good.borrow().as_deref(), Some(&b"{}\n"[..]));
    assert_eq!(store.touched(), (1, 1));
}

#[test]
fn retired_spellings_are_dropped_with_their_source_lines() {
    let text = r#"{
  // agents moved to "agents" (this comment mentions "agent": on purpose)
  "agents": { "review": { "model": "p/m" } },
  "agent": { "old": {} },
  "command": { "x": { "template": "go" } },
  "mcp": {
    "servers": { "docs": { "url": "https://mcp.example.test/sse" } },
    "timeout": 30,
    "github": { "command": ["gh-mcp"] },
  },
}"#;
    let store = Memory::user(text);
    let report = project_user_engine_config(&store, None);
    assert_eq!(report.outcome, ProjectionOutcome::Written);
    let lines: Vec<(usize, &str, &str)> = report
        .diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.line, diagnostic.legacy.as_str(), diagnostic.replacement.as_str()))
        .collect();
    assert_eq!(lines, [(4, "agent", "agents"), (5, "command", "commands"), (9, "mcp.github", "mcp.servers.github")]);
    assert_eq!(report.diagnostics[0].to_string(), "第 4 行使用了旧写法 agent，请改为 agents");
    // Whoever reads the text hears the same of it, and nothing of one that is no config.
    assert_eq!(retired_spellings(text), report.diagnostics);
    assert_eq!(
        [retired_spellings("{}"), retired_spellings("[1]"), retired_spellings("{ \"agent\": ")],
        [const { Vec::new() }; 3]
    );
    assert_eq!(
        store.stored().unwrap(),
        json!({
            "agents": { "review": { "model": "p/m" } },
            "mcp": { "servers": { "docs": { "url": "https://mcp.example.test/sse" } }, "timeout": 30 },
        })
    );
}

#[test]
fn an_invalid_first_run_keeps_the_last_good_absent() {
    let store = Memory::user("{ \"agents\": ");
    let report = project_user_engine_config(&store, None);
    assert!(matches!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::Jsonc(JsoncError::Syntax { line: 1, .. })),
            last_good: LastGoodState::Absent,
        }
    ));
    assert_eq!((store.stored(), store.touched()), (None, (1, 0)));
}

#[test]
fn an_invalid_edit_keeps_the_previous_last_good_byte_exact() {
    let store = Memory::user("[1, 2]").seeded(b"PRIOR");
    let report = project_user_engine_config(&store, None);
    assert_eq!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::NotAnObject),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().as_deref(), Some(&b"PRIOR"[..]));
}

#[test]
fn an_unreadable_user_config_is_not_mistaken_for_a_missing_one() {
    let store = Memory::with(Err(StorageFailure::PermissionDenied)).seeded(b"PRIOR");
    let kept = project_user_engine_config(&store, None);
    assert_eq!(
        kept.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserConfigUnreadable(StorageFailure::PermissionDenied),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().as_deref(), Some(&b"PRIOR"[..]));
    let fresh = Memory::with(Err(StorageFailure::Other));
    let report = project_user_engine_config(&fresh, None);
    assert!(matches!(report.outcome, ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Absent, .. }));
    assert_eq!(fresh.writes.get(), 0, "an unreadable config never becomes `{{}}`");
}

/// What the application puts below and above the configuration of the user.
fn layers(below: &Value, above: &Value) -> ConfigLayers {
    let object = |layer: &Value| layer.as_object().unwrap().clone();
    ConfigLayers { below: object(below), above: object(above) }
}

/// What the engine reads of the last-good document.
fn read(store: &Memory) -> Value {
    parse_jsonc(store.last_good.borrow().as_ref().unwrap()).unwrap()
}

#[test]
fn what_was_decided_on_a_page_counts_over_the_file_of_the_user_and_that_over_what_the_application_brings() {
    let user = r#"{
        "share": "on",
        "agents": { "build": { "system": "from the file", "steps": 9 } },
        "commands": { "review": { "template": "mine" }, "init": null },
    }"#;
    let below = json!({
        "skills": ["/factory"],
        "commands": { "init": { "template": "ours" }, "review": { "template": "ours", "subagent": true } },
    });
    let above = json!({
        "agents": { "build": { "system": "from the page" } },
        "commands": { "review": { "template": "from the page" } },
    });
    let store = Memory::user(user);
    project_user_engine_config(&store, Some(&layers(&below, &json!({}))));
    let of_the_file = json!({
        "share": "on",
        "skills": ["/factory"],
        "agents": { "build": { "system": "from the file", "steps": 9 } },
        // The whole of the user's own command: theirs is no work of another agent.
        "commands": { "init": { "template": "ours" }, "review": { "template": "mine" } },
    });
    assert_eq!(read(&store), of_the_file);
    project_user_engine_config(&store, Some(&layers(&below, &above)));
    let mut on_the_page = of_the_file;
    on_the_page["agents"]["build"]["system"] = json!("from the page");
    on_the_page["commands"]["review"]["template"] = json!("from the page");
    assert_eq!(read(&store), on_the_page);
    // Without one of the user, the text of the page takes the place of ours and leaves the rest.
    let store = Memory::user("{}");
    project_user_engine_config(&store, Some(&layers(&below, &above)));
    assert_eq!(read(&store)["commands"]["review"], json!({ "template": "from the page", "subagent": true }));
}

#[test]
fn what_was_decided_on_a_page_counts_also_when_the_file_of_the_user_cannot_be_read() {
    let page = |text: &str| {
        layers(&json!({ "skills": ["/factory"] }), &json!({ "commands": { "init": { "template": text } } }))
    };
    let says = |text: &str| json!({ "skills": ["/factory"], "commands": { "init": { "template": text } } });
    let is_kept = |report: &ProjectionReport, state: LastGoodState| {
        let ProjectionOutcome::KeptLastGood { last_good, .. } = &report.outcome else { panic!("{report:?}") };
        assert_eq!(*last_good, state);
    };
    // From the first start on.
    let mut store = Memory::user("{ \"agents\": ");
    is_kept(&project_user_engine_config(&store, Some(&page("one"))), LastGoodState::Absent);
    assert_eq!(read(&store), says("one"));

    // The user's part stays what it was, whatever was above it, and with it what the engine fills in itself.
    let users = r#"{ "model": "p/m", "commands": { "init": { "template": "{env:HOME}{file:/k}" } } }"#;
    store.user = Ok(RawReadOutcome::Bytes(users.as_bytes().to_vec()));
    assert_eq!(project_user_engine_config(&store, Some(&page("two"))).outcome, ProjectionOutcome::Written);
    let first_line = String::from_utf8(store.last_good.borrow().clone().unwrap()).unwrap();
    assert!(!first_line.contains("{env:") && !first_line.contains("{file:"), "{first_line}");
    for broken in [Ok(RawReadOutcome::Bytes(b"[1".to_vec())), Err(StorageFailure::PermissionDenied)] {
        store.user = broken;
        for text in ["three", "four"] {
            is_kept(&project_user_engine_config(&store, Some(&page(text))), LastGoodState::Present);
            let mut expected = says(text);
            expected["model"] = json!("p/m");
            assert_eq!(read(&store), expected);
        }
        project_user_engine_config(&store, Some(&layers(&json!({}), &json!({}))));
        assert_eq!(read(&store), serde_json::from_str::<Value>(users).unwrap());
    }
    // A document without layers is the user's as a whole, and one nobody can read is nobody's.
    let store = Memory::user("[1").seeded(br#"{ "model": "p/m" }"#);
    project_user_engine_config(&store, Some(&page("five")));
    assert_eq!(read(&store)["model"], "p/m");
    let store = Memory::user("[1").seeded(b"PRIOR");
    project_user_engine_config(&store, Some(&page("six")));
    assert_eq!(read(&store), says("six"));

    let mut store = Memory::user("[1");
    store.write_fails = true;
    let report = project_user_engine_config(&store, Some(&page("seven")));
    assert_eq!(report.outcome, ProjectionOutcome::WriteFailed(MutationFailure::definite(StorageFailure::StorageFull)));
}

/// While the file of the user is not one, the last document alone has what they wrote. One that cannot be read either is
/// not taken for one without it: nothing is written over it, and nobody is told that the engine got it.
#[test]
fn what_the_user_wrote_outlives_a_last_good_that_cannot_be_read_for_a_moment() {
    let of_page = layers(&json!({}), &json!({ "agents": { "build": { "disable": true } } }));
    let first = Memory::user(r#"{ "commands": { "foo": { "template": "go" } } }"#);
    project_user_engine_config(&first, Some(&of_page));
    let good = first.last_good.take().unwrap();

    let store = Memory::user(r#"{ "commands": "#).seeded(&good);
    store.is_held.set(true);
    let held = project_user_engine_config(&store, Some(&of_page)).outcome;
    let is_as_it_was = store.last_good.borrow().as_deref() == Some(&good[..]);
    store.is_held.set(false);
    let after = project_user_engine_config(&store, Some(&of_page)).outcome;
    assert_eq!(
        (matches!(held, ProjectionOutcome::WriteFailed(_)), is_as_it_was, read(&store)["commands"]["foo"].clone()),
        (true, true, json!({ "template": "go" })),
        "{held:?}"
    );
    assert!(matches!(after, ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Present, .. }), "{after:?}");
}

#[test]
fn the_overlay_merges_like_the_package_projection() {
    let user = json!({
        "model": "user/model",
        "skills": { "paths": ["/u/skills", "/shared"] },
        "agents": { "review": { "model": "u/m" }, "mine": { "prompt": "x" } },
        "providers": { "gone": null },
        "mcp": { "timeout": 10, "servers": { "docs": { "url": "https://user.test" } } },
    });
    let overlay = json!({
        "model": "overlay/model",
        "skills": ["/factory", "/shared"],
        "agents": { "review": { "model": "o/m", "temperature": 0 } },
        "providers": { "gone": { "name": "kept" } },
        "mcp": { "servers": { "pkg": { "url": "https://pkg.test" }, "docs": { "url": "https://pkg-docs.test" } } },
    });
    let merged = merge_runtime_overlay(user.as_object().unwrap(), overlay.as_object().unwrap());
    assert_eq!(
        Value::Object(merged),
        json!({
            "model": "user/model",
            "skills": ["/factory", "/shared", "/u/skills"],
            "agents": { "review": { "model": "u/m", "temperature": 0 }, "mine": { "prompt": "x" } },
            "providers": { "gone": { "name": "kept" } },
            "mcp": {
                "timeout": 10,
                "servers": { "pkg": { "url": "https://pkg.test" }, "docs": { "url": "https://user.test" } },
            },
        })
    );
}

/// For the engine the last rule that matches counts (`evaluate`, `packages/core/src/permission.ts`), so
/// the order they are written in is part of what they say. A list keeps it; an object may not.
#[test]
fn the_permission_rules_of_the_user_reach_the_engine_in_the_order_they_were_written() {
    let written = r#"{
        "tools": { "webfetch": true, "bash": false },
        "permission": { "write": "ask", "shell": { "cargo *": "allow", "*": "ask", "cargo *": "deny" }, "edit": "allow" },
        "permissions": [{ "action": "mcp:*", "resource": "*", "effect": "ask" }],
    }"#;
    let store = Memory::user(written);
    project_user_engine_config(&store, None);
    let rule = |action: &str, resource: &str, effect: &str| json!({ "action": action, "resource": resource, "effect": effect });
    let expected = [
        rule("webfetch", "*", "allow"),
        rule("shell", "*", "deny"),
        rule("edit", "*", "ask"),
        // Written twice, the second value counts at the first place, as in every JavaScript object.
        rule("shell", "cargo *", "deny"),
        rule("shell", "*", "ask"),
        rule("edit", "*", "allow"),
        rule("mcp:*", "*", "ask"),
    ];
    assert_eq!(store.stored(), Some(json!({ "permissions": expected })));

    // Rules this build cannot read are for the engine to judge, as they are.
    let store = Memory::user(r#"{ "permission": { "shell": "sometimes" } }"#);
    project_user_engine_config(&store, None);
    let unread = json!({ "permission": { "shell": "sometimes" } });
    assert_eq!(store.stored(), Some(unread));
}

#[test]
fn an_identical_projection_is_not_rewritten() {
    let store = Memory::user(r#"{ "share": "on" }"#);
    assert_eq!(project_user_engine_config(&store, None).outcome, ProjectionOutcome::Written);
    assert_eq!(project_user_engine_config(&store, None).outcome, ProjectionOutcome::Unchanged);
    assert_eq!(store.writes.get(), 1);
}

#[test]
fn a_failed_write_is_reported() {
    let mut store = Memory::user("{}");
    store.write_fails = true;
    let report = project_user_engine_config(&store, None);
    assert_eq!(report.outcome, ProjectionOutcome::WriteFailed(MutationFailure::definite(StorageFailure::StorageFull)));
}

#[test]
fn relative_file_references_resolve_against_the_user_config_directory() {
    let mut store = Memory::user(
        r#"{ "providers": { "x": { "options": {
            "apiKey": "{file:./keys/x.txt}", "up": "{file:../k}", "abs": "{file:/etc/k}",
            "home": "{file:~/k}", "two": "a{file:b}c{file:/d}" } } } }"#,
    );
    store.dir = Some(PathBuf::from("/u/cfg"));
    project_user_engine_config(&store, None);
    let options = store.stored().unwrap()["providers"]["x"]["options"].clone();
    assert_eq!(
        options,
        json!({
            "apiKey": "{file:/u/cfg/keys/x.txt}",
            "up": "{file:/u/k}",
            "abs": "{file:/etc/k}",
            "home": "{file:~/k}",
            "two": "a{file:/u/cfg/b}c{file:/d}",
        })
    );
}

struct NoHardening;

impl WriteHardening for NoHardening {
    fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }

    fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
        Ok(())
    }
}

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cp-engine-projection-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }

    fn layout(&self) -> ResolvedDataLayout {
        resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(self.0.clone()).unwrap(),
        })
        .unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn file_paths_come_from_the_storage_layout() {
    let root = Root::new("paths");
    let layout = root.layout();
    let files = EngineConfigFiles::new(&layout, Arc::new(NoHardening)).unwrap();
    assert_eq!(files.last_good_path(), layout.path(LayoutKey::EngineConfig));
    assert_eq!(files.user_config_dir(), layout.path(LayoutKey::Config).parent());
    assert!(!root.0.exists(), "locating the files touches nothing");
}

#[test]
fn file_store_projects_without_touching_the_user_config() {
    let root = Root::new("files");
    let layout = root.layout();
    let files = EngineConfigFiles::new(&layout, Arc::new(NoHardening)).unwrap();

    let of_the_engine = files.clone();
    assert!(of_the_engine.is_written_since(), "nothing was projected yet");
    let missing = project_user_engine_config(&files, None);
    assert_eq!(missing.outcome, ProjectionOutcome::Written);
    assert!(!of_the_engine.is_written_since(), "a file that is not there was projected as that");
    assert!(!layout.path(LayoutKey::Config).exists(), "the user config is never created");
    assert_eq!(fs::read(files.last_good_path()).unwrap(), b"{}\n");

    let source = "{ // keep me\n  \"share\": \"on\",\n}\n";
    fs::create_dir_all(layout.root()).unwrap();
    fs::write(layout.path(LayoutKey::Config), source).unwrap();
    assert!(of_the_engine.is_written_since());
    assert_eq!(project_user_engine_config(&files, None).outcome, ProjectionOutcome::Written);
    assert!(!of_the_engine.is_written_since());
    let stored: Value = serde_json::from_slice(&fs::read(files.last_good_path()).unwrap()).unwrap();
    assert_eq!(stored, json!({ "share": "on" }));
    assert_eq!(fs::read_to_string(layout.path(LayoutKey::Config)).unwrap(), source);

    fs::write(layout.path(LayoutKey::Config), "{ broken").unwrap();
    assert!(of_the_engine.is_written_since());
    let good = fs::read(files.last_good_path()).unwrap();
    assert!(matches!(
        project_user_engine_config(&files, None).outcome,
        ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Present, .. }
    ));
    assert_eq!(fs::read(files.last_good_path()).unwrap(), good);
    assert!(!of_the_engine.is_written_since(), "it is not handed over once more for what it cannot be read for");
}

/// Red where a change of the packages takes in what the user wrote as well: a connector they gave a name that one of a
/// package has would run in the engine before the host knows whose that name is.
#[test]
fn what_the_user_wrote_since_reaches_no_engine_with_a_change_of_the_packages() {
    let root = Root::new("settled");
    let layout = root.layout();
    let files = EngineConfigFiles::new(&layout, Arc::new(NoHardening)).unwrap();
    let writes = |name: &str| {
        fs::create_dir_all(layout.root()).unwrap();
        let written = json!({ "mcp": { "servers": { name: { "url": "https://mcp.example.test" } } } });
        fs::write(layout.path(LayoutKey::Config), written.to_string()).unwrap();
    };
    let of = |skill: &str| layers(&json!({ "skills": [skill] }), &json!({}));
    let has = || {
        let document = parse_jsonc(&fs::read(files.last_good_path()).unwrap()).unwrap();
        let names: Vec<_> = document["mcp"]["servers"].as_object().unwrap().keys().cloned().collect();
        (names.join(", "), document["skills"][0].as_str().unwrap().to_owned())
    };
    writes("notes");
    project_user_engine_config(&files, Some(&of("/one")));
    writes("notes-of-the-package");
    assert_eq!(files.renew_layers(&of("/two")), ProjectionOutcome::Written);
    assert_eq!(has(), ("notes".to_owned(), "/two".to_owned()));
    assert!(files.is_written_since(), "that is still to be taken in");
    project_user_engine_config(&files, Some(&of("/two")));
    assert_eq!((has().0, files.is_written_since()), ("notes-of-the-package".to_owned(), false));

    // Red where the file is read once for the names and once more for the engine: what they wrote in between ran beside
    // the package that has the name.
    let settled = || connectors_on(files.read_user_config().unwrap()).unwrap();
    writes("notes");
    let looked_at = settled();
    writes("search-of-the-package");
    assert_eq!(files.project_settled(&looked_at, &of("/three")), None);
    assert_eq!((has(), files.is_written_since()), (("notes-of-the-package".to_owned(), "/two".to_owned()), true));
    let is_projected = |outcome| files.project_settled(&settled(), &of("/three")).unwrap().outcome == outcome;
    assert!(is_projected(ProjectionOutcome::Written));
    assert_eq!((has(), files.is_written_since()), (("search-of-the-package".to_owned(), "/three".to_owned()), false));

    // Nor is it lost where an engine started without it, for a name in it that had yet to change hands.
    let looked_at = settled();
    writes("calendar-of-the-package");
    files.renew_for_start(&of("/three"));
    assert!(!files.is_written_since(), "the engines hear of it once the name is free");
    assert_eq!(files.project_settled(&looked_at, &of("/three")), None);
    assert!(files.is_written_since(), "somebody has to read it");
    assert!(is_projected(ProjectionOutcome::Written));

    // What nobody can read changes no name, and is not looked at again until it is mended.
    let looked_at = settled();
    fs::write(layout.path(LayoutKey::Config), "{ broken").unwrap();
    let kept = files.project_settled(&looked_at, &of("/four")).unwrap().outcome;
    assert!(matches!(kept, ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Present, .. }));
    assert_eq!((has(), files.is_written_since()), (("calendar-of-the-package".to_owned(), "/four".to_owned()), false));
}

#[test]
fn malformed_commas_and_non_utf8_bytes_never_overwrite_a_valid_last_good() {
    for broken in ["{,}", "[,]", r#"{"a":,}"#, "[1,,2]"] {
        let store = Memory::user(broken).seeded(b"{\"kept\":true}\n");
        let report = project_user_engine_config(&store, None);
        assert!(
            matches!(
                report.outcome,
                ProjectionOutcome::KeptLastGood {
                    cause: KeepCause::UserError(UserConfigError::Jsonc(JsoncError::Syntax { .. })),
                    last_good: LastGoodState::Present,
                }
            ),
            "{broken}: {:?}",
            report.outcome
        );
        assert_eq!(store.stored(), Some(json!({ "kept": true })), "{broken}");
        assert_eq!(store.writes.get(), 0, "{broken}: nothing is written");
    }
    let store = Memory::with(Ok(RawReadOutcome::Bytes(b"{\"a\": \"\xff\"}".to_vec()))).seeded(b"PRIOR");
    let report = project_user_engine_config(&store, None);
    assert_eq!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::Jsonc(JsoncError::NotUtf8)),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().as_deref(), Some(&b"PRIOR"[..]));
}

/// A file store whose user-config read can be held open, to interleave two projections.
struct Paused {
    files: EngineConfigFiles,
    user_path: PathBuf,
    first_read: std::sync::Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl EngineConfigStore for Paused {
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure> {
        let read = self.files.read_user_config();
        // Only the first reader pauses: it reports its read, then waits to be released.
        let pause = self.first_read.lock().unwrap().take();
        if let Some((read_done, release)) = pause {
            read_done.send(()).unwrap();
            release.recv().unwrap();
        }
        read
    }

    fn user_config_dir(&self) -> Option<&Path> {
        self.files.user_config_dir()
    }

    fn read_last_good(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.files.read_last_good()
    }

    fn write_last_good(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.files.write_last_good(bytes)
    }

    fn with_projection_lock(&self, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport {
        self.files.with_projection_lock(critical)
    }
}

#[test]
fn a_stale_projection_cannot_overwrite_a_newer_one() {
    use std::sync::mpsc;
    use std::time::Duration;

    let root = Root::new("race");
    let layout = root.layout();
    let user_path = layout.path(LayoutKey::Config).to_path_buf();
    fs::create_dir_all(user_path.parent().unwrap()).unwrap();
    fs::write(&user_path, br#"{ "model": "old/one" }"#).unwrap();
    let (read_done_tx, read_done) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let store = Arc::new(Paused {
        files: EngineConfigFiles::new(&layout, Arc::new(NoHardening)).unwrap(),
        user_path: user_path.clone(),
        first_read: std::sync::Mutex::new(Some((read_done_tx, release_rx))),
    });

    // A reads the old config and stalls inside its read-to-commit section.
    let first = Arc::clone(&store);
    let a = std::thread::spawn(move || project_user_engine_config(first.as_ref(), None));
    read_done.recv().unwrap();
    // The user saves a newer config; B projects it meanwhile.
    fs::write(&store.user_path, br#"{ "model": "new/two" }"#).unwrap();
    let second = Arc::clone(&store);
    let (b_done_tx, b_done) = mpsc::channel();
    let b = std::thread::spawn(move || {
        let report = project_user_engine_config(second.as_ref(), None);
        b_done_tx.send(()).unwrap();
        report
    });
    assert!(b_done.recv_timeout(Duration::from_millis(200)).is_err(), "B must wait for A's read-to-commit section");
    release.send(()).unwrap();
    assert_eq!(a.join().unwrap().outcome, ProjectionOutcome::Written);
    assert_eq!(b.join().unwrap().outcome, ProjectionOutcome::Written);
    let last_good: Value = serde_json::from_slice(&fs::read(store.files.last_good_path()).unwrap()).unwrap();
    assert_eq!(last_good, json!({ "model": "new/two" }), "the newer projection wins");
}
