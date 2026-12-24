//! G10 (C6, T09, T23, ADR-059#runtime, ADR-060#boundaries, AC-02, AC-16, AC-21, E2): what a packaged
//! native desktop does on a computer it was never developed on. It starts on a clean data root of its
//! own channel, backs its ledger up while it is written to, leaves an older client beside it alone,
//! accepts only the release that was signed, and finds the engine it was packaged with.
//!
//! The release documents are the ones `scripts/native-package` writes, made here by the same code and
//! read by the native verifier. What only a real candidate can show is checked by
//! `scripts/native-package/verify-candidate.ts`. `scripts/native-architecture/g10.ts` reads this file
//! for its proofs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::thread;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, ManualClock};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_desktop::application::{BackgroundPlan, BackgroundResume};
use codepuppy_desktop::{DesktopHost, PlatformWriteHardening, Surface, WindowShell};
use codepuppy_platform::fence::{UiRestrictions, job_limit};
use codepuppy_platform::release_manifest::{
    ArtifactPlatform, ReleaseVersion, UpdateExpectation, observe_file, release_channel_of,
};
use codepuppy_platform::{
    ELECTRON_DATA_DIRS, Ed25519Verifier, ReleaseManifestV1, ReleaseTrustRootV1, ReleaseVerifyError,
    RootPreparationError, WINDOWS_LAUNCHER_DESCRIPTOR, WindowsFenceInput, WindowsLauncherDescriptor,
    build_windows_fence, native_data_dir, owner_only_effective, prepare_channel_root, verify_release_manifest,
    windows_owner_only_acl_args,
};
use codepuppy_storage::packages_db::{PackagesDb, PackagesDbError, TxOp};
use codepuppy_storage::resolve_data_layout;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use packages::{definition, install, repo};
use serde_json::{Value, json};
use support::*;

/// Opens a headless window on `surface` and waits until what the start brings back is there.
fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Every file below `root` with its bytes, by its path from there.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                files.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// Ends the writer of a scope with the scope, also when an assertion fails in it.
struct StopAtEnd<'a>(&'a AtomicBool);

impl Drop for StopAtEnd<'_> {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}

/// The ledger of `layout`, as the desktop opens it.
fn ledger_at(layout: &ResolvedDataLayout) -> PackagesDb {
    PackagesDb::open(layout, Arc::new(PlatformWriteHardening)).unwrap()
}

fn layout_at(channel: BuildChannel, root: &Path) -> DataRootLayout {
    DataRootLayout { channel, root: DataRoot::new(root.to_path_buf()).unwrap() }
}

/// A computer whose data root of `channel` lies where the operating system puts it, below `support`. It goes
/// with `support`, and not with the world.
fn world_beside(name: &str, channel: BuildChannel, support: &Path) -> World {
    let mut world = World::new(name);
    let root = TempRoot::borrowed(support.join(native_data_dir(channel)), channel);
    world.engine = Engine::start(&root.path);
    world.root = root;
    world
}

