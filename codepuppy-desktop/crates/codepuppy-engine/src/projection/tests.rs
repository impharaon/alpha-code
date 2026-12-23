#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::fs;
use std::io;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_storage::resolve_data_layout;
use serde_json::json;

use super::*;

/// In-memory store recording which purpose files were touched.
struct Memory {
    user: Result<RawReadOutcome, StorageFailure>,
    dir: Option<PathBuf>,
    last_good: RefCell<BTreeMap<EnginePurpose, Vec<u8>>>,
    reads: RefCell<Vec<EnginePurpose>>,
    writes: RefCell<Vec<EnginePurpose>>,
    write_fails: bool,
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
            reads: RefCell::default(),
            writes: RefCell::default(),
            write_fails: false,
        }
    }

    fn seeded(self, purpose: EnginePurpose, bytes: &[u8]) -> Self {
        self.last_good.borrow_mut().insert(purpose, bytes.to_vec());
        self
    }

    fn stored(&self, purpose: EnginePurpose) -> Option<Value> {
        self.last_good.borrow().get(&purpose).map(|bytes| serde_json::from_slice(bytes).unwrap())
    }

    fn touched(&self) -> (Vec<EnginePurpose>, Vec<EnginePurpose>) {
        (self.reads.borrow().clone(), self.writes.borrow().clone())
    }
}

impl EngineConfigStore for Memory {
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.user.clone()
    }

    fn user_config_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn read_last_good(&self, purpose: EnginePurpose) -> Result<RawReadOutcome, StorageFailure> {
        self.reads.borrow_mut().push(purpose);
        Ok(self
            .last_good
            .borrow()
            .get(&purpose)
            .map_or(RawReadOutcome::Missing, |bytes| RawReadOutcome::Bytes(bytes.clone())))
    }

    fn write_last_good(&self, purpose: EnginePurpose, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.writes.borrow_mut().push(purpose);
        if self.write_fails {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        self.last_good.borrow_mut().insert(purpose, bytes.to_vec());
        Ok(())
    }

    fn with_purpose_lock(&self, _: EnginePurpose, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport {
        // Single-threaded store: nothing can interleave.
        critical()
    }
}

use EnginePurpose::{Automation, Interactive};

#[test]
fn a_missing_user_config_projects_an_empty_object_for_that_purpose_only() {
    let store = Memory::with(Ok(RawReadOutcome::Missing));
    let report = project_user_engine_config(&store, Interactive, None);
    assert_eq!(
        report,
        ProjectionReport { purpose: Interactive, outcome: ProjectionOutcome::Written, diagnostics: vec![] }
    );
    assert_eq!(store.last_good.borrow().get(&Interactive).map(Vec::as_slice), Some(&b"{}\n"[..]));
    assert_eq!(store.touched(), (vec![Interactive], vec![Interactive]));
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
    let report = project_user_engine_config(&store, Interactive, None);
    assert_eq!(report.outcome, ProjectionOutcome::Written);
    let lines: Vec<(usize, &str, &str)> = report
        .diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.line, diagnostic.legacy.as_str(), diagnostic.replacement.as_str()))
        .collect();
    assert_eq!(lines, [(4, "agent", "agents"), (5, "command", "commands"), (9, "mcp.github", "mcp.servers.github")]);
    assert_eq!(report.diagnostics[0].to_string(), "第 4 行使用了旧写法 agent，请改为 agents");
    assert_eq!(
        store.stored(Interactive).unwrap(),
        json!({
            "agents": { "review": { "model": "p/m" } },
            "mcp": { "servers": { "docs": { "url": "https://mcp.example.test/sse" } }, "timeout": 30 },
        })
    );
}

#[test]
fn an_invalid_first_run_keeps_the_purpose_absent() {
    let store = Memory::user("{ \"agents\": ");
    let report = project_user_engine_config(&store, Automation, None);
    assert!(matches!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::Jsonc(JsoncError::Syntax { line: 1, .. })),
            last_good: LastGoodState::Absent,
        }
    ));
    assert!(store.last_good.borrow().is_empty());
    assert_eq!(store.touched(), (vec![Automation], vec![]));
}

#[test]
fn an_invalid_edit_keeps_the_previous_last_good_byte_exact() {
    let store = Memory::user("[1, 2]").seeded(Interactive, b"PRIOR");
    let report = project_user_engine_config(&store, Interactive, None);
    assert_eq!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::NotAnObject),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().get(&Interactive).map(Vec::as_slice), Some(&b"PRIOR"[..]));
}

