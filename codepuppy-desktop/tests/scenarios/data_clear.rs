//! Scenario: a clear a window pressed for, beside everything else that goes on in Production. What is
//! saved, or who signs in, while the data root is emptied goes with it, on the disk and in every window;
//! the first choice made afterwards is saved like any other; and a clear that did not finish says so to
//! the window that asked, whoever is signed in by then, and finishes when it is asked for again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_account::AuthState;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec};
use codepuppy_contracts::entities::{AccountEpoch, AutomationId, CanonicalDirectory, SessionId, WindowId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::ResourceLease;
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_desktop::application::{ClearLeftBehind, ClearWriterKind};
use codepuppy_desktop::bindings::dialog::{CLEAR_CONFIRM_KEY, CLEAR_CREDENTIALS_KEY};
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{
    AccountEpochSink, CompositionProfile, DesktopHost, HostError, LinkOutcome, Surface, UserFiles,
};
use codepuppy_platform::web_surface::{BackendOperation, EpochWipeReport, WalletOwner};
use codepuppy_platform::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor};
use codepuppy_session::AttachmentRef;
use codepuppy_ui::frame::{SIDEBAR_EDGE_KEY, SIDEBAR_KEY};
use codepuppy_ui::host::{Ime, Key, Mods};
use codepuppy_workspace::{ClearAbortReason, ClearLevel, ClearPhase, ClearSubsystem, MEMORY_CONTEXT_DIR};
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::FeatureAction as ConversationAction;
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::{CustomProviderField, FeatureAction as ModelsAction, PickerAction};
use feature_settings::FeatureAction as SettingsAction;
use feature_workspace::FeatureAction as WorkspaceAction;
use production::*;
use support::*;

const SUBJECT: &str = "acct_user_1";
/// What a window shows when app data or wallet state stayed behind.
const DATA_STAYED: HostError = HostError::ClearStayed(ClearLeftBehind {
    data: true,
    credentials: false,
    connectors: false,
    wallet: false,
    wakes: false,
});
const WALLET_STAYED: HostError = HostError::ClearStayed(ClearLeftBehind {
    data: false,
    credentials: false,
    connectors: false,
    wallet: true,
    wakes: false,
});

fn hourly_brief(outside: &Outside) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("写一份晨报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: outside.clock.now_utc(),
        next_due: None,
    }
}

/// Terminals that run nothing. A shutdown leaves `left`; one that finds `told` waits for the test first.
/// After the one that finds `returns`, another one runs that does not end.
#[derive(Default)]
struct Terminals {
    left: AtomicUsize,
    returns: AtomicBool,
    /// How many shutdowns began.
    looks: AtomicUsize,
    told: Mutex<Option<Receiver<()>>>,
}

impl PtySupervisor for Terminals {
    fn open(&self, lease: &ResourceLease, _: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
        Ok(PtySessionHandle::from(lease))
    }

    fn write(&self, _: PtySessionHandle, _: &[u8]) -> Result<(), PtyError> {
        Err(PtyError::UnknownSession)
    }

    fn resize(&self, _: PtySessionHandle, _: PtySize) -> Result<(), PtyError> {
        Err(PtyError::UnknownSession)
    }

    fn take_output(&self, _: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
        Err(PtyError::UnknownSession)
    }

    fn release(&self, _: PtySessionHandle, _: Duration) -> Result<(), PtyError> {
        Ok(())
    }

    fn shutdown(&self, _: Instant) -> usize {
        let told = self.told.lock().unwrap().take();
        self.looks.fetch_add(1, Ordering::SeqCst);
        if let Some(told) = told {
            told.recv().expect("the test lets the terminals end");
        }
        let left = self.left.load(Ordering::SeqCst);
        if self.returns.swap(false, Ordering::SeqCst) {
            self.left.store(1, Ordering::SeqCst);
        }
        left
    }
}

/// What the pages of the wallet store with the system, outside the data root. As in Production those of whoever
/// is signed in stay.
struct WalletPages {
    /// The folder in the data root that is theirs, and whether it was there as they were to be removed.
    partitions: PathBuf,
    is_before: AtomicBool,
    stored: Mutex<BTreeSet<&'static str>>,
    /// Somebody the pages belong to is signed in.
    is_owned: AtomicBool,
    /// The system does not remove them now.
    refuses: AtomicBool,
    /// It takes them away only once this was told.
    waits: Mutex<Option<Receiver<()>>>,
}

impl AccountEpochSink for WalletPages {
    fn account_epoch_changed(&self, _: AccountEpoch, owner: WalletOwner) -> EpochWipeReport {
        self.is_owned.store(owner.account().is_some(), Ordering::SeqCst);
        EpochWipeReport::default()
    }

    fn wipe_ended_epochs(&self) -> EpochWipeReport {
        let told = self.waits.lock().unwrap().take();
        if let Some(told) = told {
            told.recv().ok();
        }
        let mut stored = self.stored.lock().unwrap();
        if stored.is_empty() || self.is_owned.load(Ordering::SeqCst) {
            return EpochWipeReport::default();
        }
        if self.refuses.load(Ordering::SeqCst) {
            self.is_before.fetch_or(self.partitions.exists(), Ordering::SeqCst);
            return EpochWipeReport { failures: vec![BackendOperation::WipePartition], ..EpochWipeReport::default() };
        }
        stored.clear();
        EpochWipeReport::default()
    }
}

type Drawn = codepuppy_ui::host::Runtime<codepuppy_desktop::WindowShell>;

/// The Production host of `root` with `terminals` and a window on the settings, once everything the data
/// root holds was restored.
fn start(outside: &Outside, root: &TempRoot, terminals: &Arc<Terminals>) -> (DesktopHost, WindowId, Drawn) {
    start_with(outside, root, terminals, UserFiles::default())
}

fn start_with(
    outside: &Outside,
    root: &TempRoot,
    terminals: &Arc<Terminals>,
    user_files: UserFiles,
) -> (DesktopHost, WindowId, Drawn) {
    let mut composed = outside.compose(root, CompositionProfile::Production).unwrap();
    composed.environment.pty = Some(terminals.clone());
    composed.environment.user_files = user_files;
    let host = composed.desktop_host(outside.config());
    let (window, rt) = open_drawn(&host, Surface::Settings);
    after_the_warm_up(&host, outside);
    (host, window, rt)
}

fn is_over(host: &DesktopHost) -> bool {
    matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
}

/// Whether the step that empties the data root has ended while the host has not looked since.
fn unheard_wipe(host: &DesktopHost) -> bool {
    host.runtime_diagnostics().lane_loads()["engine"].unread == 1
}

/// Presses for a data clear in `window` and waits for its end, which it returns.
fn clear(host: &DesktopHost, window: WindowId) -> ClearPhase {
    clear_of(host, window, ClearLevel::Data)
}

fn clear_of(host: &DesktopHost, window: WindowId, level: ClearLevel) -> ClearPhase {
    host.clear_as_asked(window, level).unwrap();
    poll_until(host, "the clear", is_over);
    host.clear_phase()
}

/// Presses for a data clear in `window` and stops it as it begins to remove. It goes on once what this
/// returns was told.
fn hold_the_wipe(host: &DesktopHost, window: WindowId, terminals: &Terminals) -> Sender<()> {
    hold_the_wipe_behind(host, window, terminals, || {})
}