/// What an older client left behind: its preferences, a sign-in and a scheduled task.
fn older_client(root: &Path) {
    write(&root.join("default.dat"), br#"{"settings.v3":"{\"appearance\":{\"fontSize\":22}}"}"#);
    write(&root.join("settings.json"), br#"{"ui":{"appearance":{"fontSize":22}}}"#);
    write(&root.join("credentials/auth.json"), br#"{"v":1,"enc":"b2xkZXItY2xpZW50LXNpZ24taW4="}"#);
    write(&root.join("credentials/byok-keys.json"), br#"{"deepseek":"older-client-key"}"#);
}

/// Only the owner can use `path`, whatever this system calls that.
fn assert_owner_only(path: &Path) {
    assert_ne!(owner_only_effective(path).unwrap(), Some(false), "{path:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let found = std::fs::metadata(path).unwrap();
        assert_eq!(found.permissions().mode() & 0o777, if found.is_dir() { 0o700 } else { 0o600 }, "{path:?}");
    }
}

// ── 1. a clean data root ────────────────────────────────────────────────────────────────────

/// AC-16, AC-21: on a computer that has an older client, every channel starts as on a new one. Its
/// first run shows the defaults, creates only a root of its own that nobody else can read, and takes
/// nothing from `default.dat`, not even from one that lies in its own root.
#[test]
fn every_channel_starts_on_a_clean_owner_only_root_of_its_own() {
    let computer = TempRoot::new("g10-channels", BuildChannel::Dev);
    for electron in ELECTRON_DATA_DIRS {
        older_client(&computer.path.join(electron));
    }
    let before = tree(&computer.path);
    let mut roots = Vec::new();
    for channel in BuildChannel::ALL {
        let world = world_beside("g10-first-run", channel, &computer.path);
        let root = world.root.path.clone();
        assert!(!root.exists(), "{channel:?} has not run yet");
        prepare_channel_root(&world.root.layout()).unwrap();
        let stray = br#"{"settings.v3":"{\"appearance\":{\"fontSize\":22}}"}"#;
        write(&root.join("default.dat"), stray);

        let host = world.start();
        let mut rt = window(&host, Surface::Settings);
        assert_eq!(host.presented(id_of(&rt)).unwrap().font_size, 14, "{channel:?}: a first run");
        assert_eq!(host.account_snapshot().unwrap().account, None, "{channel:?}: nobody is signed in");
        press(&mut rt, "settings/tab-general");
        press(&mut rt, "settings/followup-steer");
        go(&mut rt, Surface::Account);
        sign_in(&world, &mut rt, "account/sign-in", "acct_a");
        host.shutdown(PATIENCE);
        drop((rt, host));

        let made = tree(&root);
        let layout = resolve_data_layout(&world.root.layout()).unwrap();
        for key in [LayoutKey::Settings, LayoutKey::Auth] {
            assert!(layout.path(key).is_file(), "{channel:?}: {key:?} is saved: {:?}", made.keys());
            assert_owner_only(layout.path(key));
        }
        assert_owner_only(&root);
        // The four layers, and the file that was put there: it was not read, moved or changed.
        let layers = ["settings.json", "config.jsonc", "credentials", "state", "cache", "runtimes"];
        let outside = |file: &&String| !layers.contains(&file.split('/').next().unwrap()) && *file != "default.dat";
        assert_eq!(made.keys().filter(outside).collect::<Vec<_>>(), Vec::<&String>::new(), "{channel:?}");
        assert_eq!(made["default.dat"], stray);
        assert!(!made.keys().any(|file| file.starts_with("state/ui/")), "{channel:?}: {:?}", made.keys());
        std::fs::remove_file(root.join("default.dat")).unwrap();
        roots.push((root, world));
    }
    assert_eq!(roots.iter().map(|(root, _)| root).collect::<std::collections::BTreeSet<_>>().len(), 3);
    for electron in ELECTRON_DATA_DIRS {
        let inside = layout_at(BuildChannel::Prod, &computer.path.join(electron));
        assert_eq!(prepare_channel_root(&inside), Err(RootPreparationError::ElectronRoot(electron)));
    }
    for (root, world) in roots {
        drop(world);
        std::fs::remove_dir_all(root).unwrap();
    }
    assert_eq!(tree(&computer.path), before, "the older clients are as they were");
}

/// E2: on Windows the same files belong to their owner through an access list, an engine ends with its
/// host through a job it cannot leave, and the program that is started is a small one that names its
/// library. These are the contracts; no Windows computer takes part in this test.
#[test]
fn the_windows_side_of_a_root_an_engine_and_a_launcher_is_the_owners_alone() {
    let root = PathBuf::from(r"C:\Users\a\AppData\Roaming").join(native_data_dir(BuildChannel::Prod));
    let owned = ["credentials", "settings.json"].map(|name| PathBuf::from(format!(r"{}\{name}", root.display())));
    let input = WindowsFenceInput {
        active_process_limit: Some(64),
        ui_restrictions: UiRestrictions::HANDLES.union(UiRestrictions::EXIT_WINDOWS),
        inherited_environment: [("PATH", r"C:\Windows"), ("ELECTRON_RUN_AS_NODE", "1"), ("SECRET", "x")]
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .to_vec(),
        environment_allowlist: vec![String::from("Path")],
        environment_overrides: vec![(OsString::from("HTTPS_PROXY"), OsString::from("http://127.0.0.1:1"))],
        owner_only_paths: owned.to_vec(),
    };
    let fence = build_windows_fence(&input).unwrap();
    assert_eq!(fence.job_limit_flags, job_limit::KILL_ON_JOB_CLOSE | job_limit::ACTIVE_PROCESS, "and no way out");
    let names: Vec<_> = fence.environment.iter().map(|(name, _)| name.to_str().unwrap()).collect();
    assert_eq!(names, ["HTTPS_PROXY", "PATH"]);
    assert_eq!(fence.owner_only_acl_commands, owned.clone().map(|path| windows_owner_only_acl_args(&path)));
    for (command, path) in fence.owner_only_acl_commands.iter().zip(&owned) {
        let words: Vec<_> = command.iter().map(|word| word.to_str().unwrap()).collect();
        assert_eq!(words[0], path.to_str().unwrap());
        assert!(words.contains(&"/inheritance:r"), "nothing comes from the folder above: {words:?}");
        let granted: Vec<_> = words.iter().filter(|word| word.contains(":(") || word.contains(":F")).collect();
        assert_eq!(granted.len(), 1, "one account and no other: {words:?}");
    }

    let descriptor =
        |library: &str| json!({ "schemaVersion": 1, "library": library, "entryPoint": "codepuppy_desktop_main" });
    let launcher =
        WindowsLauncherDescriptor::parse(descriptor("codepuppy_desktop.dll").to_string().as_bytes()).unwrap();
    let folder = Path::new("app");
    assert_eq!(launcher.library_in(folder), folder.join("codepuppy_desktop.dll"));
    for outside in [r"..\other.dll", r"C:\other.dll", "../other.dll", "codepuppy.exe", ""] {
        assert!(WindowsLauncherDescriptor::parse(descriptor(outside).to_string().as_bytes()).is_err(), "{outside}");
    }
}

// ── 2. the ledger ───────────────────────────────────────────────────────────────────────────

/// AC-21, E2: while another connection commits one change after the other and a third is in the middle
/// of one, every backup is a whole ledger: its own check passes and each package in it is there with all
/// that was committed with it. A damaged ledger is neither backed up nor opened, and a damaged backup is
/// not restored.
#[test]
fn a_ledger_in_use_is_backed_up_whole_and_a_damaged_one_is_refused() {
    let root = TempRoot::new("g10-backup", BuildChannel::Dev);
    let layout = resolve_data_layout(&root.layout()).unwrap();
    let at = UtcTimestamp::from_epoch_millis(NOW);
    let ledger = ledger_at(&layout);
    ledger.recover_incomplete_transactions(at).unwrap();
    let writing = ledger_at(&layout);
    writing.recover_incomplete_transactions(at).unwrap();
    let unfinished = ledger_at(&layout);
    unfinished.recover_incomplete_transactions(at).unwrap();
    let _in_flight = unfinished.begin(TxOp::Install, at).unwrap();

    let (committed, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let copies = thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                let package = install(&definition(&format!("kit-{:04}", committed.load(SeqCst))), false, true);
                let prepared = writing.begin(TxOp::Install, at).unwrap();
                writing.finish(writing.install_package_tx(&prepared, &package, at).unwrap(), at).unwrap();
                committed.fetch_add(1, SeqCst);
            }
        });
        let _stop = StopAtEnd(&stop);
        (0..4)
            .map(|_| {
                let before = committed.load(SeqCst);
                while committed.load(SeqCst) < before + 3 {
                    thread::yield_now();
                }
                let known = committed.load(SeqCst);
                (known, ledger.backup(at).unwrap(), committed.load(SeqCst))
            })
            .collect::<Vec<_>>()
    });
    ledger.integrity_check().unwrap();
    for (at_least, copy, at_most) in &copies {
        assert_owner_only(copy);
        let restored = TempRoot::new("g10-restored", BuildChannel::Dev);
        let elsewhere = resolve_data_layout(&restored.layout()).unwrap();
        write(elsewhere.path(LayoutKey::PackagesDb), &std::fs::read(copy).unwrap());
        let whole = ledger_at(&elsewhere);
        whole.integrity_check().unwrap();
        let packages = whole.installed_packages().unwrap();
        // One more may be committed and not counted yet.
        assert!((*at_least..=at_most + 1).contains(&packages.len()), "{at_least}..{at_most}: {}", packages.len());
        assert!(packages.iter().all(|package| package.components.len() == 3), "a package came without its parts");
    }

    // A backup whose bytes changed on the disk replaces nothing.
    let kept = ledger.installed_packages().unwrap();
    let (_, spoiled, _) = &copies[0];
    damage(spoiled);
    assert_eq!(ledger.restore_from_backup(spoiled), Err(PackagesDbError::Integrity));
    assert_eq!(ledger.installed_packages().unwrap(), kept);

    // Nor does a damaged ledger become a backup, or a ledger again. The last change of another connection
    // makes this one read the file and not what it remembers of it.
    let last = writing.begin(TxOp::Install, at).unwrap();
    writing.abort(&last, at).unwrap();
    assert!(writing.checkpoint().unwrap(), "everything is in the file");
    let backups = || std::fs::read_dir(layout.path(LayoutKey::Backups)).unwrap().count();
    let (file, count) = (layout.path(LayoutKey::PackagesDb), backups());
    damage(file);
    let damaged = std::fs::read(file).unwrap();
    assert_eq!(ledger.backup(at), Err(PackagesDbError::Integrity));
    assert_eq!(backups(), count, "no copy of it is left");
    drop((ledger, writing, unfinished));
    let reopened = PackagesDb::open(&layout, Arc::new(PlatformWriteHardening));
    assert_eq!(reopened.err(), Some(PackagesDbError::Integrity));
    assert_eq!(std::fs::read(file).unwrap(), damaged, "it is left for whoever can repair it");
}