#[test]
fn an_invalid_purpose_never_borrows_the_other_purposes_last_good() {
    let store = Memory::user("{ nope }").seeded(Interactive, b"{\"interactive\":true}\n");
    let report = project_user_engine_config(&store, Automation, None);
    assert!(matches!(report.outcome, ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Absent, .. }));
    assert_eq!(store.last_good.borrow().get(&Automation), None, "automation stays absent");
    assert_eq!(store.touched(), (vec![Automation], vec![]), "the interactive file is never read");
}

#[test]
fn an_unreadable_user_config_is_not_mistaken_for_a_missing_one() {
    let store = Memory::with(Err(StorageFailure::PermissionDenied)).seeded(Interactive, b"PRIOR");
    let kept = project_user_engine_config(&store, Interactive, None);
    assert_eq!(
        kept.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserConfigUnreadable(StorageFailure::PermissionDenied),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().get(&Interactive).map(Vec::as_slice), Some(&b"PRIOR"[..]));
    let fresh = Memory::with(Err(StorageFailure::Other));
    let report = project_user_engine_config(&fresh, Automation, None);
    assert!(matches!(report.outcome, ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Absent, .. }));
    assert!(fresh.writes.borrow().is_empty(), "an unreadable config never becomes `{{}}`");
}

#[test]
fn each_purpose_receives_only_its_own_overlay() {
    let store = Memory::user(r#"{ "share": "on" }"#);
    let interactive = json!({ "providers": { "platform": { "name": "Interactive" } } });
    let automation = json!({ "providers": { "batch": { "name": "Automation" } } });
    project_user_engine_config(&store, Interactive, interactive.as_object());
    project_user_engine_config(&store, Automation, automation.as_object());
    assert_eq!(
        store.stored(Interactive).unwrap(),
        json!({ "share": "on", "providers": { "platform": { "name": "Interactive" } } })
    );
    assert_eq!(
        store.stored(Automation).unwrap(),
        json!({ "share": "on", "providers": { "batch": { "name": "Automation" } } })
    );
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
    project_user_engine_config(&store, EnginePurpose::Interactive, None);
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
    assert_eq!(store.stored(EnginePurpose::Interactive), Some(json!({ "permissions": expected })));

    // Rules this build cannot read are for the engine to judge, as they are.
    let store = Memory::user(r#"{ "permission": { "shell": "sometimes" } }"#);
    project_user_engine_config(&store, EnginePurpose::Interactive, None);
    let unread = json!({ "permission": { "shell": "sometimes" } });
    assert_eq!(store.stored(EnginePurpose::Interactive), Some(unread));
}

#[test]
fn an_identical_projection_is_not_rewritten() {
    let store = Memory::user(r#"{ "share": "on" }"#);
    assert_eq!(project_user_engine_config(&store, Interactive, None).outcome, ProjectionOutcome::Written);
    assert_eq!(project_user_engine_config(&store, Interactive, None).outcome, ProjectionOutcome::Unchanged);
    assert_eq!(store.writes.borrow().len(), 1);
}

#[test]
fn a_failed_write_is_reported() {
    let mut store = Memory::user("{}");
    store.write_fails = true;
    let report = project_user_engine_config(&store, Automation, None);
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
    project_user_engine_config(&store, Interactive, None);
    let options = store.stored(Interactive).unwrap()["providers"]["x"]["options"].clone();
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
    let interactive = files.last_good_path(Interactive);
    let automation = files.last_good_path(Automation);
    assert_eq!(interactive, layout.path(LayoutKey::EngineConfig));
    assert_eq!(automation.parent(), interactive.parent());
    let stem = interactive.file_stem().unwrap().to_str().unwrap();
    let extension = interactive.extension().unwrap().to_str().unwrap();
    assert_eq!(automation.file_name().unwrap().to_str().unwrap(), format!("{stem}-automation.{extension}"));
    // One path authority: the storage layout names both purposes' files.
    for purpose in [Interactive, Automation] {
        assert_eq!(files.last_good_path(purpose), codepuppy_storage::engine_config_path(&layout, purpose));
    }
    assert_eq!(files.user_config_dir(), layout.path(LayoutKey::Config).parent());
    assert!(!root.0.exists(), "locating the files touches nothing");
}

#[test]
fn file_store_projects_both_purposes_without_touching_the_user_config() {
    let root = Root::new("files");
    let layout = root.layout();
    let files = EngineConfigFiles::new(&layout, Arc::new(NoHardening)).unwrap();

    let missing = project_user_engine_config(&files, Automation, None);
    assert_eq!(missing.outcome, ProjectionOutcome::Written);
    assert!(!layout.path(LayoutKey::Config).exists(), "the user config is never created");
    assert!(!files.last_good_path(Interactive).exists());

    let source = "{ // keep me\n  \"share\": \"on\",\n}\n";
    fs::create_dir_all(layout.root()).unwrap();
    fs::write(layout.path(LayoutKey::Config), source).unwrap();
    for purpose in EnginePurpose::ALL {
        assert_eq!(project_user_engine_config(&files, purpose, None).outcome, ProjectionOutcome::Written);
        let stored: Value = serde_json::from_slice(&fs::read(files.last_good_path(purpose)).unwrap()).unwrap();
        assert_eq!(stored, json!({ "share": "on" }));
    }
    assert_eq!(fs::read_to_string(layout.path(LayoutKey::Config)).unwrap(), source);

    fs::write(layout.path(LayoutKey::Config), "{ broken").unwrap();
    let good = fs::read(files.last_good_path(Interactive)).unwrap();
    assert!(matches!(
        project_user_engine_config(&files, Interactive, None).outcome,
        ProjectionOutcome::KeptLastGood { last_good: LastGoodState::Present, .. }
    ));
    assert_eq!(fs::read(files.last_good_path(Interactive)).unwrap(), good);
}

#[test]
fn malformed_commas_and_non_utf8_bytes_never_overwrite_a_valid_last_good() {
    for broken in ["{,}", "[,]", r#"{"a":,}"#, "[1,,2]"] {
        for purpose in [Interactive, Automation] {
            let store = Memory::user(broken).seeded(purpose, b"{\"kept\":true}\n");
            let report = project_user_engine_config(&store, purpose, None);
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
            assert_eq!(store.stored(purpose), Some(json!({ "kept": true })), "{broken}");
            assert!(store.touched().1.is_empty(), "{broken}: nothing is written");
        }
    }
    let store = Memory::with(Ok(RawReadOutcome::Bytes(b"{\"a\": \"\xff\"}".to_vec()))).seeded(Interactive, b"PRIOR");
    let report = project_user_engine_config(&store, Interactive, None);
    assert_eq!(
        report.outcome,
        ProjectionOutcome::KeptLastGood {
            cause: KeepCause::UserError(UserConfigError::Jsonc(JsoncError::NotUtf8)),
            last_good: LastGoodState::Present,
        }
    );
    assert_eq!(store.last_good.borrow().get(&Interactive).map(Vec::as_slice), Some(&b"PRIOR"[..]));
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

    fn read_last_good(&self, purpose: EnginePurpose) -> Result<RawReadOutcome, StorageFailure> {
        self.files.read_last_good(purpose)
    }

    fn write_last_good(&self, purpose: EnginePurpose, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.files.write_last_good(purpose, bytes)
    }

    fn with_purpose_lock(
        &self,
        purpose: EnginePurpose,
        critical: &mut dyn FnMut() -> ProjectionReport,
    ) -> ProjectionReport {
        self.files.with_purpose_lock(purpose, critical)
    }
}

#[test]
fn a_stale_projection_of_a_purpose_cannot_overwrite_a_newer_one() {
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
    let a = std::thread::spawn(move || project_user_engine_config(first.as_ref(), Interactive, None));
    read_done.recv().unwrap();
    // The user saves a newer config; B projects the same purpose meanwhile.
    fs::write(&store.user_path, br#"{ "model": "new/two" }"#).unwrap();
    let second = Arc::clone(&store);
    let (b_done_tx, b_done) = mpsc::channel();
    let b = std::thread::spawn(move || {
        let report = project_user_engine_config(second.as_ref(), Interactive, None);
        b_done_tx.send(()).unwrap();
        report
    });
    assert!(b_done.recv_timeout(Duration::from_millis(200)).is_err(), "B must wait for A's read-to-commit section");
    // The other purpose is not held up by A.
    assert_eq!(project_user_engine_config(store.as_ref(), Automation, None).outcome, ProjectionOutcome::Written);
    release.send(()).unwrap();
    assert_eq!(a.join().unwrap().outcome, ProjectionOutcome::Written);
    assert_eq!(b.join().unwrap().outcome, ProjectionOutcome::Written);
    let last_good: Value = serde_json::from_slice(&fs::read(store.files.last_good_path(Interactive)).unwrap()).unwrap();
    assert_eq!(last_good, json!({ "model": "new/two" }), "the newer projection wins");
}
