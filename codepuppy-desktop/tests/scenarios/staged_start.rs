//! Scenario (C4, AC-04, AC-13, RT-01..RT-03, RT-13): how a host in Production starts. Building it
//! and drawing its first frame reads no stored sign-in, no ledger and no key, and asks no network;
//! what the data root holds is restored once, in the background, after that frame. Work asked for
//! earlier waits for what it depends on instead of running on state that was never read. An
//! existing schedule resumes without a window and without the account, once per plan revision.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::time::Duration;

use codepuppy_account::AuthState;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_cloud::{CloudToolCall, DispatchOutcome, FirstPartyCloudTool};
use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, StartupPhase};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{BackgroundPlan, BackgroundResume, DesktopHost, LinkOutcome, Surface};
use codepuppy_ui::ThemeChoice;
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_settings::FeatureAction as SettingsAction;
use production::*;
use support::*;

const SUBJECT: &str = "acct_user_1";
const AFTER_FRAME: (ActivationPolicy, ActivationReason) =
    (ActivationPolicy::AfterFirstFrame, ActivationReason::FirstFrameReady);
const RESUMED: (ActivationPolicy, ActivationReason) = (ActivationPolicy::OnEvent, ActivationReason::Recovery);

/// What the start restored so far, in order, each with why.
fn restored(host: &DesktopHost) -> Vec<(String, (ActivationPolicy, ActivationReason))> {
    host.runtime_diagnostics()
        .activations()
        .into_iter()
        .filter(|entry| entry.kind.is_none())
        .map(|entry| (entry.record.subject.as_str().to_owned(), (entry.record.policy, entry.record.reason)))
        .collect()
}

fn names(parts: &[(String, (ActivationPolicy, ActivationReason))]) -> Vec<&str> {
    let mut names: Vec<&str> = parts.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    names
}

fn settled(host: &DesktopHost) -> bool {
    host.schedule_l2_restore() && host.pending_background_jobs() == 0
}

fn hourly(name: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(name).unwrap(),
        name: name.to_owned(),
        prompt: String::from("brief"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
        queued: None,
    }
}

fn plan(revision: u64) -> BackgroundPlan {
    BackgroundPlan { id: String::from("com.tide.codepuppy.schedule"), revision }
}

