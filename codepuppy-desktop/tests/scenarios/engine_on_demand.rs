//! Scenario (C4, AC-04, AC-14, RT-04, RT-07..RT-10): the engine as a host in Production uses it. It
//! starts when something first needs it, once for everybody who waits; a prompt that waits is not
//! recorded as sent and its draft stays until the engine admitted it; a running turn keeps the
//! engine, idleness reclaims it and the next prompt starts it again; an account change ends what
//! was asked for under the earlier account; an engine someone else runs is only ever left.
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
use std::time::Duration;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, RunPhase, ScheduleSpec, TurnOutcome};
use codepuppy_contracts::entities::{AccountEpoch, AutomationId, EnginePurpose, ServerOwner, WindowId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::ports::{ClockPort, SequentialIdMint};
use codepuppy_contracts::primitives::LeaseOwner;
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState, StartupPhase};
use codepuppy_desktop::composition::engine::{
    EngineAnswer, EngineChild, EngineDemand, EngineHold, EngineInstanceId, EngineSite, EngineStart,
};
use codepuppy_desktop::runtime::resource_registry::DataRootKey;
use codepuppy_desktop::runtime::{AcquireError, ResourceKind, RuntimeDiagnostics, StartFailure};
use codepuppy_desktop::{
    CommandEngineActivator, DesktopHost, EngineActivatorPort, EngineLauncher, EngineRuntimePorts, LazyEngine, Surface,
    WindowShell,
};
use codepuppy_platform::ProcessSpec;
use codepuppy_session::timeline::{EventSeq, LiveEvent, TimelineEvent};
use codepuppy_session::{ControlFailure, EngineControl, EngineControlPort};
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{Message, Node};
use feature_automation::FeatureAction as AutomationAction;
use feature_models::FeatureAction as ModelsAction;
use production::*;
use support::*;

const SUBJECT: &str = "acct_user_1";

/// A signed-in host over `root` whose last engine run registered the platform model.
fn signed_in_host(root: &TempRoot, outside: &Outside) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
    write_engine_models(&root.compose(), &[(PLATFORM, "fable")]);
    outside.engine.registers(&[(PLATFORM, "fable")]);
    let host = outside.start(root);
    let (window, rt) = open_drawn(&host, Surface::Models);
    sign_in(&host, outside, window, SUBJECT);
    pick_platform_model(&host, window);
    assert_eq!(outside.engine.start_count(), 0, "signing in and drawing a window start no engine");
    assert_eq!(host.resource_states(ResourceKind::Engine), [], "the engine is dormant");
    (host, window, rt)
}

fn engine_states(host: &DesktopHost) -> Vec<RuntimeState> {
    host.resource_states(ResourceKind::Engine)
}

/// Whether the models page of `window` says that no engine took the prompt.
fn says_engine_offline(host: &DesktopHost, window: WindowId) -> bool {
    matches!(
        host.page(window).unwrap().find("models/send-blocked"),
        Some(Node::Alert { message, .. } | Node::Notice { message, .. })
            if *message == Message::ConversationEngineOffline.key()
    )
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

#[test]
fn the_first_prompt_starts_the_engine_once_and_leaves_the_draft_until_it_is_admitted() {
    let root = TempRoot::new("c4-first-send", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    let gate = outside.engine.hold_starts();

    press_send(&host, window, "hello");
    gate.wait_entered(1);
    host.poll_background();
    assert_eq!(host.draft(window), "hello", "the draft stays while the engine starts");
    assert!(host.session_snapshot().submissions.is_empty(), "nothing is recorded as sent before there is an engine");
    assert!(outside.engine.prompts.submitted().is_empty());
    // An impatient second press of the same draft adds nothing.
    host.models_action(window, ModelsAction::Send).unwrap();

    gate.open();
    poll_until(&host, "the prompt", |_| !outside.engine.prompts.submitted().is_empty());
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 1, "one press, one prompt");
    assert_eq!(host.draft(window), "", "an admitted prompt leaves the composer");
    assert_eq!(engine_states(&host), [RuntimeState::Ready]);

    press_send(&host, window, "and again");
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 2);
    assert_eq!(outside.engine.start_count(), 1, "a running engine is used, not started again");
    let diagnostics = host.runtime_diagnostics();
    assert_eq!(diagnostics.phase(), StartupPhase::L3);
    assert_eq!(diagnostics.unintended_activations(), 0);
    let frame = diagnostics.frame();
    assert_eq!((frame.sync_network(), frame.blocking_io()), (0, 0), "the frame thread asked nobody outside");
}