/// The same with `meanwhile`, which is done while the clear still ends what runs.
fn hold_the_wipe_behind(
    host: &DesktopHost,
    window: WindowId,
    terminals: &Terminals,
    meanwhile: impl FnOnce(),
) -> Sender<()> {
    let mut meanwhile = Some(meanwhile);
    let (mut tell, told) = channel();
    *terminals.told.lock().unwrap() = Some(told);
    let before = terminals.looks.load(Ordering::SeqCst);
    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    // It may look at the terminals more than once before it removes anything, and does as it begins to.
    for looks in before + 1.. {
        poll_until(host, "the next step of the clear", |_| terminals.looks.load(Ordering::SeqCst) == looks);
        if matches!(host.clear_phase(), ClearPhase::Wiping { .. }) {
            break;
        }
        meanwhile.take().into_iter().for_each(|meanwhile| meanwhile());
        let (next, told) = channel();
        *terminals.told.lock().unwrap() = Some(told);
        tell.send(()).unwrap();
        tell = next;
    }
    tell
}

/// Every file below `folder` with what is in it.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten().map(Result::unwrap) {
        let path = entry.path();
        match fs::read_dir(&path) {
            Ok(_) => found.extend(files(&path)),
            Err(_) => drop(found.insert(path.clone(), fs::read(&path).unwrap_or_default())),
        }
    }
    found
}

/// Types `text` into the field `key` of the page `window` shows.
fn type_into(host: &DesktopHost, window: WindowId, key: &str, text: &str) {
    assert!(host.handle_ime(window, &Ime::Commit(text.to_owned()), Some(key)), "{key} takes no text");
}

/// Another window of `host` on `surface`, in the folder `name` beside the one the others are in.
fn window_beside(host: &DesktopHost, outside: &Outside, name: &str, surface: Surface) -> (WindowId, Drawn) {
    let (window, rt) = open_drawn(host, surface);
    go_to_folder(host, outside, window, name);
    (window, rt)
}

/// Has `window` open the folder `name` and waits until it is there.
fn go_to_folder(host: &DesktopHost, outside: &Outside, window: WindowId, name: &str) {
    let folder = fs::canonicalize(&outside.folder.path).unwrap().join(name);
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    host.workspace_action(window, WorkspaceAction::OpenDirectory { path: folder.clone() }).unwrap();
    poll_until(host, name, |host| host.chat(window).is_some_and(|chat| chat.directory.as_str() == folder));
}

/// Whether one of the lanes that write to the data root is the `lane` asked for and waits for a clear to end.
fn waits_for_the_clear(host: &DesktopHost, lane: &str) -> bool {
    host.runtime_diagnostics().lane_loads()[lane].is_held
}

fn is_empty(root: &TempRoot) -> bool {
    fs::read_dir(&root.path).map_or(0, Iterator::count) == 0
}

/// The same choice as before the clear is a new one after it, and a different one is in no conflict with
/// what is gone.
#[test]
fn the_first_choice_after_a_clear_is_saved_like_any_other() {
    let root = TempRoot::new("clear-choice", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, first, rt) = start(&outside, &root, &Arc::default());
    let second = host.open_window(Surface::Settings).window();
    let opens_with = |editor: &str| SettingsAction::SetOpenFilesWith(editor.to_owned());
    let save = |window, action| {
        host.settings_action(window, action).unwrap();
        host.flush_settings();
    };
    // Each window saves for the first time where there are no settings yet.
    save(first, SettingsAction::SetFontSize(19));
    assert!(matches!(clear(&host, first), ClearPhase::Completed { .. }) && is_empty(&root));
    save(second, opens_with("com.microsoft.VSCode"));
    assert!(matches!(clear(&host, second), ClearPhase::Completed { .. }) && is_empty(&root));

    save(first, SettingsAction::SetFontSize(19));
    let size = || host.settings_snapshot().ui.unwrap().value.appearance.font_size;
    assert_eq!(size(), 19);
    assert!(matches!(clear(&host, first), ClearPhase::Completed { .. }) && is_empty(&root));
    save(second, opens_with("com.apple.dt.Xcode"));
    let saved = host.settings_snapshot().ui.unwrap().value;
    assert_eq!((saved.appearance.font_size, saved.general.open_files_with.as_str()), (14, "com.apple.dt.Xcode"));
    drop((rt, host));
    let (reopened, _, _rt) = start(&outside, &root, &Arc::default());
    assert_eq!(reopened.settings_snapshot().ui.unwrap().value, saved);
}

/// Everything had ended, and something runs again as the clear begins to remove: nothing goes while that
/// may still write. The clear can be asked for again, and then it finishes.
#[test]
fn a_clear_that_finds_something_running_again_removes_nothing_and_can_be_repeated() {
    let root = TempRoot::new("clear-returns", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::new(Terminals { returns: AtomicBool::new(true), ..Terminals::default() });
    let (host, window, mut rt) = start(&outside, &root, &terminals);
    sign_in(&host, &outside, window, SUBJECT);
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_settings();
    host.conversation_action(window, ConversationAction::EditDraft(String::from("typed before"))).unwrap();
    let sidebar = |rt: &mut Drawn| {
        refresh(rt);
        element(rt, SIDEBAR_KEY).unwrap().rect[2]
    };
    let at_first = sidebar(&mut rt);
    tab_to(&mut rt, SIDEBAR_EDGE_KEY);
    key(&mut rt, Key::Right, Mods::NONE);
    let wider = sidebar(&mut rt);
    assert!(wider > at_first);
    let layout = root.compose().layout;
    let kept = || [LayoutKey::Settings, LayoutKey::Auth].map(|key| fs::read(layout.path(key)).ok());
    let before = kept();
    assert!(before.iter().all(Option::is_some));

    let ended = clear(&host, window);
    assert_eq!(kept(), before, "{ended:?}");
    assert!(matches!(ended, ClearPhase::Aborted { .. }), "{ended:?}");
    assert_eq!(host.job_error(window), Some(HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Terminal]))));
    assert_eq!(account_of(&host).as_deref(), Some(SUBJECT));
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 19);
    assert_eq!(host.draft(window), "typed before");
    assert_eq!(sidebar(&mut rt), wider);

    terminals.left.store(0, Ordering::SeqCst);
    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }) && is_empty(&root));
    assert_eq!(sidebar(&mut rt), at_first);
    assert_eq!(account_of(&host), None);
}