#[test]
fn the_first_frame_waits_for_nothing_and_each_part_is_restored_once_after_it() {
    let root = TempRoot::new("c4-staged", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let shell = host.open_window(Surface::Conversation);
    for _ in 0..3 {
        // A poll before the first frame starts nothing.
        host.poll_background();
    }
    assert!(!host.schedule_l2_restore());
    assert_eq!(host.pending_background_jobs(), 0);
    assert_eq!(restored(&host), []);
    assert_eq!(host.runtime_diagnostics().phase(), StartupPhase::L0);
    assert_eq!(outside.keys.asked(), 0);

    let rt = runtime(shell, false);
    assert!(host.timeline().elapsed_nanos(StartupMilestone::FirstFrame).is_some());
    poll_until(&host, "the restore", settled);
    let parts = restored(&host);
    assert_eq!(names(&parts), ["cloud-runs", "scheduler", "sqlite", "stored-sign-in"]);
    assert!(parts.iter().all(|(_, why)| *why == AFTER_FRAME), "{parts:?}");
    for _ in 0..5 {
        host.poll_background();
    }
    host.flush_background();
    assert_eq!(restored(&host).len(), 4, "nothing is restored twice");

    // A second window is a first frame of its own, not a second start.
    let (_, _rt2) = open_drawn(&host, Surface::Settings);
    host.flush_background();
    assert_eq!(restored(&host).len(), 4);
    for kind in ResourceKind::ALL {
        assert_eq!(host.resource_states(kind), [], "{kind:?} started without anyone asking for it");
    }
    assert_eq!(outside.engine.start_count(), 0);
    assert_eq!(outside.http.sent(), []);
    assert!(outside.browser.opened().is_empty());
    let diagnostics = host.runtime_diagnostics();
    assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
    drop(rt);
}

#[test]
fn a_stored_sign_in_is_restored_after_the_first_frame_and_its_key_is_read_off_the_frame_thread() {
    let root = TempRoot::new("c4-stored-sign-in", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    let (window, rt) = open_drawn(&first, Surface::Account);
    sign_in(&first, &outside, window, SUBJECT);
    assert_eq!(first.runtime_diagnostics().frame().blocking_io(), 0, "the browser opens off the frame thread");
    assert_eq!(first.runtime_diagnostics().frame().sync_network(), 0);
    drop((rt, first));

    let asked = outside.keys.asked();
    let host = outside.start(&root);
    assert_eq!(account_of(&host), None);
    assert_eq!(outside.keys.asked(), asked, "building the host opens no key store");
    let (_, _rt) = open_drawn(&host, Surface::Account);
    poll_until(&host, "the restore", settled);
    assert_eq!(account_of(&host).as_deref(), Some(SUBJECT));
    assert_eq!(host.account_snapshot().unwrap().auth_state, AuthState::SignedIn);
    assert_eq!(host.models_snapshot().account_epoch, host.account_snapshot().unwrap().epoch, "everybody heard it");
    assert!(outside.keys.asked() > asked);
    assert_eq!(host.runtime_diagnostics().frame().blocking_io(), 0);
}

#[test]
fn a_callback_of_a_cold_start_waits_for_the_stored_challenge_it_answers() {
    let root = TempRoot::new("c4-cold-callback", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    let (window, rt) = open_drawn(&first, Surface::Account);
    first.account_action(window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    poll_until(&first, "the authorize page", |_| !outside.browser.opened().is_empty());
    first.flush_background();
    drop((rt, first));

    // The link starts the application: it arrives before any window is drawn.
    let host = outside.start(&root);
    outside.http.answer(200, &token_response(SUBJECT));
    let gate = outside.http.hold();
    assert_eq!(host.ingest_deep_link(&callback_link(&outside, "code-9")).unwrap(), LinkOutcome::SigningIn);
    let (window, _rt) = open_drawn(&host, Surface::Account);
    gate.wait_entered(1);
    // The token endpoint has not answered yet and the window works.
    host.settings_action(window, SettingsAction::SetTheme(ThemeChoice::Dark)).unwrap();
    assert_eq!(host.window(window).unwrap().theme, ThemeChoice::Dark);
    gate.open();
    poll_until(&host, "the sign-in", |host| published_account(host).as_deref() == Some(SUBJECT));
    let sent = outside.http.sent();
    assert_eq!(sent.len(), 1, "one code, one exchange");
    assert!(sent[0].url.ends_with("/auth/token") && !sent[0].bearer, "{sent:?}");
}

#[test]
fn an_existing_schedule_resumes_without_a_window_once_per_revision() {
    let root = TempRoot::new("c4-headless", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    assert_eq!(first.resume_background_schedule(&plan(1)), BackgroundResume::NothingScheduled);
    first.upsert_automation(hourly("daily")).unwrap();
    drop(first);

    let host = outside.start(&root);
    assert_eq!(host.resume_background_schedule(&plan(1)), BackgroundResume::Resumed);
    assert_eq!(host.automation_snapshot().unwrap().tasks.len(), 1);
    let parts = restored(&host);
    assert_eq!(names(&parts), ["scheduler", "sqlite"], "neither the account nor the cloud is needed");
    assert!(parts.iter().all(|(_, why)| *why == RESUMED), "{parts:?}");
    assert_eq!(host.resume_background_schedule(&plan(1)), BackgroundResume::AlreadyResumed);
    assert_eq!(host.resume_background_schedule(&plan(2)), BackgroundResume::Resumed);
    assert_eq!(host.resume_background_schedule(&plan(1)), BackgroundResume::AlreadyResumed, "an old revision is old");
    assert_eq!(restored(&host).len(), 2, "a later revision reads nothing again");
    assert_eq!((outside.keys.asked(), outside.engine.start_count()), (0, 0));
    assert_eq!(outside.http.sent(), []);
    assert!(host.timeline().elapsed_nanos(StartupMilestone::FirstFrame).is_none(), "no window was opened");

    // A window opened later restores the rest, and only the rest.
    let (_, _rt) = open_drawn(&host, Surface::Automations);
    poll_until(&host, "the restore", settled);
    let parts = restored(&host);
    assert_eq!(names(&parts), ["cloud-runs", "scheduler", "sqlite", "stored-sign-in"]);
    assert_eq!(parts[2].1, AFTER_FRAME);
}

#[test]
fn a_change_made_before_the_restore_never_replaces_what_was_not_read_yet() {
    let root = TempRoot::new("c4-early-change", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    first.upsert_automation(hourly("kept")).unwrap();
    drop(first);

    let host = outside.start(&root);
    let window = host.open_window(Surface::Automations).window();
    host.upsert_automation(hourly("added")).unwrap();
    let ids = |host: &DesktopHost| -> Vec<String> {
        host.automation_snapshot().unwrap().tasks.iter().map(|task| task.id.as_str().to_owned()).collect()
    };
    assert_eq!(ids(&host), ["kept", "added"]);
    let action =
        feature_automation::FeatureAction::SetEnabled { id: AutomationId::new("kept").unwrap(), enabled: false };
    host.automation_action(window, action).unwrap();
    host.flush_background();
    drop(host);

    let host = outside.start(&root);
    assert_eq!(host.resume_background_schedule(&plan(1)), BackgroundResume::Resumed);
    assert_eq!(ids(&host), ["kept", "added"], "both are on disk");
    assert!(!host.automation_snapshot().unwrap().tasks[0].enabled);
}

#[test]
fn pending_cloud_runs_are_read_under_the_restored_account_and_frozen_when_it_changes() {
    let root = TempRoot::new("c4-cloud", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    let (window, rt) = open_drawn(&first, Surface::Account);
    sign_in(&first, &outside, window, SUBJECT);
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let outcome = first.cloud_dispatch(&call).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Unconfirmed { .. }), "the network is gone: {outcome:?}");
    drop((rt, first));

    let host = outside.start(&root);
    assert!(host.cloud_snapshot().is_none(), "the runs are not read before the first frame");
    let (window, _rt) = open_drawn(&host, Surface::Account);
    poll_until(&host, "the restore", settled);
    let pending = host.cloud_snapshot().unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert!(!pending[0].is_frozen(), "it belongs to the account that is signed in");
    let sends = outside.http.sent().iter().filter(|sent| sent.url.ends_with("/v1/cloud/jobs")).count();
    assert_eq!(sends, 1, "a restart never sends it again");

    sign_out(&host, window);
    assert!(host.cloud_snapshot().unwrap().pending[0].is_frozen());
    assert_eq!(host.epoch_log().last().unwrap().frozen_cloud_runs, 1);
}

#[test]
fn quitting_lands_queued_writes_and_returns_in_time() {
    let root = TempRoot::new("c4-quit-writes", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Account);
    poll_until(&host, "the restore", settled);
    host.account_action(window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    poll_until(&host, "the authorize page", |_| !outside.browser.opened().is_empty());
    // The token endpoint never answers.
    let gate = outside.http.hold();
    host.ingest_deep_link(&callback_link(&outside, "code-1")).unwrap();
    gate.wait_entered(1);
    let task = feature_automation::FeatureAction::SetEnabled { id: AutomationId::new("none").unwrap(), enabled: true };
    host.automation_action(window, task).unwrap();
    let begun = std::time::Instant::now();
    let report = host.shutdown(Duration::from_millis(300));
    assert!(begun.elapsed() < Duration::from_secs(5), "a request that hangs does not hold up quitting");
    assert_eq!(report.owned_children_remaining, 0);
    gate.open();
}