#[test]
fn an_engine_that_does_not_start_leaves_nothing_sent_and_the_next_press_asks_again() {
    let root = TempRoot::new("c4-start-fails", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    outside.engine.fail_next_start("engine-exited");

    press_send(&host, window, "keep me");
    poll_until(&host, "the refusal", |host| host.pending_background_jobs() == 0);
    assert!(says_engine_offline(&host, window), "the window says that nothing was sent");
    assert_eq!(host.draft(window), "keep me");
    assert!(host.session_snapshot().latest.is_empty(), "nothing reached the session domain");
    assert!(outside.engine.prompts.submitted().is_empty());

    host.models_action(window, ModelsAction::Send).unwrap();
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 1, "a failure is not permanent");
    assert!(!says_engine_offline(&host, window));
}

#[test]
fn two_windows_share_one_start_and_a_closed_window_takes_nothing_from_the_other() {
    let root = TempRoot::new("c4-two-windows", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, first, _rt) = signed_in_host(&root, &outside);
    let (second, _rt2) = open_drawn(&host, Surface::Models);
    pick_platform_model(&host, second);
    let gate = outside.engine.hold_starts();

    press_send(&host, first, "from the first");
    press_send(&host, second, "from the second");
    gate.wait_entered(1);
    host.close_window(first);
    gate.open();
    poll_until(&host, "both prompts", |_| outside.engine.prompts.submitted().len() == 2);
    host.flush_background();
    assert_eq!(outside.engine.start_count(), 1, "one start serves both");
    assert_eq!(host.draft(second), "");
    assert_eq!(engine_states(&host), [RuntimeState::Ready], "closing a window does not stop a shared engine");
}