/// Overwrites the pages of the database `file` behind the first one, which names its version.
fn damage(file: &Path) {
    let mut bytes = std::fs::read(file).unwrap();
    for byte in bytes.iter_mut().skip(4096) {
        *byte = 0xA5;
    }
    std::fs::write(file, bytes).unwrap();
}

// ── 3. beside an older client ───────────────────────────────────────────────────────────────

fn hourly(world: &World, id: &str, prompt: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(id).unwrap(),
        name: id.to_owned(),
        prompt: prompt.to_owned(),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: world.clock.now_utc(),
        next_due: None,
        queued: None,
    }
}

/// Installs `name` into `ledger`, with all its parts.
fn install_into(ledger: &PackagesDb, name: &str) {
    let at = UtcTimestamp::from_epoch_millis(NOW);
    let prepared = ledger.begin(TxOp::Install, at).unwrap();
    let package = install(&definition(name), false, true);
    ledger.finish(ledger.install_package_tx(&prepared, &package, at).unwrap(), at).unwrap();
}

/// The clocks reach the hour, and the operating system wakes the desktop of `world` more than once.
/// Returns the desktop once a run of its task has ended.
fn at_the_hour(world: &World) -> DesktopHost {
    world.clock.advance_millis(3_600_000);
    let host = world.start();
    let plan = BackgroundPlan { id: String::from("automations"), revision: 1 };
    let begun = || world.engine.prompts_of("写一份晨报") > 0;
    assert_eq!(host.run_background_schedule(&plan, begun), BackgroundResume::Resumed);
    let session = world.engine.session_of("写一份晨报");
    for _ in 0..3 {
        host.on_system_wake();
        host.flush_background();
    }
    world.engine.end_turn(&session);
    keep_going(world, &host, "the end of the run", |host| has_ended(host, 0));
    host
}

