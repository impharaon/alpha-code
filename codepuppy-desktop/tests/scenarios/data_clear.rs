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

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_account::AuthState;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory, WindowId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::ResourceLease;
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostError, LinkOutcome, Surface};
use codepuppy_platform::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor};
use codepuppy_ui::Message;
use codepuppy_workspace::{ClearAbortReason, ClearPhase, ClearSubsystem};
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_conversation::FeatureAction as ConversationAction;
use feature_settings::{FeatureAction as SettingsAction, FontSlot};
use production::*;
use support::*;

const SUBJECT: &str = "acct_user_1";
/// What a window shows of a clear that did not finish.
const FAILED: HostError = HostError::OperationRefused(Message::AutomationRunFailed);

/// Terminals that run nothing. A shutdown leaves `left`; one that finds `told` waits for the test first.
#[derive(Default)]
struct Terminals {
    left: AtomicUsize,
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
        if let Some(told) = self.told.lock().unwrap().take() {
            told.recv().expect("the test lets the terminals end");
        }
        self.left.load(Ordering::SeqCst)
    }
}

type Drawn = codepuppy_ui::host::Runtime<codepuppy_desktop::WindowShell>;

/// The Production host of `root` with `terminals` and a window on the settings, once everything the data
/// root holds was restored.
fn start(outside: &Outside, root: &TempRoot, terminals: &Arc<Terminals>) -> (DesktopHost, WindowId, Drawn) {
    let mut composed = outside.compose(root, CompositionProfile::Production).unwrap();
    composed.environment.pty = Some(terminals.clone());
    let host = composed.desktop_host(outside.config());
    let (window, rt) = open_drawn(&host, Surface::Settings);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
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
    host.settings_action(window, SettingsAction::ClearData).unwrap();
    poll_until(host, "the clear", is_over);
    host.clear_phase()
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
    let mono = |family: &str| SettingsAction::SetFont(FontSlot::Mono, family.to_owned());
    let save = |window, action| {
        host.settings_action(window, action).unwrap();
        host.flush_settings();
    };
    // Each window saves for the first time where there are no settings yet.
    save(first, SettingsAction::SetFontSize(19));
    assert!(matches!(clear(&host, first), ClearPhase::Completed { .. }) && is_empty(&root));
    save(second, mono("Menlo"));
    assert!(matches!(clear(&host, second), ClearPhase::Completed { .. }) && is_empty(&root));

    save(first, SettingsAction::SetFontSize(19));
    let size = || host.settings_snapshot().ui.unwrap().value.appearance.font_size;
    assert_eq!(size(), 19);
    assert!(matches!(clear(&host, first), ClearPhase::Completed { .. }) && is_empty(&root));
    save(second, mono("Monaco"));
    let saved = host.settings_snapshot().ui.unwrap().value.appearance;
    assert_eq!((saved.font_size, saved.mono.as_str()), (14, "Monaco"));
    drop((rt, host));
    let (reopened, _, _rt) = start(&outside, &root, &Arc::default());
    assert_eq!(reopened.settings_snapshot().ui.unwrap().value.appearance, saved);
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
    host.settings_action(window, SettingsAction::ClearData).unwrap();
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
/// wipe goes, and what it types from then on is not of the data root that went. So it is when something was
/// saved beside, which has the data root emptied once more.
#[test]
fn what_is_typed_after_the_data_root_was_emptied_stays() {
    for saves in [false, true] {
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
        host.settings_action(window, SettingsAction::ClearData).unwrap();
        poll_until(&host, "the wipe", |host| matches!(host.clear_phase(), ClearPhase::Wiping { .. }));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !unheard_wipe(&host) {
            assert!(Instant::now() < deadline, "the wipe does not end");
            std::thread::yield_now();
        }
        type_in("after the wipe").unwrap();
        if saves {
            host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
        }
        poll_until(&host, "the clear", is_over);
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(host.draft(other), "after the wipe", "saves: {saves}");
        assert!(is_empty(&root));
    }
}

/// The computer woke up and a due run is being handed to the engine, which the clear ends. The run is still
/// recorded: before anything is removed, never in the emptied data root.
#[test]
fn a_run_a_wake_was_starting_is_recorded_before_the_data_root_is_emptied_and_goes_with_it() {
    let root = TempRoot::new("clear-wake", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = start(&outside, &root, &Arc::default());
    let brief = AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("写一份晨报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: outside.clock.now_utc(),
        next_due: None,
        queued: None,
    };
    host.upsert_automation(brief).unwrap();
    host.flush_background();
    let handing_over = outside.engine.inbox.hold();
    outside.clock.advance_millis(3_600_000);
    assert!(host.on_system_wake(), "the run is due");
    poll_until(&host, "the hand-over", |_| handing_over.entered() == 1);

    host.settings_action(window, SettingsAction::ClearData).unwrap();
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
    let terminals = Arc::new(Terminals { left: AtomicUsize::new(1), told: Mutex::new(None) });
    let (host, window, _rt) = start(&outside, &root, &terminals);
    sign_in(&host, &outside, window, SUBJECT);
    host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
    host.flush_background();

    *terminals.told.lock().unwrap() = Some(told);
    host.settings_action(window, SettingsAction::ClearData).unwrap();
    sign_out(&host, window);
    assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { .. }), "{:?}", host.clear_phase());
    tell.send(()).unwrap();
    poll_until(&host, "the clear", is_over);
    let stuck = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert!(matches!(host.clear_phase(), ClearPhase::Aborted { reason, .. } if reason == stuck));
    assert_eq!(host.job_error(window), Some(FAILED));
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
    assert_eq!(host.job_error(window), Some(FAILED));
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 14, "what went is not shown");
    assert!(kept.join("one").exists());

    assert!(matches!(clear(&host, window), ClearPhase::Completed { .. }) && is_empty(&root));
}
