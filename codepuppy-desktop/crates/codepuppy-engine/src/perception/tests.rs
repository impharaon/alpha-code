#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_storage::resolve_data_layout;

use super::*;

const BUDGETS: PerceptionBudgets = PerceptionBudgets { identity_bytes: 64, behavior_bytes: 32 };

fn inputs() -> PerceptionInputs {
    PerceptionInputs {
        identity_markdown: String::from("# Code Puppy\n"),
        behavior_markdown: String::from("Be brief.\n"),
        instruction_files: vec![
            String::from("/u/memory/b.md"),
            String::from("/u/memory/a.md"),
            String::from("/u/memory/a.md"),
        ],
        skill_directories: vec![CanonicalDirectory::new("/app/skills").unwrap()],
        capabilities: CapabilitySummary { endpoint_route: EndpointRouteMode::Direct, cloud: CloudCapability::Ready },
        runtime: RuntimeVisibility {
            plugins: vec![VisiblePlugin { id: String::from("notify"), content: None }],
            connectors: vec![VisibleConnector {
                server: String::from("office"),
                visibility: ConnectorVisibility::Connected,
                tools: vec![String::from("read"), String::from("convert")],
            }],
        },
    }
}

#[test]
fn over_budget_markdown_is_refused_with_its_byte_count_and_never_cut() {
    let long = PerceptionInputs { behavior_markdown: "x".repeat(33), ..inputs() };
    assert_eq!(
        plan_perception(long, BUDGETS).unwrap_err(),
        PerceptionError::PerceptionBudgetExceeded {
            surface: PerceptionSurface::Behavior,
            actual_bytes: 33,
            limit_bytes: 32
        }
    );
    // 11 characters, 33 UTF-8 bytes: the budget counts bytes, not characters.
    let wide = PerceptionInputs { behavior_markdown: "代".repeat(11), ..inputs() };
    assert_eq!(
        plan_perception(wide, BUDGETS).unwrap_err(),
        PerceptionError::PerceptionBudgetExceeded {
            surface: PerceptionSurface::Behavior,
            actual_bytes: 33,
            limit_bytes: 32
        }
    );
    let identity = PerceptionInputs { identity_markdown: "y".repeat(65), ..inputs() };
    assert!(matches!(
        plan_perception(identity, BUDGETS).unwrap_err(),
        PerceptionError::PerceptionBudgetExceeded {
            surface: PerceptionSurface::Identity,
            actual_bytes: 65,
            limit_bytes: 64
        }
    ));
    let exact = PerceptionInputs { behavior_markdown: "x".repeat(32), ..inputs() };
    assert_eq!(plan_perception(exact, BUDGETS).unwrap().behavior().len(), 32, "exactly at the budget is accepted");
}

#[test]
fn lists_are_normalised_so_the_same_facts_plan_the_same_fingerprint() {
    let plan = plan_perception(inputs(), BUDGETS).unwrap();
    assert_eq!(plan.instruction_files(), ["/u/memory/a.md", "/u/memory/b.md"]);
    assert_eq!(plan.runtime().connectors[0].tools, ["convert", "read"]);
    let mut shuffled = inputs();
    shuffled.instruction_files.reverse();
    shuffled.runtime.connectors[0].tools.reverse();
    assert_eq!(plan_perception(shuffled, BUDGETS).unwrap().fingerprint(), plan.fingerprint());
}

#[test]
fn an_unchanged_fingerprint_skips_the_reload_and_any_surface_change_requires_it() {
    let plan = plan_perception(inputs(), BUDGETS).unwrap();
    assert_eq!(plan.reload_decision(None), ReloadDecision::Reload);
    assert_eq!(plan.reload_decision(Some(plan.fingerprint())), ReloadDecision::Skip);

    let mut changes: Vec<PerceptionInputs> = Vec::new();
    let mut add = |edit: fn(&mut PerceptionInputs)| {
        let mut changed = inputs();
        edit(&mut changed);
        changes.push(changed);
    };
    add(|i| i.identity_markdown.push('!'));
    add(|i| i.behavior_markdown.push('!'));
    add(|i| i.instruction_files.push(String::from("/u/memory/c.md")));
    add(|i| i.skill_directories.push(CanonicalDirectory::new("/app/more").unwrap()));
    add(|i| i.capabilities.cloud = CloudCapability::KillSwitch);
    add(|i| i.capabilities.endpoint_route = EndpointRouteMode::Relay);
    add(|i| i.runtime.plugins[0].content = Some(ContentDigest::new(Sha256Digest::from_bytes([1; 32]))));
    add(|i| i.runtime.connectors[0].visibility = ConnectorVisibility::Failed);
    add(|i| i.runtime.connectors[0].tools.push(String::from("write")));
    add(|i| i.runtime.connectors.clear());
    for changed in changes {
        let next = plan_perception(changed.clone(), BUDGETS).unwrap();
        assert_eq!(next.reload_decision(Some(plan.fingerprint())), ReloadDecision::Reload, "{changed:?}");
    }
}