#[test]
fn a_running_turn_keeps_the_engine_and_idleness_reclaims_it_without_forgetting_anything() {
    let root = TempRoot::new("c4-idle", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    press_send(&host, window, "work");
    host.flush_background();
    let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();

    outside.idle();
    for _ in 0..20 {
        host.poll_background();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(outside.engine.stop_count(), 0, "a turn that runs is not idle, however long it takes");

    let generation = outside.engine.starts.lock().unwrap()[0].generation;
    let event = LiveEvent { generation, seq: EventSeq::new(1), event: TimelineEvent::ExecutionIdle };
    host.session_live_event(session, event);
    host.poll_background();
    let before = (host.account_snapshot(), host.settings_snapshot());
    outside.idle();
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
    poll_until(&host, "dormancy", |host| engine_states(host).iter().all(|state| *state == RuntimeState::Dormant));
    assert_eq!((host.account_snapshot(), host.settings_snapshot()), before, "reclaiming loses no authorization");
    assert_eq!(host.status().models, Message::StatusReady, "what the last engine registered is still offered");

    press_send(&host, window, "more work");
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 2);
    let starts = outside.engine.starts.lock().unwrap();
    assert_eq!(starts.len(), 2);
    assert!(starts[1].generation > starts[0].generation, "every engine has a generation of its own");
}

#[test]
fn an_account_change_ends_a_waiting_prompt_and_disposes_of_the_late_engine() {
    let root = TempRoot::new("c4-account", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    let gate = outside.engine.hold_starts();
    press_send(&host, window, "for the first account");
    gate.wait_entered(1);

    sign_out(&host, window);
    gate.open();
    poll_until(&host, "the late engine's end", |_| outside.engine.stop_count() == 1);
    host.flush_background();
    assert!(outside.engine.prompts.submitted().is_empty(), "nothing goes out under another account");
    assert_eq!(host.draft(window), "for the first account");
    assert_eq!(outside.engine.start_count(), 1);
}

#[test]
fn unknown_registrations_are_discovered_by_starting_the_engine_and_counted_as_that() {
    let root = TempRoot::new("c4-discover", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(BYOK, "deepseek-chat")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    assert_eq!(outside.engine.start_count(), 0, "not knowing the models is no reason to start by itself");

    press_send(&host, window, "which model?");
    poll_until(&host, "the registrations", |host| {
        host.models_snapshot().engine.facts != codepuppy_contracts::models::EngineModelFacts::NotReady
    });
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    host.models_action(window, ModelsAction::Send).unwrap();
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 1);
    assert_eq!(outside.engine.start_count(), 1);
    let separate = host.runtime_diagnostics().separate_activations();
    assert_eq!(separate.get(&ActivationReason::CapabilityDiscovery), Some(&1));
}

#[test]
fn an_automation_runs_on_its_own_engine_and_one_that_does_not_start_leaves_no_run() {
    let root = TempRoot::new("c4-automation", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Automations);
    let id = AutomationId::new("daily").unwrap();
    host.upsert_automation(hourly("daily")).unwrap();
    outside.engine.fail_next_start("engine-exited");
    host.automation_action(window, AutomationAction::RunNow(id.clone())).unwrap();
    host.flush_background();
    assert!(host.automation_snapshot().unwrap().runs.is_empty(), "a refused run leaves nothing to reconcile");
    assert!(host.job_error(window).is_some());

    host.automation_action(window, AutomationAction::RunNow(id)).unwrap();
    host.flush_background();
    let run = host.automation_snapshot().unwrap().runs[0].clone();
    assert!(matches!(run.phase, RunPhase::Running { .. }), "{:?}", run.phase);
    assert_eq!(outside.engine.starts_for(EnginePurpose::Automation), 2);
    assert_eq!(outside.engine.starts_for(EnginePurpose::Interactive), 0, "a run never takes the chat's engine");

    outside.idle();
    host.poll_background();
    assert_eq!(outside.engine.stop_count(), 0, "the run keeps its engine");
    host.settle_automation(&run.run_id, TurnOutcome::Cancelled).unwrap();
    host.poll_background();
    outside.idle();
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
}

#[test]
fn quitting_stops_an_engine_this_process_started_and_only_leaves_an_external_one() {
    for (engine, stopped, left) in [(CountingEngine::managed(), 1, 0), (CountingEngine::external(), 0, 1)] {
        let root = TempRoot::new("c4-quit", BuildChannel::Dev);
        let outside = Outside::new(engine);
        let (host, window, _rt) = signed_in_host(&root, &outside);
        press_send(&host, window, "last words");
        host.flush_background();
        let report = host.shutdown(Duration::from_secs(5));
        assert_eq!(report.owned_children_remaining, 0);
        assert_eq!((report.stopped, report.disconnected), (stopped, left));
        assert_eq!((outside.engine.stop_count(), outside.engine.disconnect_count()), (stopped, left));

        press_send(&host, window, "too late");
        host.poll_background();
        assert_eq!(outside.engine.start_count(), 1, "nothing starts after the end");
        assert_eq!(host.draft(window), "too late");
    }
}

// ── the engine itself ───────────────────────────────────────────────────────────────────────

fn lazy(activator: Arc<dyn EngineActivatorPort>) -> (Arc<LazyEngine>, Arc<codepuppy_contracts::ports::ManualClock>) {
    let clock = clock();
    let site = EngineSite {
        channel: BuildChannel::Dev,
        data_root: DataRootKey::of_path(&std::env::temp_dir()),
        account_epoch: AccountEpoch::new(1),
        generation: GENERATION,
    };
    let ids = Arc::new(SequentialIdMint::default());
    let engine = LazyEngine::new(activator, site, clock.clone(), ids, Arc::new(RuntimeDiagnostics::default()));
    (Arc::new(engine), clock)
}

#[test]
fn an_engine_held_for_work_that_never_runs_is_given_back() {
    let activator = CountingEngine::managed();
    let (engine, clock) = lazy(activator.clone());
    let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let key = engine.key(EnginePurpose::Interactive).unwrap();
    let work = EngineHold::new(Arc::clone(&engine), held);
    assert_eq!(engine.registry().view(&key).unwrap().occupancy.leases, 1);
    drop(work);
    assert_eq!(engine.registry().view(&key).unwrap().occupancy.leases, 0, "refused work holds nothing");
    clock.advance_millis(3_600_000);
    engine.registry().tick();
    while activator.stop_count() == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_control_never_starts_an_engine_and_reaches_the_one_that_runs() {
    let activator = CountingEngine::managed();
    let (engine, _clock) = lazy(activator.clone());
    let session = codepuppy_contracts::entities::SessionId::new("ses_1").unwrap();
    let stop = EngineControl::Interrupt { session, turn: None };
    assert_eq!(engine.control(&stop), Err(ControlFailure::EngineOffline));
    assert_eq!(activator.start_count(), 0, "there is no turn to stop without an engine");
    let answer = engine.request(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let held = match answer {
        EngineAnswer::Ready(held) => held,
        EngineAnswer::Starting(starting) => engine.wait(&starting).unwrap(),
    };
    engine.give_back(held);
    assert_eq!(engine.control(&stop), Ok(()));
    assert_eq!(activator.controls.sent(), [stop]);
}

/// A launcher whose engine is a real child process that answers nothing.
struct SilentChild {
    connects: bool,
}

impl EngineLauncher for SilentChild {
    fn engine_command(&self, _start: &EngineStart) -> Result<ProcessSpec, StartFailure> {
        Ok(ProcessSpec::new("/bin/sleep", std::env::temp_dir()).arg("30"))
    }

    fn connect_engine(
        &self,
        start: &EngineStart,
        instance: EngineInstanceId,
        child: Option<EngineChild<'_>>,
    ) -> Result<EngineRuntimePorts, StartFailure> {
        let child = child.expect("a managed engine has a child");
        assert!(child.supervisor.pid(child.id).is_some(), "the child runs while the launcher connects");
        if !self.connects {
            return Err(StartFailure::clean("engine-not-ready"));
        }
        CountingEngine::managed().activate_engine(start).map(|ports| EngineRuntimePorts { instance, ..ports })
    }
}

#[cfg(unix)]
#[test]
fn a_supervised_engine_process_ends_with_its_instance_and_with_a_start_that_failed() {
    let failing = Arc::new(CommandEngineActivator::command(Arc::new(SilentChild { connects: false })));
    let (engine, _) = lazy(failing.clone());
    let demand = EngineDemand::user("conversation.send");
    let refused = engine.request_blocking(LeaseOwner::Application, demand).unwrap_err();
    assert!(matches!(refused, AcquireError::StartFailed(failure) if failure.cleaned_up));
    assert_eq!(failing.supervised(), 0, "a failed start leaves no child behind");

    let running = Arc::new(CommandEngineActivator::command(Arc::new(SilentChild { connects: true })));
    assert_eq!(running.engine_owner(), ServerOwner::Managed);
    let (engine, _) = lazy(running.clone());
    let held = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
    assert_eq!(running.supervised(), 1);
    engine.give_back(held);
    let report = engine.registry().shutdown_and_drain(Duration::from_secs(5));
    assert_eq!((report.stopped, report.owned_children_remaining), (1, 0));
    assert_eq!(running.supervised(), 0);
}