/// An engine that did not come up runs nothing. Whoever clears because of that is not kept waiting for its end.
#[test]
fn an_engine_that_could_not_start_holds_up_no_clear() {
    for level in [ClearLevel::Credentials, ClearLevel::Data] {
        let root = TempRoot::new("clear-no-engine", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let (host, window, _rt) = start(&outside, &root, &Arc::default());
        sign_in(&host, &outside, window, SUBJECT);
        pick_platform_model(&host, window);
        outside.engine.fail_next_start("engine-exited");
        press_send(&host, window, "never sent");
        poll_until(&host, "the refusal", |host| host.pending_background_jobs() == 0);
        assert_eq!(host.resource_states(ResourceKind::Engine), [RuntimeState::Degraded]);

        host.clear_as_asked(window, level).unwrap();
        poll_until(&host, "the clear", is_over);
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(account_of(&host), None);
    }
}

/// An engine that an earlier process left on the data root. It ends with the test.
#[cfg(unix)]
struct LeftBehind(std::process::Child);

#[cfg(unix)]
impl LeftBehind {
    /// One that nobody can end: it leads no tree of its own, and it is a tree that is ended.
    fn that_stays(root: &TempRoot) -> Self {
        fs::create_dir_all(&root.path).unwrap();
        let engine = std::process::Command::new("/bin/sleep").arg("600").spawn().unwrap();
        // The note a process keeps of what it started, for the next one on this data root.
        let earlier = codepuppy_platform::claim_root(&root.path).unwrap().unwrap();
        earlier.child_started(engine.id());
        drop(earlier);
        Self(engine)
    }

    fn ends(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[cfg(unix)]
impl Drop for LeftBehind {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Presses for a clear of `level` that gives up on what is left of an engine, and says so.
fn waits_for_the_engine(host: &DesktopHost, window: WindowId, level: ClearLevel) {
    host.clear_as_asked(window, level).unwrap();
    // It is given the time every engine has to end.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !is_over(host) {
        assert!(Instant::now() < deadline, "{:?}", host.clear_phase());
        host.poll_background();
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    let phase = host.clear_phase();
    assert!(matches!(&phase, ClearPhase::Aborted { reason, .. } if *reason == stopped_at), "{phase:?}");
    assert_eq!(host.job_error(window), Some(HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Engine]))));
}

/// The engine was stopped, and a container or a thread it had set going is still there. That may write whenever it
/// likes, so nothing goes before it has.
#[test]
fn what_an_engine_set_going_keeps_everything_until_it_has_gone() {
    let root = TempRoot::new("clear-outlived", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_settings();
    let before = files(&root.path);

    outside.engine.outlived.store(true, Ordering::SeqCst);
    // It is asked again, also once no engine is known any more.
    for _ in 0..2 {
        waits_for_the_engine(&host, window, ClearLevel::Data);
        assert_eq!(files(&root.path), before);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 19);
    }
    outside.engine.outlived.store(false, Ordering::SeqCst);
    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }) && is_empty(&root));
    assert_eq!(host.job_error(window), None);
}

/// An engine of a process that died cannot be ended. It may write whenever it likes, so nothing goes and the
/// window says so. Once it has gone the clear can be asked for again and finishes.
#[cfg(unix)]
#[test]
fn an_engine_left_behind_that_cannot_be_ended_keeps_everything_until_it_has_gone() {
    let root = TempRoot::new("clear-left-engine", BuildChannel::Dev);
    let mut engine = LeftBehind::that_stays(&root);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_settings();
    let before = files(&root.path);

    for level in [ClearLevel::Data, ClearLevel::Credentials] {
        waits_for_the_engine(&host, window, level);
        assert_eq!(files(&root.path), before);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 19);
    }

    engine.ends();
    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }) && is_empty(&root));
    assert_eq!(host.job_error(window), None);
}

/// What goes on by itself in the application writes nothing while a clear removes: not what engines read of
/// the memory, which follows the settings, the open folders and a clock, and not a task that is due. The
/// files the clear has removed by then stay away. The memories themselves are files of the user in their own folder,
/// which no clear touches.
#[test]
fn nothing_is_written_by_itself_while_a_clear_removes_and_the_memories_of_the_user_stay() {
    const NOTE: &str = "only for me";
    let root = TempRoot::new("clear-memory", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let theirs = TempRoot::new("clear-memory-user", BuildChannel::Dev);
    let note = theirs.path.join("Memory").join("note.md");
    write(&note, format!("---\nscope: user-private\n---\n{NOTE}\n").as_bytes());
    let terminals = Arc::<Terminals>::default();
    let user_files = UserFiles { system: None, default_folder: Some(theirs.path.clone()) };
    let (host, window, _rt) = start_with(&outside, &root, &terminals, user_files);
    let carried = root.path.join(MEMORY_CONTEXT_DIR);
    let says = |folder: &Path| files(folder).into_values().any(|bytes| String::from_utf8_lossy(&bytes).contains(NOTE));
    poll_until(&host, "the memory engines read", |_| says(&carried));
    host.upsert_automation(hourly_brief(&outside)).unwrap();
    let (other, rt) = open_drawn(&host, Surface::Settings);
    let folder = fs::canonicalize(&outside.folder.path).unwrap().join("other");
    fs::create_dir_all(&folder).unwrap();
    let opens = WorkspaceAction::OpenDirectory { path: folder.to_str().unwrap().to_owned() };
    host.workspace_action(other, opens).unwrap();
    poll_until(&host, "the other folder", |host| {
        host.chat(other).is_some_and(|chat| chat.directory.as_str().ends_with("/other"))
            && host.pending_background_jobs() == 0
    });

    let wipe = hold_the_wipe(&host, window, &terminals);
    // As far as the clear has come when these files are gone.
    fs::remove_dir_all(&carried).unwrap();
    let before = files(&root.path);
    drop(rt);
    host.close_window(other);
    outside.clock.advance_millis(3_600_000);
    // Longer than the memory is left alone for.
    let until = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < until {
        host.run_due_work();
        assert!(!says(&carried), "the private memory was written again");
        std::thread::sleep(Duration::from_millis(5));
    }
    let after = files(&root.path);
    let changed: Vec<_> = after.iter().filter(|(path, bytes)| before.get(*path) != Some(*bytes)).collect();
    assert!(changed.is_empty(), "written meanwhile: {:?}", changed.iter().map(|(path, _)| path).collect::<Vec<_>>());

    wipe.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
    host.flush_background();
    assert!(is_empty(&root));
}

/// The browser comes back while the data root is emptied: that sign-in is part of what goes, in memory as
/// on the disk.
#[test]
fn an_account_that_signs_in_while_the_data_root_is_emptied_is_gone_with_it() {
    let root = TempRoot::new("clear-sign-in", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, rt) = start(&outside, &root, &Arc::default());
    let service = host.account_service().unwrap();
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "{what} did not happen");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    poll_until(&host, "the wipe", |host| matches!(host.clear_phase(), ClearPhase::Wiping { .. }));
    // The step that empties the data root ends; the host hears of it once it looks again, which it does
    // not before the account is signed in.
    wait("the end of the wipe", &|| unheard_wipe(&host));
    host.account_action(window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    wait("the authorize page", &|| !outside.browser.opened().is_empty());
    outside.http.answer(200, &token_response(SUBJECT));
    assert_eq!(host.ingest_deep_link(&callback_link(&outside, "code-1")).unwrap(), LinkOutcome::SigningIn);
    wait("the sign-in", &|| service.snapshot().auth_state == AuthState::SignedIn);

    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
    assert_eq!((host.account_snapshot().unwrap().auth_state, published_account(&host)), (AuthState::SignedOut, None));
    host.flush_background();
    assert!(is_empty(&root), "nothing of it is written again");
    drop((rt, host));
    let (reopened, _, _rt) = start(&outside, &root, &Arc::default());
    assert_eq!(reopened.account_snapshot().unwrap().auth_state, AuthState::SignedOut);
}

/// The files are gone and the host has not heard of it when another window goes on: what it typed until the
/// wipe goes, and what it types from then on is not of the data root that went: it is kept as any text that
/// was not sent. So it is when something was saved beside, which has the data root emptied once more, and when its
/// window was closed meanwhile.
#[test]
fn what_is_typed_after_the_data_root_was_emptied_stays() {
    for (saves, closes) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = TempRoot::new("clear-typing", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let (host, window, _rt) = start(&outside, &root, &Arc::default());
        let project = TempRoot::new("clear-typing-project", BuildChannel::Dev);
        fs::create_dir_all(&project.path).unwrap();
        let project = CanonicalDirectory::new(project.path.to_string_lossy()).unwrap();
        let shell = host.open_window_in(project);
        let other = shell.window();
        let _drawn = runtime(shell, false);
        poll_until(&host, "the project", |host| host.chat(other).is_some());
        let type_in = |text: &str| host.conversation_action(other, ConversationAction::EditDraft(text.to_owned()));
        type_in("before the wipe").unwrap();
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        poll_until(&host, "the wipe", |host| matches!(host.clear_phase(), ClearPhase::Wiping { .. }));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !unheard_wipe(&host) {
            assert!(Instant::now() < deadline, "the wipe does not end");
            std::thread::yield_now();
        }
        type_in("after the wipe").unwrap();
        if closes {
            host.close_window(other);
        }
        if saves {
            host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
        }
        poll_until(&host, "the clear", is_over);
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        if !closes {
            assert_eq!(host.draft(other), "after the wipe", "saves: {saves}");
        }
        // Nothing is written again but what the next start finds in the new chat.
        let left = files(&root.path).into_iter().map(|(path, text)| (path, String::from_utf8(text).unwrap()));
        let left: Vec<_> = left.collect();
        let [(kept, text)] = left.as_slice() else { panic!("saves: {saves}, closes: {closes}: {left:?}") };
        assert!(kept.ends_with("state/drafts.json") && text.contains("after the wipe"), "{left:?}");
        assert!(!text.contains("before the wipe"), "{text}");
    }
}

/// The computer woke up and a due run is being handed to the engine, which the clear ends. The run is still
/// recorded: before anything is removed, never in the emptied data root.
#[test]
fn a_run_a_wake_was_starting_is_recorded_before_the_data_root_is_emptied_and_goes_with_it() {
    let root = TempRoot::new("clear-wake", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.give_own_model();
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    host.upsert_automation(hourly_brief(&outside)).unwrap();
    host.flush_background();
    let handing_over = outside.engine.inbox.hold();
    outside.clock.advance_millis(3_600_000);
    assert!(host.on_system_wake(), "the run is due");
    poll_until(&host, "the hand-over", |_| handing_over.entered() == 1);

    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    let pressed = Instant::now();
    poll_until(&host, "the clear goes on", |host| {
        let phase = host.clear_phase();
        assert!(matches!(phase, ClearPhase::Quiescing { .. }), "the run is still to be recorded: {phase:?}");
        outside.engine.stop_count() == 1 && pressed.elapsed() > Duration::from_millis(100)
    });
    handing_over.open();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
    host.flush_background();
    assert_eq!((handing_over.entered(), handing_over.overstayed()), (1, 0));
    assert_eq!(host.automation_snapshot().map(|automations| automations.tasks.len()), Some(0));
    assert!(is_empty(&root), "nothing of it is written again");
}

/// The account changes while the terminals are waited for, and one of them stays: nothing is removed, and
/// the window hears it although nobody is signed in any more. Asked again, the clear finishes.
#[test]
fn a_clear_that_could_not_finish_says_so_after_an_account_change_and_finishes_the_next_time() {
    let root = TempRoot::new("clear-resume", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (tell, told) = channel();
    let terminals = Arc::new(Terminals { left: AtomicUsize::new(1), ..Terminals::default() });
    let (host, window, _rt) = start(&outside, &root, &terminals);
    sign_in(&host, &outside, window, SUBJECT);
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_background();

    *terminals.told.lock().unwrap() = Some(told);
    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    sign_out(&host, window);
    assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { .. }), "{:?}", host.clear_phase());
    tell.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    let stuck = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert!(matches!(host.clear_phase(), ClearPhase::Aborted { reason, .. } if reason == stuck));
    assert_eq!(host.job_error(window), Some(HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Terminal]))));
    assert!(!is_empty(&root) && host.settings_snapshot().ui.unwrap().value.appearance.font_size == 19);

    terminals.left.store(0, Ordering::SeqCst);
    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }));
    assert!(is_empty(&root) && host.settings_snapshot().ui.unwrap().value.appearance.font_size == 14);
}

