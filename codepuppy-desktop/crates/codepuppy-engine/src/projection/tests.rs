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