/// AC-16: an older client runs on the same computer, with its own sign-in, its ledger open and a task
/// that is due at the same minute. The native desktop signs in, saves, installs and runs its own task
/// once; it never runs the other's, writes none of its files and takes none of its secrets, and the
/// older client goes on writing its ledger the whole time and after.
#[test]
fn an_older_client_and_the_native_desktop_share_no_state_and_run_each_task_once() {
    let computer = TempRoot::new("g10-beside", BuildChannel::Dev);
    let older = computer.path.join(ELECTRON_DATA_DIRS[2]);
    older_client(&older);
    let at = UtcTimestamp::from_epoch_millis(NOW);
    // The published schema is the same in both, so the older ledger is made by the same code.
    let older_layout = resolve_data_layout(&layout_at(BuildChannel::Dev, &older)).unwrap();
    let theirs = ledger_at(&older_layout);
    theirs.recover_incomplete_transactions(at).unwrap();
    install_into(&theirs, "older");

    let world = world_beside("g10-native", BuildChannel::Dev, &computer.path);
    let host = world.start();
    host.upsert_automation(hourly(&world, "brief", "写一份晨报")).unwrap();
    // The older client has a task of the same id, in the same document of its own root.
    let ours = world.root.path.join("state/automations");
    for (file, bytes) in tree(&ours) {
        let text = String::from_utf8(bytes).unwrap();
        write(&older.join("state/automations").join(file), text.replace("写一份晨报", "旧端的晨报").as_bytes());
    }
    let documents = || {
        let mut files = tree(&older);
        files.retain(|name, _| !name.starts_with("state/packages.db"));
        files
    };
    let before = documents();
    assert!(before.keys().any(|name| name.starts_with("state/automations/")), "{:?}", before.keys());

    let (stop, written) = (AtomicBool::new(false), AtomicUsize::new(0));
    thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                install_into(&theirs, &format!("older-{}", written.fetch_add(1, SeqCst)));
            }
        });
        let _stop = StopAtEnd(&stop);
        let mut rt = window(&host, Surface::Account);
        sign_in(&world, &mut rt, "account/sign-in", "acct_native");
        go(&mut rt, Surface::Settings);
        press(&mut rt, "settings/tab-general");
        press(&mut rt, "settings/followup-steer");
        host.shutdown(PATIENCE);
        drop((rt, host));

        let host = at_the_hour(&world);
        assert_eq!(world.engine.prompts_of("写一份晨报"), 1, "its own task is sent once");
        assert_eq!(runs_of(&host).len(), 1, "its own task ran once");
        assert_eq!(world.engine.prompts_of("旧端的晨报"), 0, "the other's task is the other's");
        assert_eq!(host.account_snapshot().unwrap().account.unwrap().as_str(), "acct_native");
        host.shutdown(PATIENCE);
    });

    assert_eq!(documents(), before, "no file of the older client changed");
    let held = tree(&world.root.path);
    for secret in ["older-client-key", "b2xkZXItY2xpZW50LXNpZ24taW4=", "acme:older"] {
        let found = held.iter().find(|(_, bytes)| String::from_utf8_lossy(bytes).contains(secret));
        assert_eq!(found.map(|(name, _)| name), None, "{secret}");
    }
    // The native desktop is gone; the older client installs one more, and its ledger is sound.
    install_into(&theirs, "after");
    theirs.integrity_check().unwrap();
    assert_eq!(theirs.installed_packages().unwrap().len(), written.load(SeqCst) + 2);
    world.nothing_left_this_computer();
    go_on_working_in_a_shared_home();
}