/// Something in the data root cannot be removed: the clear says that it is not done, the windows show what
/// is left, and once it can go the next clear takes it.
#[cfg(unix)]
#[test]
fn a_clear_that_left_something_behind_takes_it_the_next_time() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempRoot::new("clear-left", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_background();
    let kept = root.path.join("kept");
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join("one"), b"1").unwrap();
    let allow = |mode| fs::set_permissions(&kept, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    let ended = clear(&host, window);
    allow(0o700);
    assert!(matches!(ended, ClearPhase::Aborted { reason: ClearAbortReason::WipeFailed, .. }), "{ended:?}");
    assert_eq!(host.job_error(window), Some(DATA_STAYED));
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 14, "what went is not shown");
    assert!(kept.join("one").exists());

    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }) && is_empty(&root));
}

/// Which folder a window went to or left last is written by itself. While a clear removes, that waits: it goes
/// with what is removed, and is written when nothing was.
#[test]
fn a_folder_that_is_left_while_a_clear_removes_is_noted_only_when_nothing_went() {
    for stays in [false, true] {
        let root = TempRoot::new("clear-folder", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let terminals = Arc::<Terminals>::default();
        let (host, window, _rt) = start(&outside, &root, &terminals);
        let (other, _drawn) = window_beside(&host, &outside, "other", Surface::Settings);
        // The next start goes there. The list of all that were opened keeps it.
        let is_last = |line: &str| line.contains("\"lastActiveWorkspace\"") && line.contains("/other\"");
        let is_noted = || {
            let stored = files(&root.path).into_values();
            stored.into_iter().any(|bytes| String::from_utf8_lossy(&bytes).lines().any(is_last))
        };
        poll_until(&host, "the note of the folder", |host| is_noted() && host.pending_background_jobs() == 0);

        let wipe = hold_the_wipe(&host, window, &terminals);
        let before = files(&root.path);
        host.workspace_action(other, WorkspaceAction::CloseWorkspace).unwrap();
        poll_until(&host, "all but the clear", |host| host.pending_background_jobs() == 1);
        go_to_folder(&host, &outside, other, "third");
        host.run_due_work();
        assert!(files(&root.path) == before, "written while the clear removes");
        terminals.left.store(usize::from(stays), Ordering::SeqCst);
        wipe.send(()).unwrap();
        poll_until(&host, "the clear", is_over);
        if stays {
            assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
            // The projects are those that are open: the one that was closed is none any more.
            let open = [other, window].map(|window| host.chat(window).unwrap().directory);
            poll_until(&host, "the note of what was left", |_| {
                !is_noted() && root.compose().projects.folders() == open
            });
        } else {
            assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
            host.run_due_work();
            host.flush_background();
            assert!(is_empty(&root), "{:?}", files(&root.path).keys());
        }
    }
}

/// What a window saves as the clear begins to remove is not written beside that: it waits until the clear is over
/// with it. Then it goes with the rest, or is saved when nothing was removed.
#[test]
fn a_save_waits_for_the_clear_that_removes_and_never_lands_beside_it() {
    for stays in [false, true] {
        let root = TempRoot::new("clear-saves", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let terminals = Arc::<Terminals>::default();
        let (host, window, _rt) = start(&outside, &root, &terminals);
        let other = host.open_window(Surface::Settings).window();
        host.settings_action(window, SettingsAction::SetFontSize(18)).unwrap();
        host.flush_background();
        let settings = root.compose().layout.path(LayoutKey::Settings).to_path_buf();
        let before = fs::read(&settings).unwrap();

        let wipe = hold_the_wipe(&host, window, &terminals);
        host.settings_action(other, SettingsAction::SetFontSize(19)).unwrap();
        poll_until(&host, "the writer gets to it", |host| {
            waits_for_the_clear(host, "settings") || fs::read(&settings).unwrap() != before
        });
        assert!(fs::read(&settings).unwrap() == before, "written while the clear removes");
        terminals.left.store(usize::from(stays), Ordering::SeqCst);
        wipe.send(()).unwrap();
        poll_until(&host, "the clear", is_over);
        host.flush_background();
        let size = host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size);
        if stays {
            assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
            assert_eq!(size, Some(19));
        } else {
            assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
            assert_eq!((size, is_empty(&root)), (Some(14), true));
        }
    }
}

/// The clear finds a terminal that runs again and removes nothing. What was written, attached and chosen in a
/// chat meanwhile is there beside what it had.
#[test]
fn a_clear_that_removes_nothing_takes_nothing_that_was_done_meanwhile() {
    let root = TempRoot::new("clear-meanwhile", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::<Terminals>::default();
    let (host, window, _rt) = start(&outside, &root, &terminals);
    let (other, _drawn) = window_beside(&host, &outside, "other", Surface::Conversation);
    let act = |action| host.conversation_action(other, action).unwrap();
    let attach = |name: &str| {
        let url = format!("file:///{name}");
        let file = AttachmentRef { mime: String::new(), url, filename: Some(name.to_owned()) };
        host.attach_to_draft(other, file, None).unwrap();
    };
    act(ConversationAction::EditDraft(String::from("typed before")));
    act(ConversationAction::SelectTier(PermissionTier::FullUnsandboxed));
    attach("before.md");

    let wipe = hold_the_wipe(&host, window, &terminals);
    assert_eq!(host.draft(other), "");
    act(ConversationAction::EditDraft(String::from("typed meanwhile")));
    act(ConversationAction::SelectTier(PermissionTier::ReadOnly));
    attach("after.md");
    let model = model_key(ModelSource::Byok, BYOK, "deepseek-reasoner");
    host.models_action(other, ModelsAction::Select(model.clone())).unwrap();
    terminals.left.store(1, Ordering::SeqCst);
    wipe.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());

    let (key, kept) = (host.draft_key(other).unwrap(), host.session_snapshot());
    let draft = &kept.drafts[&key];
    let names: Vec<_> = draft.attachments.iter().filter_map(|file| file.filename.as_deref()).collect();
    assert_eq!((draft.text.as_str(), names), ("typed before\n\ntyped meanwhile", vec!["before.md", "after.md"]));
    assert_eq!(kept.tier(&key), Some(PermissionTier::ReadOnly));
    assert_eq!(kept.picked_models.get(&key).map(|pick| &pick.model), Some(&model));
}

/// A window that went to another folder while the clear began to remove stays there when nothing goes. What it
/// had is in the folder it left.
#[test]
fn a_window_that_went_on_to_another_folder_is_not_taken_back_by_a_clear() {
    let root = TempRoot::new("clear-moved", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::<Terminals>::default();
    let (host, window, _rt) = start(&outside, &root, &terminals);
    let (other, _drawn) = window_beside(&host, &outside, "one", Surface::Conversation);
    // It stays open for the chats of it to be found again.
    let (_, _beside) = window_beside(&host, &outside, "one", Surface::Conversation);
    let session = SessionId::new("ses_one").unwrap();
    let act = |action| host.conversation_action(other, action).unwrap();
    host.open_chat_session(other, Some(session.clone())).unwrap();
    act(ConversationAction::EditDraft(String::from("of one")));
    let notes = outside.folder.path.join("one/notes");
    fs::create_dir_all(&notes).unwrap();
    fs::write(notes.join("inner.md"), "in a folder of it").unwrap();
    let opens = WorkspaceAction::ShowFolder { path: String::from("notes") };
    host.workspace_action(other, opens).unwrap();

    let wipe = hold_the_wipe(&host, window, &terminals);
    go_to_folder(&host, &outside, other, "two");
    act(ConversationAction::EditDraft(String::from("of two")));
    terminals.left.store(1, Ordering::SeqCst);
    wipe.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
    let chat = host.chat(other).unwrap();
    assert!(chat.directory.as_str().ends_with("/two"));
    let kept = (chat.session, host.draft(other));
    assert_eq!(kept, (None, String::from("of two")), "what was typed since is not written over");

    go_to_folder(&host, &outside, other, "one");
    host.open_chat_session(other, Some(session)).unwrap();
    assert_eq!(host.draft(other), "of one");
    host.set_surface(other, Surface::Workspace);
    let shows_it = |host: &DesktopHost| format!("{:?}", host.page(other).unwrap()).contains("inner.md");
    poll_until(&host, "the folder it had open there", shows_it);
}

/// Has another window do `act`, on the lane `lane`, once the clear has begun to remove, and has the clear go on.
/// Nothing of it is there then, in the windows or on the disk, nor in the next run.
fn goes_with_the_clear(
    name: &str,
    lane: &str,
    before: impl FnOnce(&DesktopHost, WindowId),
    act: impl FnOnce(&DesktopHost, WindowId),
    is_there: impl Fn(&DesktopHost) -> bool,
) {
    let root = TempRoot::new(&format!("clear-{name}"), BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::<Terminals>::default();
    let (host, window, rt) = start(&outside, &root, &terminals);
    let (other, drawn) = window_beside(&host, &outside, "other", Surface::Conversation);
    before(&host, other);
    let wipe = hold_the_wipe(&host, window, &terminals);
    act(&host, other);
    if !lane.is_empty() {
        poll_until(&host, "the lane gets to it", |host| {
            let load = host.runtime_diagnostics().lane_loads()[lane];
            load.is_held || load.held() == 0
        });
    }
    // A page that shows the models asks an engine for them again once the clear is over, and what that says is kept.
    let starts = outside.engine.hold_starts();
    wipe.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{name}: {:?}", host.clear_phase());
    host.run_due_work();
    host.flush_background();
    assert!(!is_there(&host), "{name}: a window still shows it");
    // A text that was not taken is where it was written, and kept as any that was not sent.
    let (text, left) = (host.draft(other), files(&root.path));
    let left: Vec<_> = left.into_iter().map(|(file, text)| (file, String::from_utf8(text).unwrap())).collect();
    match left.as_slice() {
        [(file, kept)] if !text.is_empty() => {
            assert!(file.ends_with("state/drafts.json") && kept.contains(&text), "{name}: {left:?}");
        }
        _ => assert!(is_empty(&root) && text.is_empty(), "{name}: {left:?}"),
    }
    starts.release(usize::MAX);
    poll_until(&host, "the engine that was asked for", |host| {
        !host.resource_states(ResourceKind::Engine).contains(&RuntimeState::Starting)
    });
    drop((rt, drawn, host));
    outside.engine.count_from_here();
    let (reopened, _, _rt) = start(&outside, &root, &Arc::default());
    assert!(!is_there(&reopened), "{name}: the next run has it");
}

#[test]
fn an_automation_made_while_a_clear_removes_goes_with_it() {
    goes_with_the_clear(
        "automation",
        "automation",
        |_, _| {},
        |host, window| {
            for press in [AutomationAction::StartNew, AutomationAction::UseTemplate(0), AutomationAction::Create] {
                host.automation_action(window, press).unwrap();
            }
        },
        |host| host.automation_snapshot().is_some_and(|automations| !automations.tasks.is_empty()),
    );
}

/// What a project's connectors may be started on: the user's trust in it, which the ledger keeps.
#[test]
fn the_trust_that_starts_connectors_given_while_a_clear_removes_goes_with_it() {
    let project = |host: &DesktopHost, window| {
        let chat = host.chat(window).unwrap();
        let open = host.workspaces_snapshot().open.into_iter().find(|open| open.id == chat.workspace).unwrap();
        open.project
    };
    goes_with_the_clear(
        "connector",
        "host",
        // In the first chat there the window looks at what is to be trusted.
        |host, window| {
            host.open_chat_session(window, Some(SessionId::new("ses_trust").unwrap())).unwrap();
            host.poll_background();
            poll_until(host, "the look at the project", |host| host.pending_background_jobs() == 0);
        },
        |host, window| {
            let trust = CustomizationAction::GrantProjectTrust(project(host, window));
            host.customization_action(window, trust).unwrap();
        },
        // The ledger is its only place: that there is none is what the caller looks at.
        |_| false,
    );
}

#[test]
fn the_last_folder_opened_while_a_clear_removes_goes_with_it() {
    let (first, elsewhere) = (std::cell::Cell::new(true), "elsewhere");
    let outside = Outside::new(CountingEngine::managed());
    let place = fs::canonicalize(&outside.folder.path).unwrap().join(elsewhere);
    fs::create_dir_all(&place).unwrap();
    let path = place.to_str().unwrap().to_owned();
    goes_with_the_clear(
        "folder",
        "",
        |_, _| {},
        |host, window| {
            host.workspace_action(window, WorkspaceAction::OpenDirectory { path: path.clone() }).unwrap();
            poll_until(host, elsewhere, |host| host.chat(window).is_some_and(|chat| chat.directory.as_str() == path));
        },
        // A window that is in it stays there; the next run has none.
        |host| {
            let is_open = host.workspaces_snapshot().open.iter().any(|open| open.directory.as_str() == path);
            !first.replace(false) && is_open
        },
    );
}

/// `window` adds a service of its own on the models page.
fn save_an_endpoint(host: &DesktopHost, window: WindowId) {
    host.set_surface(window, Surface::Models);
    host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
    for (field, text) in [
        (CustomProviderField::Id, "acme"),
        (CustomProviderField::Name, "Acme"),
        (CustomProviderField::BaseUrl, "https://api.acme.test/v1"),
        (CustomProviderField::Model, "acme-large"),
    ] {
        type_into(host, window, field.key(), text);
    }
    host.picker_action(window, PickerAction::SaveCustomProvider).unwrap();
}

fn has_an_endpoint(host: &DesktopHost) -> bool {
    host.models_snapshot().custom_providers.is_some_and(|list| !list.entries().is_empty())
}

#[test]
fn an_endpoint_saved_while_a_clear_removes_goes_with_it() {
    goes_with_the_clear("endpoint", "host", |_, _| {}, save_an_endpoint, has_an_endpoint);
}

/// An engine that is to register the models of an endpoint starts on the data root. While a clear runs nobody
/// starts one; when the clear could not remove anything it starts behind it.
#[test]
fn an_endpoint_saved_while_a_clear_fails_is_registered_behind_it() {
    let root = TempRoot::new("clear-endpoint-stays", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[("deepseek", "deepseek-chat")]);
    let terminals = Arc::<Terminals>::default();
    let (host, window, _rt) = start(&outside, &root, &terminals);
    let (other, _drawn) = window_beside(&host, &outside, "other", Surface::Models);
    // The page has what it asks an engine for by itself.
    poll_until(&host, "the models", |host| host.models_snapshot().engine.facts != EngineModelFacts::NotReady);
    let before = outside.engine.start_count();
    let wipe = hold_the_wipe_behind(&host, window, &terminals, || {
        save_an_endpoint(&host, other);
        // Only the step of the clear is still to come.
        poll_until(&host, "the endpoint", |host| has_an_endpoint(host) && host.pending_background_jobs() == 1);
    });
    assert_eq!(outside.engine.start_count(), before, "an engine started meanwhile");
    terminals.left.store(1, Ordering::SeqCst);
    wipe.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
    poll_until(&host, "the engine that registers it", |_| outside.engine.start_count() == before + 1);
    assert!(has_an_endpoint(&host));
}

/// The Production host of `root` with a window on the settings, and what the pages of the wallet stored with the
/// system, which does not let go of it yet.
fn start_with_wallet(outside: &Outside, root: &TempRoot) -> (DesktopHost, WindowId, Drawn, Arc<WalletPages>) {
    let partitions = root.path.join("Partitions");
    fs::create_dir_all(partitions.join("wallet-epoch-1-a")).unwrap();
    let pages = Arc::new(WalletPages {
        partitions,
        is_before: false.into(),
        stored: Mutex::new(BTreeSet::from(["wallet-epoch-1-a"])),
        is_owned: true.into(),
        refuses: true.into(),
        waits: Mutex::default(),
    });
    let mut composed = outside.compose(root, CompositionProfile::Production).unwrap();
    composed.environment.pty = Some(Arc::<Terminals>::default());
    composed.environment.web_surfaces = Some(pages.clone());
    let host = composed.desktop_host(outside.config());
    let (window, rt) = open_drawn(&host, Surface::Settings);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    (host, window, rt, pages)
}

/// The sign-in pages of the wallet are not in the data root. They go before it does; when the system keeps one,
/// the window hears that something is left, and the next clear removes it.
#[test]
fn a_clear_removes_what_the_wallet_stored_with_the_system_and_says_when_it_could_not() {
    let root = TempRoot::new("clear-wallet", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt, pages) = start_with_wallet(&outside, &root);

    let kept = clear(&host, window);
    host.flush_background();
    assert!(matches!(kept, ClearPhase::Aborted { reason: ClearAbortReason::WipeFailed, .. }), "{kept:?}");
    assert_eq!(host.job_error(window), Some(WALLET_STAYED));
    assert!(pages.is_before.load(Ordering::SeqCst), "the data root was emptied first");
    assert_eq!((pages.stored.lock().unwrap().len(), is_empty(&root)), (1, true), "all that can go is gone");

    pages.refuses.store(false, Ordering::SeqCst);
    let cleared = clear(&host, window);
    assert!(matches!(cleared, ClearPhase::Completed { .. }), "{cleared:?}");
    assert!(pages.stored.lock().unwrap().is_empty(), "nothing is left as it says so");
    host.flush_background();
    assert_eq!(host.job_error(window), None);
}

/// The credentials are all that is cleared, and those of the pages of the wallet are among them: they have gone when
/// the clear is over, or the window names them as what is left. The next clear removes them.
#[test]
fn a_clear_of_the_credentials_takes_what_the_wallet_stored_with_the_system() {
    let root = TempRoot::new("clear-wallet-credentials", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, mut rt, pages) = start_with_wallet(&outside, &root);
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_background();

    let kept = clear_of(&host, window, ClearLevel::Credentials);
    assert!(matches!(kept, ClearPhase::Aborted { reason: ClearAbortReason::WipeFailed, .. }), "{kept:?}");
    assert_eq!(host.job_error(window), Some(WALLET_STAYED));
    assert_eq!(pages.stored.lock().unwrap().len(), 1);

    pages.refuses.store(false, Ordering::SeqCst);
    host.run_command(window, codepuppy_ui::Command::ClearData).unwrap();
    rt.invalidate();
    rt.frame(0.0);
    press_only(&mut rt, CLEAR_CREDENTIALS_KEY);
    press_only(&mut rt, CLEAR_CONFIRM_KEY);
    poll_until(&host, "the clear", is_over);
    let cleared = host.clear_phase();
    assert!(matches!(cleared, ClearPhase::Completed { .. }), "{cleared:?}");
    assert!(pages.stored.lock().unwrap().is_empty(), "nothing is left as it says so");
    host.flush_background();
    assert_eq!(host.job_error(window), None);
    assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size), Some(19), "the rest stays");
}

/// Clearing only the credentials leaves chats and files alone: quitting before the clear finishes still writes
/// out unsent drafts and unsaved editor text so reopening the application keeps them.
#[test]
fn quitting_during_a_credentials_clear_keeps_unsent_drafts_and_unsaved_files() {
    let root = TempRoot::new("clear-credentials-quit", BuildChannel::Dev);
    let engine_db = root.path.join("opencode/data/opencode/opencode.db");
    fs::create_dir_all(engine_db.parent().unwrap()).unwrap();
    fs::write(&engine_db, b"").unwrap();
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::<Terminals>::default();
    let (host, window, _rt) = start(&outside, &root, &terminals);
    let (other, _drawn) = window_beside(&host, &outside, "notes", Surface::Workspace);
    let project = host.chat(other).unwrap().directory;
    fs::write(Path::new(project.as_str()).join("notes.txt"), "original\n").unwrap();
    host.workspace_action(other, WorkspaceAction::OpenFile { path: String::from("notes.txt") }).unwrap();
    for _ in 0..3 {
        host.poll_background();
        host.flush_background();
    }
    host.workspace_action(other, WorkspaceAction::EditFile { path: String::from("notes.txt") }).unwrap();
    for _ in 0..3 {
        host.poll_background();
        host.flush_background();
    }
    host.workspace_action(other, WorkspaceAction::EditLine { path: String::from("notes.txt"), index: 0 }).unwrap();

    // Hold the engine start that removes connector sign-ins so the credentials clear stays in flight while we quit.
    let starts = outside.engine.hold_starts();
    host.clear_as_asked(window, ClearLevel::Credentials).unwrap();
    poll_until(&host, "the credentials clear in flight", |host| {
        matches!(host.clear_phase(), ClearPhase::Wiping { level: ClearLevel::Credentials, .. })
    });
    host.conversation_action(other, ConversationAction::EditDraft(String::from("draft during credentials clear")))
        .unwrap();
    type_into(&host, other, feature_workspace::FOLDER_INPUT_KEY, "edited during credentials clear");

    // Hold the engine start past shutdown's deadline, as a slow connector sign-out does while the user quits.
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2200));
        starts.open();
    });
    host.shutdown(Duration::from_secs(2));
    release.join().unwrap();
    drop((_rt, _drawn, host));

    let drafts = fs::read_to_string(root.path.join("state/drafts.json")).unwrap_or_default();
    assert!(drafts.contains("draft during credentials clear"), "{drafts}");
    let unsaved = fs::read_to_string(root.path.join("state/unsaved-files.json")).unwrap_or_default();
    assert!(unsaved.contains("edited during credentials clear"), "{unsaved}");

    outside.engine.count_from_here();
    let (reopened, window2, _rt2) = start(&outside, &root, &Arc::default());
    assert_eq!(reopened.draft(window2), "draft during credentials clear");
}

