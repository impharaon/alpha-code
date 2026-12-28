//! Scenario (C4, AC-04, AC-13, RT-01..RT-03, RT-13): how a host in Production starts. Building it
//! and drawing its first frame reads no stored models, endpoints or sign-in, no ledger and no key,
//! looks up no folder and asks no network; what the data root holds is restored once, in the
//! background, after that frame, and folders are opened there too. Work asked for earlier waits for what it depends on instead of running on state that was never read. An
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

use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_account::{AuthState, Command as AccountCommand};
use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec};
use codepuppy_cloud::{CloudToolCall, DispatchOutcome, FirstPartyCloudTool};
use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, RuntimeState, StartupPhase};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{
    BackgroundPlan, BackgroundResume, CompositionProfile, CustomListState, DesktopHost, HostError, LinkOutcome, Surface,
};
use codepuppy_models::custom_providers::CustomProviderEdit;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_platform::{PlatformWorkspaceFs, TransportFailure};
use codepuppy_ui::{Command, ThemeChoice};
use codepuppy_workspace::WorkspaceFsPorts;
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use fixtures::endpoint;
use production::*;
use support::*;

const SUBJECT: &str = "acct_user_1";

/// Saves the user's own key of the provider whose models the engine of these tests registers: without one
/// nothing is sent to it.
fn save_own_key(host: &DesktopHost) {
    let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-own")));
    let account = host.account_service().unwrap();
    // Off the thread that draws, as the page saves it.
    let save = move || account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap();
    std::thread::spawn(save).join().unwrap();
    host.account_changed();
}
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
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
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
    assert_eq!((outside.keys.asked(), outside.engine.start_count()), (0, 0));

    let rt = runtime(shell, false);
    assert!(host.timeline().elapsed_nanos(StartupMilestone::FirstFrame).is_some());
    poll_until(&host, "the restore", settled);
    let parts = restored(&host);
    assert_eq!(
        names(&parts),
        ["cloud-runs", "model-catalog", "scheduler", "sqlite", "stored-sign-in", "window-layout"]
    );
    assert!(parts.iter().all(|(_, why)| *why == AFTER_FRAME), "{parts:?}");
    for _ in 0..5 {
        host.poll_background();
    }
    host.flush_background();
    assert_eq!(restored(&host).len(), 6, "nothing is restored twice");

    // A second window is a first frame of its own, not a second start.
    let (_, _rt2) = open_drawn(&host, Surface::Settings);
    host.flush_background();
    assert_eq!(restored(&host).len(), 6);
    // One engine is there for whoever asks first, and nothing else was started by itself.
    for kind in ResourceKind::ALL {
        let there: &[RuntimeState] = if kind == ResourceKind::Engine { &[RuntimeState::Ready] } else { &[] };
        assert_eq!(host.resource_states(kind), there, "{kind:?}");
    }
    assert_eq!(outside.engine.start_count(), 1);
    let activations = host.runtime_diagnostics().activations();
    let engine = activations.iter().filter(|entry| entry.kind == Some(ResourceKind::Engine));
    let why: Vec<_> = engine.map(|entry| (entry.record.policy, entry.record.reason)).collect();
    assert_eq!(why, [(ActivationPolicy::AfterFirstFrame, ActivationReason::Prewarm)]);
    assert_eq!(outside.http.sent(), []);
    assert!(outside.browser.opened().is_empty());
    let diagnostics = host.runtime_diagnostics();
    assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
    drop(rt);
}

/// What an application that ran on `root` twice before leaves: what `did` stored in the first run, and the
/// models the engine of the second registered. The engine of the next run is a new one that registers the same.
fn left_by_a_run(root: &TempRoot, models: &[(&str, &str)], did: impl Fn(&DesktopHost)) -> Outside {
    let mut outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(models);
    let host = outside.start(root);
    let opened = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", settled);
    did(&host);
    drop((opened, host));
    let host = outside.start(root);
    let (_, rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the models of the engine", |host| {
        host.models_snapshot().engine.facts != EngineModelFacts::NotReady && settled(host)
    });
    drop((rt, host));
    outside.engine = CountingEngine::managed();
    outside.engine.registers(models);
    outside
}