/// A home that this test did not make is somebody's: nothing starts in one that the script did not mark as
/// its own throwaway, and what lies in one stays when the test lets go of it, also after a failure.
#[test]
fn a_home_of_someone_else_is_neither_used_nor_removed() {
    let theirs = TempRoot::new("g10-theirs", BuildChannel::Dev);
    let kept = theirs.path.join("Library/Application Support").join(native_data_dir(BuildChannel::Dev));
    older_client(&kept);
    let before = tree(&theirs.path);
    assert!(!before.is_empty());

    let refused = std::panic::catch_unwind(|| shared_support(&theirs.path)).unwrap_err();
    assert!(refused.downcast_ref::<String>().unwrap().contains(SANDBOX_MARK), "it says what is missing");
    drop(world_beside("g10-borrowed", BuildChannel::Dev, kept.parent().unwrap()));
    assert_eq!(tree(&theirs.path), before, "letting go of it removes nothing");
    let failed = std::panic::catch_unwind(|| {
        let _world = world_beside("g10-borrowed", BuildChannel::Dev, kept.parent().unwrap());
        std::panic::panic_any("the work in it fails");
    });
    assert!(failed.is_err());
    assert_eq!(tree(&theirs.path), before, "nor does a failure");

    write(&theirs.path.join(SANDBOX_MARK), b"");
    assert_eq!(shared_support(&theirs.path), kept.parent().unwrap());
}

/// Names the home that `scripts/native-package/verify-coexistence.ts` shares with a running older client.
const SHARED_HOME: &str = "CODEPUPPY_COEXISTENCE_HOME";
/// The file that script puts into the home it made for one run and removes afterwards.
const SANDBOX_MARK: &str = ".codepuppy-coexistence-sandbox";
/// Begins each line that says what the desktop has done so far.
const TRACE: &str = "T09-TRACE ";

/// Where the operating system puts the data of applications in the shared `home`, which has to carry the mark.
fn shared_support(home: &Path) -> PathBuf {
    assert!(home.join(SANDBOX_MARK).is_file(), "{home:?} has no {SANDBOX_MARK}: it is not a home of the script");
    home.join("Library/Application Support")
}