/// Clearing all data stops any in-flight runtime fetch and refreshes runtime statuses so cleared components
/// no longer claim to be Ready once their files are gone from the data root.
#[test]
fn a_data_clear_stops_running_runtime_fetches_and_refreshes_runtime_status() {
    use codepuppy_settings::runtimes::{
        Declared, FetchEnd, OnDisk, RuntimeFetch, RuntimeId, RuntimeState as FetchedState, RuntimesPort,
    };

    struct DiskRuntimes {
        root: PathBuf,
        hold_documents: Arc<AtomicBool>,
        documents_stopped: Arc<AtomicBool>,
        documents_started: Arc<AtomicBool>,
    }

    impl DiskRuntimes {
        fn file(&self, id: RuntimeId) -> PathBuf {
            let name = match id {
                RuntimeId::Documents => "documents.bin",
                RuntimeId::Speech => "speech.bin",
            };
            self.root.join("runtimes/pinned-files").join(name)
        }
    }

    impl RuntimesPort for DiskRuntimes {
        fn look(&self, id: RuntimeId) -> Option<(Declared, OnDisk)> {
            let on_disk = if self.file(id).exists() { OnDisk::Whole(128) } else { OnDisk::Nothing };
            Some((Declared { version: String::from("1.0.0"), bytes: 128 }, on_disk))
        }

        fn fetch(&self, fetch: RuntimeFetch) {
            let path = self.file(fetch.id());
            let hold = Arc::clone(&self.hold_documents);
            let stopped = Arc::clone(&self.documents_stopped);
            let started = Arc::clone(&self.documents_started);
            std::thread::spawn(move || {
                started.store(true, Ordering::SeqCst);
                while hold.load(Ordering::SeqCst) {
                    if !fetch.goes_on(64) {
                        stopped.store(true, Ordering::SeqCst);
                        fetch.ends(FetchEnd::Stopped);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                if !fetch.goes_on(128) {
                    stopped.store(true, Ordering::SeqCst);
                    fetch.ends(FetchEnd::Stopped);
                    return;
                }
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).ok();
                }
                fs::write(&path, b"resurrected").ok();
                fetch.ends(FetchEnd::There);
            });
        }
    }

    let root = TempRoot::new("clear-runtimes", BuildChannel::Dev);
    let speech_file = root.path.join("runtimes/pinned-files/speech.bin");
    fs::create_dir_all(speech_file.parent().unwrap()).unwrap();
    fs::write(&speech_file, b"speech-model").unwrap();

    let hold_documents = Arc::new(AtomicBool::new(true));
    let documents_stopped = Arc::new(AtomicBool::new(false));
    let documents_started = Arc::new(AtomicBool::new(false));
    let port = Arc::new(DiskRuntimes {
        root: root.path.clone(),
        hold_documents: Arc::clone(&hold_documents),
        documents_stopped: Arc::clone(&documents_stopped),
        documents_started: Arc::clone(&documents_started),
    });

    let outside = Outside::new(CountingEngine::managed());
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    composed.environment.pty = Some(Arc::<Terminals>::default());
    composed.environment.runtimes = Some(port);
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Settings);
    after_the_warm_up(&host, &outside);

    host.look_at_runtimes().unwrap();
    poll_until(&host, "initial runtimes look", |host| !host.runtimes().is_empty());
    let state_of =
        |id: RuntimeId| host.runtimes().into_iter().find(|status| status.id == id).map(|status| status.state);
    assert_eq!(state_of(RuntimeId::Speech), Some(FetchedState::Ready));
    assert_eq!(state_of(RuntimeId::Documents), Some(FetchedState::Missing));

    assert!(host.fetch_runtime(window, RuntimeId::Documents));
    poll_until(&host, "documents fetch started", |_| documents_started.load(Ordering::SeqCst));

    let done = clear(&host, window);
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    hold_documents.store(false, Ordering::SeqCst);
    assert!(
        documents_stopped.load(Ordering::SeqCst),
        "data clear must wait for in-flight runtime fetch to stop before reporting Completed"
    );
    host.flush_background();
    let refresh_by = Instant::now() + Duration::from_secs(2);
    while state_of(RuntimeId::Speech) != Some(FetchedState::Missing) && Instant::now() < refresh_by {
        host.poll_background();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state_of(RuntimeId::Speech), Some(FetchedState::Missing), "cleared runtime must not stay Ready");
    assert!(!speech_file.exists());
    assert!(!root.path.join("runtimes/pinned-files/documents.bin").exists());
}