#[test]
fn moving_text_between_fields_changes_the_fingerprint() {
    let a = PerceptionInputs { identity_markdown: "ab".into(), behavior_markdown: "c".into(), ..inputs() };
    let b = PerceptionInputs { identity_markdown: "a".into(), behavior_markdown: "bc".into(), ..inputs() };
    assert_ne!(plan_perception(a, BUDGETS).unwrap().fingerprint(), plan_perception(b, BUDGETS).unwrap().fingerprint());
}

#[test]
fn malformed_runtime_and_instruction_inputs_are_refused() {
    let relative = PerceptionInputs { instruction_files: vec![String::from("memory/a.md")], ..inputs() };
    assert_eq!(
        plan_perception(relative, BUDGETS).unwrap_err(),
        PerceptionError::InvalidInstructionPath(String::from("memory/a.md"))
    );
    let mut twice = inputs();
    let again = twice.runtime.connectors[0].clone();
    twice.runtime.connectors.push(again);
    assert_eq!(
        plan_perception(twice, BUDGETS).unwrap_err(),
        PerceptionError::DuplicateRuntimeEntry(String::from("office"))
    );
}

#[derive(Default)]
struct Counting {
    synced: AtomicUsize,
}

impl WriteHardening for Counting {
    fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }

    fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
        self.synced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cp-perception-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn materializing_writes_through_the_storage_layout_and_skips_identical_bytes() {
    let scratch = Scratch::new("write");
    let layout = resolve_data_layout(&DataRootLayout {
        channel: BuildChannel::Dev,
        root: DataRoot::new(scratch.0.clone()).unwrap(),
    })
    .unwrap();
    let hardening = Arc::new(Counting::default());
    let files = PerceptionFiles::new(&layout, hardening.clone()).unwrap();
    assert_eq!(files.path(PerceptionSurface::Identity), layout.path(LayoutKey::Identity));
    assert_eq!(files.path(PerceptionSurface::Behavior), layout.path(LayoutKey::Behavior));

    let plan = plan_perception(inputs(), BUDGETS).unwrap();
    let first = files.materialize(&plan, None).unwrap();
    assert_eq!(
        first,
        MaterializeReport {
            identity: FileOutcome::Written,
            behavior: FileOutcome::Written,
            reload: ReloadDecision::Reload
        }
    );
    assert_eq!(fs::read(layout.path(LayoutKey::Identity)).unwrap(), b"# Code Puppy\n");
    assert_eq!(fs::read(layout.path(LayoutKey::Behavior)).unwrap(), b"Be brief.\n");
    assert_eq!(hardening.synced.load(Ordering::SeqCst), 2);

    let second = files.materialize(&plan, Some(plan.fingerprint())).unwrap();
    assert_eq!(
        second,
        MaterializeReport {
            identity: FileOutcome::Unchanged,
            behavior: FileOutcome::Unchanged,
            reload: ReloadDecision::Skip
        }
    );
    assert_eq!(hardening.synced.load(Ordering::SeqCst), 2, "identical bytes are not rewritten");

    fs::write(layout.path(LayoutKey::Behavior), b"edited outside").unwrap();
    let repaired = files.materialize(&plan, Some(plan.fingerprint())).unwrap();
    assert_eq!(repaired.behavior, FileOutcome::Written);
    assert_eq!(repaired.reload, ReloadDecision::Skip, "the engine rereads instruction files; the facts did not change");
    assert_eq!(fs::read(layout.path(LayoutKey::Behavior)).unwrap(), b"Be brief.\n");
}

#[test]
fn a_directory_in_place_of_a_perception_file_is_a_typed_failure() {
    let scratch = Scratch::new("blocked");
    let layout = resolve_data_layout(&DataRootLayout {
        channel: BuildChannel::Dev,
        root: DataRoot::new(scratch.0.clone()).unwrap(),
    })
    .unwrap();
    fs::create_dir_all(layout.path(LayoutKey::Identity)).unwrap();
    let files = PerceptionFiles::new(&layout, Arc::new(Counting::default())).unwrap();
    let plan = plan_perception(inputs(), BUDGETS).unwrap();
    assert_eq!(
        files.materialize(&plan, None).unwrap_err(),
        PerceptionWriteError::Read { surface: PerceptionSurface::Identity, failure: StorageFailure::NotAFile }
    );
    assert!(!layout.path(LayoutKey::Behavior).exists(), "nothing after the failed surface is written");
}