/// In the home of `SHARED_HOME` the desktop starts as on a new computer, runs its due task once and goes on
/// saving settings and installing packages, until the script ends it in the middle of that. The script
/// looks at both clients; without one this is a home of its own and a few changes.
fn go_on_working_in_a_shared_home() {
    let shared = std::env::var_os(SHARED_HOME).map(|home| shared_support(Path::new(&home)));
    let alone = TempRoot::new("g10-alone", BuildChannel::Dev);
    let world = world_beside("g10-shared", BuildChannel::Dev, shared.as_deref().unwrap_or(&alone.path));
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    assert_eq!(host.presented(id_of(&rt)).unwrap().font_size, 14, "a first run");
    assert_eq!(host.account_snapshot().unwrap().account, None, "nobody is signed in");
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_native");
    host.upsert_automation(hourly(&world, "brief", "写一份晨报")).unwrap();
    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = at_the_hour(&world);
    let ledger = ledger_at(&resolve_data_layout(&world.root.layout()).unwrap());
    ledger.recover_incomplete_transactions(UtcTimestamp::from_epoch_millis(NOW)).unwrap();
    let mut rt = window(&host, Surface::Settings);
    press(&mut rt, "settings/tab-appearance");
    // To a size that neither client begins with.
    (14..20).for_each(|_| press(&mut rt, "settings/font-size-increase"));
    // Bounded, so nothing goes on without the script.
    for change in 1..=if shared.is_some() { 2_000 } else { 3 } {
        let (button, size) =
            if change % 2 == 1 { ("settings/font-size-increase", 21) } else { ("settings/font-size-decrease", 20) };
        press(&mut rt, button);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, size);
        install_into(&ledger, &format!("native-{change}"));
        assert_eq!(ledger.installed_packages().unwrap().len(), change);
        let runs = (world.engine.prompts_of("写一份晨报"), runs_of(&host).len());
        assert_eq!(runs, (1, 1), "its own task ran once");
        println!("{TRACE}{}", json!({ "pid": std::process::id(), "change": change, "fontSize": size, "runs": runs.1 }));
        if shared.is_some() {
            thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    host.shutdown(PATIENCE);
    world.nothing_left_this_computer();
}

// ── 4. the release ──────────────────────────────────────────────────────────────────────────

/// What the packaging scripts make, for a small release of both systems signed with a key of this run,
/// in the folder of `args[0]`. The bill is made twice, from inputs in another order.
const RELEASE: &str = r#"
import { generateKeyPairSync, createHash } from "node:crypto"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
const [scripts, out] = process.argv.slice(-2)
const { artifact, feedName, testTrust, updaterFeed, writeRelease, feedBridgeProblems, releaseProblems } = await import(join(scripts, "release.ts"))
const { buildSbom, checkSbom } = await import(join(scripts, "sbom.ts"))
const publishedAt = "2026-12-21T00:00:00.000Z"
const sha256 = (text) => createHash("sha256").update(text).digest("hex")
mkdirSync(out, { recursive: true })
const make = (name, platform, arch, kind) => {
  writeFileSync(join(out, name), `the bytes of ${name}`)
  return artifact(join(out, name), platform, arch, kind)
}
const files = ["sidecar.js", "engine.mjs", "node/bin/node"].map((path) => ({ path, bytes: path.length, sha256: sha256(path) }))
const bill = (runtimeFiles) => ({
  name: "CodePuppyNative", version: "0.4.0", channel: "dev", timestamp: publishedAt,
  cargoLock: readFileSync(join(scripts, "../../codepuppy-desktop/Cargo.lock"), "utf8"),
  runtime: { schemaVersion: 2, version: "0.4.0", buildId: "native267", sdkMode: "ts", sourceCommit: "0".repeat(40), node: "24.24.0", engine: "2.6.7", files: runtimeFiles },
})
const [sbom, again] = [buildSbom(bill(files)), buildSbom(bill(files.toReversed()))]
const artifacts = [
  make("codepuppy-mac-arm64.dmg", "darwin", "arm64", "installer"),
  make("codepuppy-mac-arm64.zip", "darwin", "arm64", "updater-archive"),
  make("codepuppy-win-x64.exe", "win32", "x64", "installer"),
]
const unsigned = ({ filename, sha256 }) => ({ filename, sha256, status: "NotSigned", signed: false, publisher: null, thumbprint: null })
const windowsFacts = { schema: "codepuppy.release.windows-signing-facts.v1", channel: "dev", collectedAt: publishedAt, artifacts: [unsigned(artifacts[2])] }
const macSigning = { signed: false, identity: null, teamId: null, notarized: false, stapled: false }
const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" })
writeRelease({ out, channel: "dev", version: "0.4.0", publishedAt, artifacts, sbom, macSigning, windowsFacts, privateKey })
const trust = testTrust(privateKey, "2026-12-01T00:00:00.000Z")
writeFileSync(join(out, "trust.json"), JSON.stringify(trust))
const bridge = Object.fromEntries(["darwin", "win32"].map((platform) => {
  const own = artifacts.filter((entry) => entry.platform === platform)
  const problems = (feed, installed) => feedBridgeProblems({ feed, platform, artifacts: own, installed })
  const feed = readFileSync(join(out, feedName("dev", platform)), "utf8")
  const other = updaterFeed({ version: "0.4.0", releaseDate: publishedAt, artifacts: [{ ...own.at(-1), size: 1 }] })
  return [platform, { file: feedName("dev", platform), older: problems(feed, "0.3.10"), same: problems(feed, "0.4.0"), other: problems(other) }]
}))
const now = new Date(publishedAt)
const shortened = bill(files.slice(1))
console.log(JSON.stringify({
  identical: sbom === again, sbomProblems: checkSbom(sbom, bill(files)), shortened: checkSbom(sbom, shortened).length + checkSbom(buildSbom(shortened), bill(files)).length,
  release: releaseProblems(out, trust, now), bridge,
}))
"#;

/// AC-02, AC-21, E2: the documents of a release as the packaging scripts write them. The native
/// verifier accepts exactly these bytes under this key, and refuses one changed byte, another key, a key
/// or a manifest that was withdrawn; the bill of materials is the same whenever it is made; and the feed
/// offers a client that updates itself today a newer version it can install.
#[test]
fn a_release_is_accepted_only_as_it_was_signed_and_today_s_client_can_update_to_it() {
    let folder = TempRoot::new("g10-release", BuildChannel::Dev);
    let scripts = repo().join("scripts/native-package");
    let made = Command::new("bun").arg("--eval").arg(RELEASE).arg(&scripts).arg(&folder.path).output();
    let made = made.expect("the packaging scripts run on bun");
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let said: Value = serde_json::from_slice(&made.stdout).unwrap();
    assert_eq!((&said["identical"], &said["sbomProblems"]), (&json!(true), &json!([])));
    assert_eq!(said["shortened"], json!(2), "a bill that lacks a file, and one with a file nobody packaged");
    assert_eq!(said["release"], json!([]));
    for (platform, file) in [("darwin", "latest-mac.yml"), ("win32", "latest.yml")] {
        let bridge = &said["bridge"][platform];
        assert_eq!((&bridge["file"], &bridge["older"]), (&json!(file), &json!([])));
        assert_eq!(bridge["same"].as_array().unwrap().len(), 1, "it offers nothing to who has it: {bridge}");
        assert!(!bridge["other"].as_array().unwrap().is_empty(), "another file of that name is none: {bridge}");
    }

    let read = |name: &str| std::fs::read(folder.path.join(name)).unwrap();
    let bytes = read("codepuppy-release-manifest.json");
    let signature = String::from_utf8(read("codepuppy-release-manifest.json.sig")).unwrap();
    let trust: Value = serde_json::from_slice(&read("trust.json")).unwrap();
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW));
    let verify = |bytes: &[u8], trust: &Value| -> Result<ReleaseManifestV1, ReleaseVerifyError> {
        let trust = ReleaseTrustRootV1::parse(trust.to_string().as_bytes()).unwrap();
        verify_release_manifest(bytes, &signature, &trust, &Ed25519Verifier, &clock)
    };
    let manifest = verify(&bytes, &trust).unwrap();
    let version = |text| ReleaseVersion::parse(text).unwrap();
    let expected = |channel| UpdateExpectation {
        channel: release_channel_of(channel),
        repository: String::from("impharaon/alpha-code"),
        installed: version("0.3.10"),
        offered: version("0.4.0"),
    };
    manifest.admit_update(&expected(BuildChannel::Dev)).unwrap();
    assert!(manifest.admit_update(&expected(BuildChannel::Prod)).is_err(), "an update of another channel");
    let zip = "codepuppy-mac-arm64.zip";
    let staged = observe_file(&folder.path.join(zip)).unwrap();
    manifest.verify_staged_artifact(zip, ArtifactPlatform::Darwin, &staged).unwrap();
    write(&folder.path.join(zip), b"the bytes of something else");
    let swapped = observe_file(&folder.path.join(zip)).unwrap();
    assert!(manifest.verify_staged_artifact(zip, ArtifactPlatform::Darwin, &swapped).is_err());

    // Still the same document to a reader of JSON, and not the bytes that were signed.
    let mut spaced = bytes.clone();
    spaced.push(b'\n');
    assert_eq!(verify(&spaced, &trust), Err(ReleaseVerifyError::SignatureInvalid));
    let renamed = String::from_utf8(bytes.clone()).unwrap().replace("0.4.0", "0.4.1");
    assert_eq!(verify(renamed.as_bytes(), &trust), Err(ReleaseVerifyError::SignatureInvalid));

    let mut revoked = trust.clone();
    revoked["keys"][0]["status"] = json!("revoked");
    assert_eq!(verify(&bytes, &revoked), Err(ReleaseVerifyError::SigningKeyRevoked));
    let mut withdrawn = trust.clone();
    let digest = Sha256Digest::hash_bytes(&bytes).to_hex();
    withdrawn["revokedManifests"] =
        json!([{ "sha256": digest, "reason": "withdrawn", "revokedAt": "2026-12-21T12:00:00.000Z" }]);
    assert!(matches!(verify(&bytes, &withdrawn), Err(ReleaseVerifyError::ManifestRevoked { .. })));
    // The published trust knows nothing of a key made for a test.
    let published = std::fs::read(repo().join("docs/contracts/desktop-release-manifest.trust.json")).unwrap();
    let published: Value = serde_json::from_slice(&published).unwrap();
    assert_eq!(verify(&bytes, &published), Err(ReleaseVerifyError::UnknownSigningKey));
}