/// #1: While ClearLevel::Data is active, another window cannot start a runtime download.
#[test]
fn another_window_cannot_start_a_download_during_a_data_clear() {
    use codepuppy_settings::runtimes::{Declared, OnDisk, RuntimeFetch, RuntimeId, RuntimesPort};

    struct SimpleRuntimes;
    impl RuntimesPort for SimpleRuntimes {
        fn look(&self, _: RuntimeId) -> Option<(Declared, OnDisk)> {
            Some((Declared { version: String::from("1.0.0"), bytes: 64 }, OnDisk::Nothing))
        }
        fn fetch(&self, fetch: RuntimeFetch) {
            std::thread::spawn(move || {
                let _ = fetch.goes_on(64);
                fetch.ends(codepuppy_settings::runtimes::FetchEnd::There);
            });
        }
    }

    let root = TempRoot::new("clear-blocks-other-win-fetch", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let terminals = Arc::<Terminals>::default();
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    composed.environment.pty = Some(Arc::clone(&terminals) as _);
    composed.environment.runtimes = Some(Arc::new(SimpleRuntimes));
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Settings);
    let (other, _rt2) = open_drawn(&host, Surface::Settings);
    after_the_warm_up(&host, &outside);
    host.look_at_runtimes().unwrap();
    poll_until(&host, "runtimes looked", |host| !host.runtimes().is_empty());

    let wipe = hold_the_wipe(&host, window, &terminals);
    let allowed = host.fetch_runtime(other, RuntimeId::Speech);
    wipe.send(()).unwrap();
    poll_until(&host, "clear finishes", is_over);
    assert!(!allowed, "another window must not start a download while a data clear is running");
}