/// A data root with registered models and a stored custom endpoint.
fn stored_models(root: &TempRoot) -> Outside {
    left_by_a_run(root, &[(PLATFORM, "fable")], |host| {
        host.edit_custom_providers(CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"))).unwrap();
    })
}

fn encoded(directory: &CanonicalDirectory) -> String {
    directory.as_str().replace('%', "%25").replace('/', "%2F")
}

/// A second real folder next to the one the user works in.
fn other_folder(outside: &Outside) -> CanonicalDirectory {
    let path = std::fs::canonicalize(&outside.folder.path).unwrap().join("other");
    std::fs::create_dir_all(&path).unwrap();
    CanonicalDirectory::new(path.to_str().unwrap()).unwrap()
}

/// The registrations of the last run, read behind a gate.
struct SlowRegistration(Arc<StepGate>, Box<dyn RegistrationSource>);

impl RegistrationSource for SlowRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.0.pass();
        self.1.snapshot()
    }
}

/// Folder lookups that wait at a gate, like a volume that does not answer.
struct SlowVolume(Arc<StepGate>);

impl WorkspaceFsPorts for SlowVolume {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        self.0.pass();
        PlatformWorkspaceFs.resolve_realpath(raw)
    }
}

#[test]
fn building_the_host_and_drawing_its_first_frame_read_no_stored_file_and_resolve_no_folder() {
    let root = TempRoot::new("c4-first-frame-io", BuildChannel::Dev);
    let outside = stored_models(&root);
    let other = other_folder(&outside);
    let host = outside.start(&root);
    let read_here = |host: &DesktopHost| {
        let diagnostics = host.runtime_diagnostics();
        (diagnostics.frame().sync_network(), diagnostics.frame().blocking_io())
    };
    // The operating system started the application with a link into a folder.
    let link = format!("codepuppy://chat?directory={}&prompt=carry%20on", encoded(&other));
    assert_eq!(host.ingest_deep_link(&link).unwrap(), LinkOutcome::Queued);
    assert_eq!(read_here(&host), (0, 0), "L0");
    let (window, _rt) = open_drawn(&host, Surface::Models);
    assert_eq!(read_here(&host), (0, 0), "L1");
    assert_eq!(host.custom_list(), CustomListState::NotRead, "it is not said to be empty either");

    poll_until(&host, "the restore", settled);
    let models = host.models_snapshot();
    assert!(matches!(models.engine.facts, EngineModelFacts::Ready(_)), "{:?}", models.engine);
    assert_eq!(host.custom_list(), CustomListState::Loaded);
    assert_eq!(models.custom_providers.unwrap().entries().len(), 1);
    assert_eq!(host.chat(window).unwrap().directory, other);
    assert_eq!(host.window(window).unwrap().surface, Surface::Conversation);
    assert_eq!(host.draft(window), "carry on");
    assert_eq!(host.workspaces_snapshot().open.len(), 1, "the window left the folder it started in");
    assert_eq!(read_here(&host), (0, 0), "L2");
}

#[test]
fn a_volume_that_does_not_answer_holds_up_no_frame_and_links_still_open_in_their_order() {
    let root = TempRoot::new("c4-slow-volume", BuildChannel::Dev);
    let outside = stored_models(&root);
    let (folder, other) = (outside.config().workspace.unwrap(), other_folder(&outside));
    let gate = Arc::new(StepGate::default());
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    composed.environment.workspace_fs = Some(Arc::new(SlowVolume(Arc::clone(&gate))));
    let host = composed.desktop_host(outside.config());
    let missing = format!("{}%2Fnever-created", encoded(&folder));
    for link in [
        String::from("codepuppy://chat?prompt=here"),
        format!("codepuppy://chat?directory={}&prompt=there", encoded(&other)),
        format!("codepuppy://chat?directory={missing}&prompt=nowhere"),
        String::from("codepuppy://settings?section=memory"),
    ] {
        assert_eq!(host.ingest_deep_link(&link).unwrap(), LinkOutcome::Queued);
    }
    let begun = Instant::now();
    let (window, mut rt) = open_drawn(&host, Surface::Models);
    host.settings_action(window, SettingsAction::SetTheme(ThemeChoice::Dark)).unwrap();
    rt.frame(0.1);
    assert!(begun.elapsed() < StepGate::PATIENCE / 2, "the window drew while the volume kept its answer");
    assert_eq!(host.chat(window), None, "no folder is open before it is known");
    // Everything else is restored meanwhile.
    poll_until(&host, "the models", |host| host.custom_list() == CustomListState::Loaded);
    assert_eq!(host.window(window).unwrap().surface, Surface::Models, "a later link does not overtake");

    gate.release(1);
    poll_until(&host, "the folder", |host| host.chat(window).is_some());
    assert_eq!(host.chat(window).unwrap().directory, folder);
    assert_eq!(host.draft(window), "here", "a link without a folder waited for the window's own");
    gate.release(2);
    poll_until(&host, "the linked folder", |host| host.chat(window).unwrap().directory == other);
    assert_eq!(host.draft(window), "there");
    gate.open();
    poll_until(&host, "the last link", |host| host.window(window).unwrap().surface == Surface::Settings);
    assert_eq!(host.chat(window).unwrap().directory, other, "a folder that does not exist changes nothing");
    assert!(matches!(host.job_error(window), Some(HostError::Workspace(_))), "and the window says so");
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Memory));
}