// ── 5. the engine of the package ────────────────────────────────────────────────────────────

/// Puts an engine that answers the engine's protocol and says it is `build` into `runtimes`, on the Node of
/// this computer.
fn install_engine(runtimes: &Path, build: &str) {
    let source = repo().join("codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
    let engine = runtimes.join("engine");
    let mark = format!("globalThis[Symbol.for('codepuppy.engine.build')] = {{ buildId: '{build}', sdkMode: 'ts' }}\n");
    write(&engine.join("sidecar.js"), (mark + &std::fs::read_to_string(source).unwrap()).as_bytes());
    write(&engine.join("package.json"), br#"{ "type": "module" }"#);
    for named in ["codepuppy-fence/codepuppy_fence.node", "codepuppy-ext/server.js", "office-mcp/tools.json"] {
        write(&engine.join(named), b"{}");
    }
    let (node, own) = (ask_node("process.execPath"), engine.join(NODE));
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&node, &own).unwrap();
    #[cfg(windows)]
    std::fs::copy(&node, &own).unwrap();
}

/// What the Node of this computer says about itself.
fn ask_node(what: &str) -> String {
    let said = Command::new("node").args(["-p", what]).output().expect("an engine runs on node");
    String::from_utf8(said.stdout).unwrap().trim().to_owned()
}

/// The Node of an installed engine, below its folder.
const NODE: &str = if cfg!(windows) { "node/node.exe" } else { "node/bin/node" };

/// An engine of another build in the data root of an installed program. Its Node is none: it says that it
/// ran, in the file that is returned, and ends.
fn leave_another_engine(runtimes: &Path) -> PathBuf {
    install_engine(runtimes, "another");
    let (node, ran) = (runtimes.join("engine").join(NODE), runtimes.join("it-ran"));
    std::fs::remove_file(&node).unwrap();
    write(&node, format!("#!/bin/sh\n: > '{}'\nexit 9\n", ran.display()).as_bytes());
    #[cfg(unix)]
    std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    ran
}

/// AC-02, AC-21: the real program in an application folder runs the Node and the engine it was packaged with
/// on a data root that holds none, without a variable or a folder of a developer, and ends them again. A
/// whole engine that lies in its data root is not started, neither beside its own nor in place of a part
/// that is gone, and it says which part that is.
#[test]
fn a_packaged_desktop_runs_the_engine_of_its_own_bundle_and_no_other() {
    let folder = TempRoot::new("g10-bundle", BuildChannel::Dev);
    // A macOS application folder, and the flat one of the other systems.
    let (programs, runtimes) = if cfg!(target_os = "macos") {
        let contents = folder.path.join("Applications/Code Puppy.app/Contents");
        (contents.join("MacOS"), contents.join("Resources/runtimes"))
    } else {
        let flat = folder.path.join("Code Puppy");
        write(&flat.join(WINDOWS_LAUNCHER_DESCRIPTOR), b"{}");
        (flat.clone(), flat.join("runtimes"))
    };
    let built = Path::new(env!("CARGO_BIN_EXE_codepuppy-desktop"));
    let program = programs.join(built.file_name().unwrap());
    std::fs::create_dir_all(&programs).unwrap();
    std::fs::copy(built, &program).unwrap();
    let home = folder.path.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let root = home.join("data-root");
    let start = || -> Output {
        let mut command = Command::new(&program);
        home::live_in(command.env_clear(), &home).current_dir(&home);
        command.arg("--engine-smoke").arg("--data-root").arg(&root).output().unwrap()
    };
    let refused = |code: &str| {
        let output = start();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success() && said.contains(&format!(": {code}")), "{code}: {output:?}");
    };
    let runs_its_own = || {
        let output = start();
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{said}{}", String::from_utf8_lossy(&output.stderr));
        let as_it_says =
            format!("engine-smoke version=2.2.5 build=packaged sdk=ts node={} pid=", ask_node("process.versions.node"));
        assert!(said.starts_with(&as_it_says) && said.contains(" stopped=true "), "{said}");
        #[cfg(unix)]
        {
            let pid = said.split_once("pid=").unwrap().1.split(' ').next().unwrap();
            let left = Command::new("/bin/ps").args(["-p", pid, "-o", "pid="]).output().unwrap();
            assert!(left.stdout.is_empty(), "the engine is gone");
        }
        let (program, entry) = said.trim().split_once("program=").unwrap().1.split_once(" entry=").unwrap();
        for (used, own) in [(program, NODE), (entry, "sidecar.js")] {
            let own = runtimes.join("engine").join(own);
            assert_eq!(std::fs::canonicalize(used).unwrap(), std::fs::canonicalize(own).unwrap());
        }
    };

    refused("engine-not-installed");
    install_engine(&runtimes, "packaged");
    runs_its_own();
    assert!(!root.join("runtimes/engine/sidecar.js").exists(), "it runs where it lies");

    let ran = leave_another_engine(&root.join("runtimes"));
    runs_its_own();

    // With a part of its own gone it does not fall back to the other one.
    let parts = [
        (NODE, "engine-node-missing"),
        ("sidecar.js", "engine-files-missing"),
        ("codepuppy-ext/server.js", "engine-files-missing"),
    ];
    for (part, code) in parts {
        let (lies, aside) = (runtimes.join("engine").join(part), folder.path.join("aside"));
        std::fs::rename(&lies, &aside).unwrap();
        refused(code);
        std::fs::rename(&aside, &lies).unwrap();
    }
    runs_its_own();
    assert!(!ran.exists(), "the Node of the data root was started");
}