/// #3: When connector secrets under `credentials/packages` cannot be deleted during a data clear,
/// `Connectors` is named as left behind.
#[cfg(unix)]
#[test]
fn a_data_clear_names_connector_credentials_that_could_not_be_deleted() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempRoot::new("clear-connector-keys-stay", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    let pkg_dir = root.path.join("credentials/packages/mcp-test");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(pkg_dir.join("TOKEN"), b"sealed").unwrap();
    fs::set_permissions(&pkg_dir, fs::Permissions::from_mode(0o500)).unwrap();

    let ended = clear(&host, window);
    fs::set_permissions(&pkg_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(ended, ClearPhase::Aborted { .. }), "{ended:?}");
    let err = host.job_error(window);
    assert!(
        matches!(&err, Some(HostError::ClearStayed(left)) if left.connectors),
        "stayed connector keys must set connectors=true: {err:?}"
    );
}

/// What the connectors signed in with is in the database of the engine: when that cannot be deleted, they are named
/// beside the data it holds as well.
#[cfg(unix)]
#[test]
fn a_data_clear_names_the_sign_ins_of_the_engine_that_could_not_be_deleted() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempRoot::new("clear-engine-database-stays", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    let folder = root.path.join("opencode/data/opencode");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("opencode.db"), b"").unwrap();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    let ended = clear(&host, window);
    allow(0o700);
    assert!(matches!(ended, ClearPhase::Aborted { .. }), "{ended:?}");
    let both = ClearLeftBehind { data: true, connectors: true, ..ClearLeftBehind::default() };
    assert_eq!(host.job_error(window), Some(HostError::ClearStayed(both)));
}