#[test]
fn a_window_closed_before_its_folder_is_known_leaves_no_workspace_open() {
    let root = TempRoot::new("c4-closed-early", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let gate = Arc::new(StepGate::default());
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    composed.environment.workspace_fs = Some(Arc::new(SlowVolume(Arc::clone(&gate))));
    let host = composed.desktop_host(outside.config());
    let (window, rt) = open_drawn(&host, Surface::Conversation);
    gate.wait_entered(1);
    drop(rt);
    host.close_window(window);
    gate.open();
    poll_until(&host, "the restore", settled);
    assert_eq!(host.workspaces_snapshot().open, []);
}

#[test]
fn an_endpoint_added_before_the_restore_keeps_the_stored_ones() {
    let root = TempRoot::new("c4-early-endpoint", BuildChannel::Dev);
    let outside = stored_models(&root);
    let host = outside.start(&root);
    host.edit_custom_providers(CustomProviderEdit::Add(endpoint("beta", "https://beta.example.test/v1"))).unwrap();
    drop(host);
    let host = outside.start(&root);
    let (_, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", settled);
    let list = host.models_snapshot().custom_providers.unwrap();
    let ids: Vec<&str> = list.entries().iter().map(|entry| entry.provider_id.as_str()).collect();
    assert_eq!(ids, ["acme", "beta"]);
}

#[test]
fn asking_for_models_before_the_stored_ones_are_read_asks_no_engine_for_what_is_on_disk() {
    let root = TempRoot::new("c4-early-picker", BuildChannel::Dev);
    let outside = stored_models(&root);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    host.models_action(window, feature_models::FeatureAction::TogglePicker).unwrap();
    poll_until(&host, "the restore", settled);
    let discovered = |host: &DesktopHost| {
        let asked = host.runtime_diagnostics().separate_activations();
        asked.get(&ActivationReason::CapabilityDiscovery).copied()
    };
    assert_eq!(discovered(&host), None, "the last run said which models there are");
    drop(host);

    // Without a run that ever said, the same press asks the engine, once the start knows that.
    let fresh = TempRoot::new("c4-early-picker-fresh", BuildChannel::Dev);
    let host = outside.start(&fresh);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    host.models_action(window, feature_models::FeatureAction::TogglePicker).unwrap();
    poll_until(&host, "the engine", |host| discovered(host) == Some(1));
}

#[test]
fn a_send_pressed_before_the_stored_models_are_read_goes_out_once_they_are() {
    let root = TempRoot::new("c4-early-send", BuildChannel::Dev);
    let outside = left_by_a_run(&root, &[(BYOK, "deepseek-chat")], save_own_key);
    // The disk keeps what the last run registered to itself for a while.
    let gate = Arc::new(StepGate::default());
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    let stored = composed.environment.registration.take().unwrap();
    composed.environment.registration = Some(Box::new(SlowRegistration(Arc::clone(&gate), stored)));
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
    host.models_action(window, feature_models::FeatureAction::Select(model)).unwrap();
    press_send(&host, window, "early");
    host.models_action(window, feature_models::FeatureAction::Send).unwrap();
    poll_until(&host, "the read of the models", |_| gate.entered() == 1);
    assert_eq!(on_its_way(&host, window), ["early"], "nothing is lost meanwhile");
    assert_eq!(outside.engine.start_count(), 0, "and no engine is asked for what is on disk");

    gate.open();
    poll_until(&host, "the prompt", |_| !outside.engine.prompts.submitted().is_empty());
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 1, "two presses of one draft are one prompt");
    assert_eq!((host.draft(window).as_str(), host.job_error(window)), ("", None));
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

/// One read goes wrong as the application starts, as while another program holds the file. What is stored is there all
/// the same: it is read again in the same run, as soon as it can be, and everybody hears of it. Until then nobody asks
/// the key store for it.
#[cfg(unix)]
#[test]
fn what_a_start_could_not_read_of_the_sign_in_is_in_force_once_it_can_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("c4-read-later", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    let (window, rt) = open_drawn(&first, Surface::Account);
    sign_in(&first, &outside, window, SUBJECT);
    save_own_key(&first);
    first.flush_background();
    drop((rt, first));
    let layout = root.compose().layout;
    // It said that an earlier sign-in is over and could not be removed: it is about none any more.
    let note = layout.path(LayoutKey::State).join("signed-out.json");
    std::fs::write(&note, b"").unwrap();
    let in_force =
        |host: &DesktopHost| (published_account(host), host.account_service().unwrap().byok_status().configured.len());
    let statuses = || {
        let sent = outside.http.sent();
        sent.iter().filter(|one| one.bearer && one.url.ends_with("/v1/cloud/account-status")).count()
    };
    let everything = (Some(String::from(SUBJECT)), 1);
    let cases = [
        (layout.path(LayoutKey::Auth).to_path_buf(), (None, 1)),
        (note, (None, 1)),
        (layout.path(LayoutKey::ByokKeys).to_path_buf(), (everything.0.clone(), 0)),
    ];
    for (file, meanwhile) in cases {
        let allow = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        let before = statuses();
        allow(0o000);
        let host = outside.start(&root);
        let (_, rt) = open_drawn(&host, Surface::Account);
        poll_until(&host, "the restore", settled);
        let asked = outside.keys.asked();
        let some_time_passes = || {
            outside.clock.advance_millis(5_000);
            host.poll_background();
            poll_until(&host, "another look", settled);
        };
        for _ in 0..3 {
            assert_eq!((in_force(&host), outside.keys.asked()), (meanwhile.clone(), asked), "{}", file.display());
            some_time_passes();
        }
        allow(0o600);
        some_time_passes();
        assert_eq!(
            (in_force(&host), host.unreadable_credentials()),
            (everything.clone(), vec![]),
            "{}",
            file.display()
        );
        assert!(statuses() > before, "the platform is asked what the account may use");
        assert_eq!(restored(&host).len(), 6, "all of it is one start");
        drop((rt, host));
    }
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
    host.run_command(window, Command::ThemeToggle).unwrap();
    assert_eq!(host.window(window).unwrap().theme, Some(ThemeChoice::Dark));
    gate.open();
    poll_until(&host, "the sign-in", |host| published_account(host).as_deref() == Some(SUBJECT));
    host.flush_background();
    let sent = outside.http.sent();
    let (exchanges, after): (Vec<_>, Vec<_>) = sent.iter().partition(|one| one.url.ends_with("/auth/token"));
    assert_eq!(exchanges.len(), 1, "one code, one exchange: {sent:?}");
    assert!(!exchanges[0].bearer && sent[0].url == exchanges[0].url, "the exchange comes first: {sent:?}");
    // What follows is what its page shows of the signed-in account, each asked for once.
    let shown =
        ["/v1/cloud/account-status", "/v1/account/summary", "/v1/billing/transactions?view=statement&limit=200"];
    assert_eq!(after.len(), shown.len(), "{sent:?}");
    assert!(after.iter().zip(shown).all(|(one, path)| one.bearer && one.url.ends_with(path)), "{sent:?}");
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
    assert_eq!(
        names(&parts),
        ["cloud-runs", "model-catalog", "scheduler", "sqlite", "stored-sign-in", "window-layout"]
    );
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
fn pending_cloud_runs_are_of_the_account_that_was_restored_and_wait_once_it_leaves() {
    let root = TempRoot::new("c4-cloud", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let first = outside.start(&root);
    let (window, rt) = open_drawn(&first, Surface::Account);
    sign_in(&first, &outside, window, SUBJECT);
    // The request leaves this machine and its answer is lost before the network goes away.
    outside.http.fail(TransportFailure::ConnectionLost);
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let outcome = first.cloud_dispatch(&call).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Unconfirmed { .. }), "the answer was lost: {outcome:?}");
    let sends = || outside.http.sent().iter().filter(|sent| sent.url.ends_with("/v1/cloud/jobs")).count();
    let before = sends();
    drop((rt, first));

    let host = outside.start(&root);
    assert!(host.cloud_snapshot().is_none(), "the runs are not read before the first frame");
    let (window, _rt) = open_drawn(&host, Surface::Account);
    poll_until(&host, "the restore", settled);
    let pending = host.cloud_snapshot().unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert_eq!(Some(&pending[0].account), host.account_snapshot().unwrap().account.as_ref());
    assert_eq!(host.epoch_log().last().unwrap().waiting_cloud_runs, 0);
    assert_eq!(sends(), before, "a restart never sends it again");

    sign_out(&host, window);
    assert_eq!(host.cloud_snapshot().unwrap().pending, pending, "nothing of it is gone");
    assert_eq!(host.epoch_log().last().unwrap().waiting_cloud_runs, 1);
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