/// The system takes its time to remove the pages of the wallet when the user quits: the application ends in the time
/// it has, and what the clear came to is not confirmed.
#[test]
fn quitting_while_a_clear_removes_takes_no_longer_than_it_may() {
    let root = TempRoot::new("clear-quit-late", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt, pages) = start_with_wallet(&outside, &root);
    let ((tell, told), (ended, has_ended)) = (channel(), channel::<()>());
    *pages.waits.lock().unwrap() = Some(told);
    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    poll_until(&host, "the pages of the wallet", |_| pages.waits.lock().unwrap().is_none());
    // Nobody waits for ever, should the application do.
    let late = std::thread::spawn(move || {
        has_ended.recv_timeout(Duration::from_secs(12)).ok();
        tell.send(()).ok();
    });

    let (within, since) = (Duration::from_secs(2), Instant::now());
    let report = host.shutdown(within);
    let took = since.elapsed();
    assert!(took < within * 3, "it ended after {took:?}");
    assert!(report.unconfirmed_work > 0, "{report:?}");
    assert!(matches!(host.clear_phase(), ClearPhase::Wiping { .. }), "{:?}", host.clear_phase());
    ended.send(()).unwrap();
    late.join().unwrap();
}

/// #6: When the data root directory is moved aside and another directory takes its path, clearing all data
/// deletes nothing in the foreign directory and reports the refusal.
#[test]
fn a_data_clear_never_deletes_a_foreign_directory_placed_at_the_data_root_path() {
    let root = TempRoot::new("clear-foreign-root", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());

    // Move the owned data root aside to a backup path and place a foreign folder at `root.path`.
    let backup = root.path.with_extension("backup");
    let _ = fs::remove_dir_all(&backup);
    fs::rename(&root.path, &backup).unwrap();
    fs::create_dir_all(&root.path).unwrap();
    let foreign_file = root.path.join("foreign-document.txt");
    fs::write(&foreign_file, b"precious user file").unwrap();

    let ended = clear(&host, window);
    let foreign_survived = foreign_file.exists();
    let _ = fs::remove_dir_all(&backup);
    assert!(foreign_survived, "data clear deleted files inside a foreign directory!");
    assert!(!matches!(ended, ClearPhase::Completed { .. }), "clear must abort on foreign root: {ended:?}");
    assert!(host.job_error(window).is_some(), "window must report why foreign root was not cleared");
}

/// What stands at the place of the data root cannot be looked at: a link that leads nowhere for now, as to a disk that
/// is not connected, or a folder on the way is closed. Such a root is not gone, so nothing is cleared, and whoever is
/// signed in still is.
#[cfg(unix)]
#[test]
fn a_clear_takes_no_data_root_it_cannot_look_at_for_one_that_is_gone() {
    use std::os::unix::fs::PermissionsExt;
    for (is_closed, level) in [
        (false, ClearLevel::Data),
        (true, ClearLevel::Data),
        (false, ClearLevel::Credentials),
        (true, ClearLevel::Credentials),
    ] {
        let above = TempRoot::new("clear-root-unseen", BuildChannel::Dev);
        fs::create_dir_all(&above.path).unwrap();
        let root = TempRoot::under(&above.path, "root", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let (host, window, rt) = start(&outside, &root, &Arc::default());
        sign_in(&host, &outside, window, SUBJECT);
        let moved = above.path.join("moved");
        let allow = |mode| fs::set_permissions(&above.path, fs::Permissions::from_mode(mode)).unwrap();
        if is_closed {
            allow(0o000);
        } else {
            fs::rename(&root.path, &moved).unwrap();
            std::os::unix::fs::symlink(above.path.join("nowhere"), &root.path).unwrap();
        }

        let ended = clear_of(&host, window, level);
        allow(0o700);
        let case = format!("closed: {is_closed}, {level:?}");
        assert!(matches!(ended, ClearPhase::Aborted { .. }), "{case}: {ended:?}");
        assert!(host.job_error(window).is_some(), "{case}: the window says that nothing was cleared");
        assert_eq!(account_of(&host).as_deref(), Some(SUBJECT), "{case}");
        if !is_closed {
            fs::remove_file(&root.path).unwrap();
            fs::rename(&moved, &root.path).unwrap();
        }
        drop((host, rt));
        let (host, _, _rt) = start(&outside, &root, &Arc::default());
        poll_until(&host, "the stored sign-in", |host| account_of(host).as_deref() == Some(SUBJECT));
    }
}
