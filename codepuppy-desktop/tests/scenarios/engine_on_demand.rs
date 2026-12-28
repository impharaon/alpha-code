//! Scenario (C4, AC-04, AC-14, RT-04, RT-07..RT-10): the engine as a host in Production uses it. It
//! starts when something first needs it, once for everybody who waits; a prompt that waits is not
//! recorded as sent and is on its way until the engine admitted it; a running turn keeps the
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

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_account::{Command as AccountCommand, PlatformPurposeScope, TokenPurpose};
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec, TurnOutcome};
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, AutomationId, CanonicalDirectory, EngineGeneration, EnginePurpose, InboxItemId,
    ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId};
use codepuppy_contracts::ports::{ClockPort, SequentialIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, LeaseOwner, Redacted};
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState, StartupPhase};
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, SendFailure};
use codepuppy_desktop::bindings::gone::GONE_KEY;
use codepuppy_desktop::composition::engine::{
    Aspect, EngineAnswer, EngineDemand, EngineHold, EngineInstanceId, EngineSite, EngineStart,
};
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::{CancelFlag, DataRootKey};
use codepuppy_desktop::runtime::{
    AcquireError, ResourceKind, RuntimeDiagnostics, StartFailure, StopReport, TaskSubmitError,
};
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, EngineActivatorPort, EngineRuntimePorts, HostError, HostSeams, LazyEngine,
    Surface, WindowShell, compose_for_profile,
};
use codepuppy_engine::{ConnectionPhase, EngineApproval, EngineLiveNotification, ManagedLimits, ManagedNodeRuntime};
use codepuppy_permissions::directory_fence::folder_rule;
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_permissions::fingerprint::{ApprovalAction, OutboundTransport};
use codepuppy_permissions::rules::{AccountPartition, PolicyPartition, SavedAt, WorkspacePartition};
use codepuppy_platform::system::log_files::LogFiles;
use codepuppy_platform::{HostTarget, ProcessSpec, RunningInstance, host_target};
use codepuppy_session::SessionTimeline;
use codepuppy_session::timeline::{
    EventSeq, ExecutionStatus, HistoryExecution, HistorySnapshot, LiveEvent, MessageRole, TimelineEvent,
    TimelineMessage,
};
use codepuppy_session::{ControlFailure, EngineControl, EngineControlPort};
use codepuppy_ui::host::{Env, PowerEvent, Runtime};
use codepuppy_ui::{Message, Node};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction};
use feature_models::FeatureAction as ModelsAction;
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

/// A signed-in host over `root` whose engine registers the platform model once it runs. The one it warmed up
/// is gone again.
fn signed_in_host(root: &TempRoot, outside: &Outside) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
    signed_in_host_with(root, outside, &[(PLATFORM, "fable")])
}

/// [`signed_in_host`] whose engine registers `models`.
fn signed_in_host_with(
    root: &TempRoot,
    outside: &Outside,
    models: &[(&str, &str)],
) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
    outside.engine.registers(models);
    let host = outside.start(root);
    let (window, rt) = open_drawn(&host, Surface::Models);
    after_the_warm_up(&host, outside);
    sign_in(&host, outside, window, SUBJECT);
    pick_platform_model(&host, window);
    assert_eq!(outside.engine.start_count(), 0, "signing in and drawing a window start no engine");
    assert!(engine_states(&host).iter().all(|state| *state == RuntimeState::Dormant));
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
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
    }
}

#[test]
fn the_first_prompt_starts_the_engine_once_and_is_on_its_way_until_it_is_admitted() {
    let root = TempRoot::new("c4-first-send", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    let gate = outside.engine.hold_starts();

    press_send(&host, window, "hello");
    gate.wait_entered(1);
    host.poll_background();
    assert_eq!((host.draft(window).as_str(), on_its_way(&host, window)), ("", vec![String::from("hello")]));
    assert!(host.session_snapshot().submissions.is_empty(), "nothing is recorded as sent before there is an engine");
    assert!(outside.engine.prompts.submitted().is_empty());
    // An impatient second press adds nothing.
    host.models_action(window, ModelsAction::Send).unwrap();

    gate.open();
    poll_until(&host, "the prompt", |_| !outside.engine.prompts.submitted().is_empty());
    host.flush_background();
    let sent = outside.engine.prompts.submitted();
    assert_eq!(sent.len(), 1, "one press, one prompt");
    // The engine says what it took in.
    outside.engine.live.report(EngineLiveNotification::SessionEvent {
        session: sent[0].session_id.clone().unwrap(),
        directory: Ok(sent[0].directory.clone()),
        event: LiveEvent {
            generation: outside.engine.started()[0].generation,
            seq: EventSeq::new(1),
            event: TimelineEvent::MessageStarted {
                message_id: sent[0].message_id.clone(),
                role: MessageRole::User,
                turn_id: None,
            },
        },
    });
    poll_until(&host, "what the engine says of it", |host| on_its_way(host, window).is_empty());
    assert_eq!((host.draft(window).as_str(), on_its_way(&host, window)), ("", Vec::new()));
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

/// AC-21: whoever is told to connect again when a part of the application is gone tries that for ever.
#[test]
fn a_part_of_the_application_that_is_gone_is_named_in_the_window() {
    let root = TempRoot::new("c4-part-gone", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    let says = || match host.page(window).unwrap().find("models/send-blocked") {
        Some(Node::Alert { message, .. }) => Some(*message),
        _ => None,
    };
    let parts = [
        ("engine-node-missing", Message::ConversationNodeMissing),
        ("engine-files-missing", Message::ConversationEngineIncomplete),
        ("engine-not-installed", Message::ConversationEngineIncomplete),
        ("engine-chats-not-copied", Message::ConversationChatsNotCopied),
    ];
    // The engine was whole before, so it is known which models it has.
    host.models_action(window, ModelsAction::TogglePicker).unwrap();
    poll_until(&host, "the models", |host| host.models_snapshot().engine.facts != EngineModelFacts::NotReady);
    host.models_action(window, ModelsAction::TogglePicker).unwrap();
    poll_until(&host, "the idle stop", |_| {
        outside.idle();
        outside.engine.stop_count() == 1
    });
    for (starts, (code, message)) in (2..).zip(parts) {
        outside.engine.fail_next_start(code);
        press_send(&host, window, "keep me");
        poll_until(&host, "the refusal", |host| {
            outside.engine.start_count() == starts && host.pending_background_jobs() == 0
        });
        assert_eq!(says(), Some(message.key()), "{code}");
        assert_eq!(host.draft(window), "keep me");
    }
    assert!(outside.engine.prompts.submitted().is_empty());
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

    let generation = outside.engine.started()[0].generation;
    let event = LiveEvent { generation, seq: EventSeq::new(1), event: TimelineEvent::ExecutionIdle };
    host.session_live_event(session, event);
    // It is asked for the chats once more, as this one went on: the last use anybody has for it.
    host.poll_background();
    host.flush_background();
    let before = (host.account_snapshot(), host.settings_snapshot());
    outside.idle();
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
    poll_until(&host, "dormancy", |host| engine_states(host).iter().all(|state| *state == RuntimeState::Dormant));
    assert_eq!((host.account_snapshot(), host.settings_snapshot()), before, "reclaiming loses no authorization");
    assert_eq!(host.window_models(window).send_block, None, "what the last engine registered is still offered");

    press_send(&host, window, "more work");
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 2);
    let starts = outside.engine.started();
    assert_eq!(starts.len(), 2);
    assert!(starts[1].generation > starts[0].generation, "every engine has a generation of its own");
}

/// The platform takes no credential that has ended, and an automation at night has nobody who signs in again.
#[test]
fn credentials_are_renewed_before_they_end_and_at_once_after_a_sleep_past_their_end() {
    const MINUTE: u32 = 60_000;
    const MODEL_CATALOG: &str = include_str!(
        "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
    );
    let root = TempRoot::new("renewed-ahead", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, _window, _rt) = signed_in_host(&root, &outside);
    // The list of the models is asked for meanwhile, too. What it is answered is not what the issuer says.
    let models: serde_json::Value = serde_json::from_str(MODEL_CATALOG).unwrap();
    outside.http.always("/v1/models", &models["value"]);
    let asked = || outside.http.sent().iter().filter(|sent| sent.url.ends_with("/auth/token")).count();
    let calls_models = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
    let are_good = || host.account_service().unwrap().credential_for(calls_models).is_ok();
    let renews = || outside.http.answer(200, &token_response_at(SUBJECT, outside.clock.now_utc().epoch_millis()));
    let rests = || {
        for _ in 0..3 {
            host.poll_background();
            host.flush_background();
        }
    };
    // Nobody does anything. These are good for an hour.
    outside.clock.advance_millis(54 * MINUTE);
    rests();
    assert_eq!(asked(), 1, "the sign-in");
    outside.clock.advance_millis(MINUTE);
    renews();
    rests();
    assert_eq!(asked(), 2, "once, five minutes ahead");
    outside.clock.advance_millis(6 * MINUTE);
    assert!(are_good(), "the first ones ended a minute ago");

    let app = host.open_window(Surface::Conversation).app("Code Puppy (test)");
    let hears = app.on_power.unwrap();
    let mut rt = app.headless_runtime((1200.0, 800.0), Env::new(false, 2.0));
    rests();
    rt.update(|shell, tx| hears(shell, PowerEvent::WillSleep, tx));
    outside.clock.advance_millis(8 * 60 * MINUTE);
    assert!(!are_good());
    renews();
    rt.update(|shell, tx| hears(shell, PowerEvent::DidWake { user: true }, tx));
    // The host does not look at its clock here.
    let until = Instant::now() + Duration::from_secs(20);
    while asked() < 3 {
        assert!(Instant::now() < until, "nobody renews them");
        std::thread::sleep(Duration::from_millis(5));
    }
    rests();
    assert!(are_good());
    assert_eq!((asked(), account_of(&host).as_deref()), (3, Some(SUBJECT)));
}

/// The clock of the machine is wrong, and is set while the application runs. What the issuer gives for an hour is good
/// for an hour from its receipt, and is renewed five minutes before.
#[test]
fn credentials_last_as_long_as_they_were_given_for_whatever_the_clock_of_the_machine_shows() {
    const MINUTE: u32 = 60_000;
    let minutes = |count: i64| count * i64::from(MINUTE);
    for wrong in [70, -70] {
        let root = TempRoot::new("wrong-clock", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let shows = |by: i64| outside.clock.now_utc().checked_add_millis(minutes(by)).unwrap();
        outside.clock.set_wall(shows(wrong));
        // The issuer goes by its own clock.
        let (host, _window, rt) = signed_in_host(&root, &outside);
        let since = outside.clock.monotonic();
        let passed = || i64::try_from(outside.clock.monotonic().saturating_elapsed_since(since) / 1_000_000).unwrap();
        let renews = || outside.http.answer(200, &token_response_at(SUBJECT, fixtures::NOW_MS + passed()));
        let asked = || outside.http.sent().iter().filter(|sent| sent.url.ends_with("/auth/token")).count();
        let calls_models = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
        let are_good = || host.account_service().unwrap().credential_for(calls_models).is_ok();
        let rests = || {
            for _ in 0..3 {
                host.poll_background();
                host.flush_background();
            }
        };
        assert!(are_good(), "{wrong}: they were received this moment");
        outside.clock.advance_millis(50 * MINUTE);
        rests();
        assert_eq!((asked(), are_good()), (1, true), "{wrong}: only the sign-in");
        renews();
        outside.clock.advance_millis(5 * MINUTE + 1_000);
        rests();
        assert_eq!((asked(), are_good()), (2, true), "{wrong}: renewed before they end");

        // The clock is set right, or back by hours: these are as old as they are.
        outside.clock.set_wall(shows(-180));
        rests();
        assert_eq!((asked(), are_good()), (2, true), "{wrong}: no time has passed");
        renews();
        outside.clock.advance_millis(55 * MINUTE + 1_000);
        rests();
        assert_eq!((asked(), are_good()), (3, true), "{wrong}: renewed in time all the same");

        // Before the next start it is set back once more: nobody can tell any more how old these are.
        drop((host, rt));
        outside.clock.set_wall(shows(-180));
        let next = outside.start(&root);
        renews();
        for _ in 0..3 {
            next.poll_background();
            next.flush_background();
        }
        assert_eq!(asked(), 4, "{wrong}: so there are new ones");
    }
}

/// ADR-059#runtime: the engine hears every few minutes that a window has a folder open, which keeps the
/// folder open in the engine and not the engine: that one is reclaimed after ten minutes without work.
#[test]
fn a_folder_that_stays_open_keeps_no_idle_engine() {
    let root = TempRoot::new("c4-viewed", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    // The one that was warmed up heard of the folder, too, and is gone.
    outside.engine.live.viewed.lock().unwrap().clear();
    press_send(&host, window, "work");
    host.flush_background();
    let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();
    let generation = outside.engine.started()[0].generation;
    let event = LiveEvent { generation, seq: EventSeq::new(1), event: TimelineEvent::ExecutionIdle };
    host.session_live_event(session, event);
    // It is asked for the chats once more, as this one went on: the last use anybody has for it.
    host.poll_background();
    host.flush_background();
    let viewed = || outside.engine.live.viewed.lock().unwrap().len();
    poll_until(&host, "the first word of the folder", |_| viewed() == 1);
    outside.clock.advance_millis(6 * 60_000);
    poll_until(&host, "the next word of the folder", |_| viewed() == 2);
    assert_eq!(outside.engine.stop_count(), 0);
    outside.clock.advance_millis(6 * 60_000);
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
}

/// The answer to a prompt is lost, so its turn may run: the engine stays, however long the user takes
/// to look. Only the window it was sent from can look; once that one closed, nobody waits for it.
#[test]
fn an_unconfirmed_prompt_keeps_the_engine_for_as_long_as_its_window_can_look_for_it() {
    // The window closes while it says that the outcome is unknown, or before the answer is lost.
    for closes_first in [false, true] {
        let root = TempRoot::new("c4-unconfirmed", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let (host, window, _rt) = signed_in_host(&root, &outside);
        let (_other, _rt2) = open_drawn(&host, Surface::Models);
        let answer = outside.engine.prompts.hold();
        outside.engine.prompts.admissions.lock().unwrap().push_back(ambiguous(AmbiguousCause::Transport));
        press_send(&host, window, "did it arrive?");
        poll_until(&host, "the prompt", |_| answer.entered() == 1);
        if closes_first {
            host.close_window(window);
        }
        answer.open();
        host.flush_background();
        if !closes_first {
            outside.idle();
            for _ in 0..20 {
                host.poll_background();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(outside.engine.stop_count(), 0, "the turn it may have started was cut off");
            assert_eq!(engine_states(&host), [RuntimeState::Ready]);
            host.close_window(window);
        }
        outside.idle();
        poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
        assert_eq!(outside.engine.prompts.submitted().len(), 1, "it is never sent again");
    }
}

/// The first prompt of a chat waits, for the engine to start or for its answer, and the user begins another
/// new chat. What was sent stays with its own chat and its own model; the late answer neither fills nor
/// empties the new draft, and the window is not taken out of it.
#[test]
fn a_late_answer_finds_the_chat_it_is_for_and_not_the_new_chat_begun_meanwhile() {
    for (name, starting) in [("late-start", true), ("late-answer", false)] {
        let root = TempRoot::new(name, BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let both = [(PLATFORM, "fable"), (BYOK, "deepseek-chat")];
        let (host, window, _rt) = signed_in_host_with(&root, &outside, &both);
        // The user's own model is picked; without a pick a signed-in chat with usable balance runs on the platform's default.
        save_own_key(&host);
        let picked = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        host.models_action(window, ModelsAction::Select(picked.clone())).unwrap();
        let gate = if starting { outside.engine.hold_starts() } else { outside.engine.prompts.hold() };
        press_send(&host, window, "the first chat");
        poll_until(&host, "the wait", |_| gate.entered() == 1);

        host.conversation_action(window, ConversationAction::NewChat).unwrap();
        assert_eq!(host.draft(window), "", "{name}: it begins empty");
        assert_eq!(host.window_models(window).selected, None, "{name}: and without a pick");
        host.conversation_action(window, ConversationAction::EditDraft(String::from("the second"))).unwrap();
        gate.open();
        poll_until(&host, "the first prompt", |host| {
            outside.engine.prompts.submitted().len() == 1 && host.pending_background_jobs() == 0
        });
        assert_eq!(host.draft(window), "the second", "{name}");
        assert_eq!(host.chat(window).unwrap().session, None, "{name}: the window stays where the user is");

        host.models_action(window, ModelsAction::Send).unwrap();
        poll_until(&host, "the second prompt", |_| outside.engine.prompts.submitted().len() == 2);
        host.flush_background();
        let sent = outside.engine.prompts.submitted();
        let ran = |at: usize| (sent[at].text.as_str(), sent[at].model.clone());
        assert_eq!(ran(0), ("the first chat", Some(picked.engine_ref())), "{name}");
        assert_eq!(ran(1), ("the second", Some(model_ref(PLATFORM, "fable"))), "{name}");
        assert_ne!(sent[0].session_id, sent[1].session_id, "{name}");
        assert_eq!(host.chat(window).unwrap().session, sent[1].session_id, "{name}");
        // The first chat is there to be gone back to, on the model it was started with.
        host.open_chat_session(window, sent[0].session_id.clone()).unwrap();
        assert_eq!((host.draft(window), host.window_models(window).selected), (String::new(), Some(picked)), "{name}");
    }
}

/// The engine gets a chat with its first message. A window that goes back there before it did, or after it
/// refused that message, finds what was typed there: this is no chat that was deleted.
#[test]
fn a_chat_the_engine_did_not_get_yet_is_not_taken_for_a_deleted_one() {
    for name in ["back-start", "back-answer", "back-refused"] {
        let root = TempRoot::new(name, BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let (host, window, mut rt) = signed_in_host(&root, &outside);
        host.set_surface(window, Surface::Conversation);
        let gate = if name == "back-start" { outside.engine.hold_starts() } else { outside.engine.prompts.hold() };
        let is_refused = name == "back-refused";
        if is_refused {
            let failure = SendFailure::definite(DefiniteSendError::SelectionFailed);
            outside.engine.prompts.admissions.lock().unwrap().push_back(PromptAdmission::Rejected { failure });
        }
        press_send(&host, window, "the first chat");
        poll_until(&host, "the wait", |_| gate.entered() == 1);
        host.conversation_action(window, ConversationAction::NewChat).unwrap();
        if is_refused {
            gate.open();
            host.flush_background();
        }

        let directory = host.chat(window).unwrap().directory;
        let listed = host.session_snapshot().chats_in(&directory, "the first chat");
        let [first] = listed.as_slice() else { panic!("{name}: {listed:?}") };
        host.conversation_action(window, ConversationAction::OpenChat(first.session.clone())).unwrap();
        gate.open();
        poll_until(&host, "the first prompt", |host| {
            outside.engine.prompts.submitted().len() == 1 && host.pending_background_jobs() == 0
        });
        rt.frame(0.0);
        assert!(element(&rt, GONE_KEY).is_none(), "{name}: it is there");
        let left = is_refused.then_some("the first chat");
        assert_eq!(host.draft(window), left.unwrap_or_default(), "{name}");
        let snapshot = host.session_snapshot();
        assert_eq!(snapshot.unsent.of(Some(&first.session)), left, "{name}: and it outlives the application");
        assert_eq!(snapshot.chats_in(&directory, "the first chat"), listed, "{name}: it is still in the list");
    }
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
    let starting = outside.engine.hold_starts();
    let (window, _rt) = open_drawn(&host, Surface::Models);
    save_own_key(&host);

    // The engine that is warmed up does not run yet: the press waits for the same one.
    press_send(&host, window, "which model?");
    poll_until(&host, "the start", |_| starting.entered() == 1);
    starting.open();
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

/// The sign-in ends the start an open picker waits for, which was made for nobody signed in.
#[test]
fn a_picker_that_waits_for_the_models_gets_them_although_the_account_changes_meanwhile() {
    let root = TempRoot::new("c4-discover-account", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(PLATFORM, "fable")]);
    let host = outside.start(&root);
    let gate = outside.engine.hold_starts();
    let (window, _rt) = open_drawn(&host, Surface::Models);
    host.models_action(window, ModelsAction::TogglePicker).unwrap();
    poll_until(&host, "the start for nobody signed in", |_| gate.entered() == 1);
    sign_in(&host, &outside, window, "acct_c4");
    gate.open();
    poll_until(
        &host,
        "the models",
        |host| matches!(host.models_snapshot().engine.facts, EngineModelFacts::Ready(ref models) if models.len() == 1),
    );
    assert_eq!(host.runtime_diagnostics().separate_activations().get(&ActivationReason::CapabilityDiscovery), Some(&2));
}

#[test]
fn an_automation_runs_on_the_one_engine_and_one_that_does_not_start_leaves_no_run() {
    let root = TempRoot::new("c4-automation", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.give_own_model();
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
    assert_eq!(outside.engine.start_count(), 2, "a run takes the one engine there is");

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

/// An answer goes to the engine that asked. Once that was told to stop, or another one runs, it certainly reached nobody,
/// and none is started for it.
#[test]
fn an_answer_reaches_the_engine_that_asked_and_starts_none() {
    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_permissions::{ApprovalReplyPort, DomainError};

    let outside = CountingEngine::managed();
    let (engine, _clock) = lazy(outside.clone());
    let demand = || EngineDemand::user("conversation.send");
    let runs = || {
        let held = engine.request_blocking(LeaseOwner::Application, demand()).unwrap();
        let generation = held.ports().generation;
        engine.give_back(held);
        EpochFence { account_epoch: AccountEpoch::new(1), engine_generation: generation, workspace_id: None }
    };
    let answers = |name: &str, fence: &EpochFence| {
        let request = ApprovalRequestId::new(name).unwrap();
        [engine.reply_once(&request, fence), engine.reply_reject(&request, fence)]
    };
    let heard = || outside.approvals.0.lock().unwrap().len();

    let first = runs();
    let taken = answers("per_1", &first);
    engine.end_running(demand());
    let nobody = || [(); 2].map(|()| Err(MutationFailure::definite(DomainError::StaleFence)));
    let stopped = answers("per_2", &first);
    assert_eq!((taken, stopped, heard(), outside.start_count()), ([Ok(()), Ok(())], nobody(), 2, 1));
    let second = runs();
    assert!(second.engine_generation > first.engine_generation);
    assert_eq!((answers("per_3", &first), heard(), outside.start_count()), (nobody(), 2, 2));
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
    let session = SessionId::new("ses_1").unwrap();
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

/// A child the launcher may talk to while it connects.
struct EngineChild<'a> {
    supervisor: &'a codepuppy_platform::ProcessSupervisor,
    id: codepuppy_platform::SupervisedId,
}

/// What the test process handling below does not know: which command runs the engine and how to speak to it.
trait EngineLauncher: Send + Sync {
    fn engine_command(&self, start: &EngineStart) -> Result<ProcessSpec, StartFailure>;
    fn connect_engine(
        &self,
        start: &EngineStart,
        instance: EngineInstanceId,
        child: Option<EngineChild<'_>>,
    ) -> Result<EngineRuntimePorts, StartFailure>;
}

/// Runs test engines as supervised children, or connects to one that already runs.
struct CommandEngineActivator {
    owner: ServerOwner,
    launcher: Arc<dyn EngineLauncher>,
    supervisor: codepuppy_platform::ProcessSupervisor,
    next: std::sync::atomic::AtomicU64,
    running: std::sync::Mutex<std::collections::BTreeMap<EngineInstanceId, codepuppy_platform::SupervisedId>>,
}

impl CommandEngineActivator {
    fn command(launcher: Arc<dyn EngineLauncher>) -> Self {
        Self {
            owner: ServerOwner::Managed,
            launcher,
            supervisor: codepuppy_platform::ProcessSupervisor::new(),
            next: std::sync::atomic::AtomicU64::new(0),
            running: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        }
    }

    fn supervised(&self) -> usize {
        self.supervisor.len()
    }

    fn stop(&self, id: codepuppy_platform::SupervisedId, within_ms: u32) -> StopReport {
        match self.supervisor.release(id, Duration::from_millis(u64::from(within_ms))) {
            Some(codepuppy_platform::ReleaseOutcome::Stopped(codepuppy_platform::StopOutcome::Unreaped)) => {
                StopReport::Unconfirmed
            }
            Some(codepuppy_platform::ReleaseOutcome::Stopped(_) | codepuppy_platform::ReleaseOutcome::Disconnected)
            | None => StopReport::Released,
        }
    }
}

const FAILED_START_GRACE_MS: u32 = 2_000;

impl EngineActivatorPort for CommandEngineActivator {
    fn engine_owner(&self) -> ServerOwner {
        self.owner.clone()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        use std::sync::atomic::Ordering;
        let instance = EngineInstanceId(self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1));
        let id = if self.owner == ServerOwner::Managed {
            let spec = self.launcher.engine_command(start)?;
            self.supervisor.spawn_managed(&spec).map_err(|_| StartFailure::clean("engine-spawn-failed"))?
        } else {
            self.supervisor
                .track_external(self.owner.clone())
                .map_err(|_| StartFailure::clean("engine-owner-mismatch"))?
        };
        let child = (self.owner == ServerOwner::Managed).then_some(EngineChild { supervisor: &self.supervisor, id });
        match self.launcher.connect_engine(start, instance, child) {
            Ok(ports) => {
                self.running.lock().unwrap().insert(instance, id);
                Ok(ports)
            }
            Err(failure) => Err(match self.stop(id, FAILED_START_GRACE_MS) {
                StopReport::Released | StopReport::Outlived => failure,
                StopReport::Unconfirmed => StartFailure { cleaned_up: false, ..failure },
            }),
        }
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        let known = self.running.lock().unwrap().remove(&instance);
        known.map_or(StopReport::Released, |id| self.stop(id, within_ms))
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        let known = self.running.lock().unwrap().remove(&instance);
        if let Some(id) = known {
            self.supervisor.release(id, Duration::ZERO);
        }
    }

    fn is_behind(&self, _instance: EngineInstanceId, _aspect: Aspect) -> bool {
        false
    }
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

/// The activator Production uses, on `script` as the engine's entry, and the claim it was made for.
fn managed(root: &TempRoot, folder: &TempRoot, script: &str) -> (Arc<ManagedEngineActivator>, RunningInstance) {
    std::fs::create_dir_all(&folder.path).unwrap();
    let entry = folder.path.join("engine.mjs");
    std::fs::write(&entry, script).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let node = std::env::split_paths(&path).map(|folder| folder.join("node")).find(|file| file.is_file());
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(node.expect("the live tests need `node` on PATH")),
        // These entries enter no fence; that the module is there is all a start looks for.
        fence_addon: entry.clone(),
        office_manifest: entry.with_file_name("office-tools.json"),
        ext_plugin: None,
        entry,
    };
    let limits = ManagedLimits { drain: Duration::from_millis(300), ..ManagedLimits::DEFAULT };
    let config =
        ManagedEngineConfig { install, home: Some(folder.path.join("home")), limits, memory_inject_disabled: false };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator = ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap();
    (Arc::new(activator), instance)
}

fn wire_managed_ports(activator: &ManagedEngineActivator, standalone: bool) -> DesktopHost {
    use codepuppy_desktop::composition::account_link::AccountLink;
    use codepuppy_desktop::composition::engine::EngineLossWatcher;
    use codepuppy_desktop::{CompositionProfile, compose_for_profile};

    struct NoopWatcher;
    impl EngineLossWatcher for NoopWatcher {
        fn engine_lost(&self, _: EngineGeneration) {}
    }

    let aux_root = TempRoot::new("c4-aux-ports", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = aux_root.claim();
    let composed =
        compose_for_profile(CompositionProfile::Production, &aux_root.layout(), &roots, outside.seams(), instance)
            .unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    let host = composed.desktop_host(outside.config());
    if standalone {
        activator.watch_losses(Arc::new(NoopWatcher));
        activator.report_to(Arc::new(RuntimeDiagnostics::default()));
    }
    activator.answer_with(host.sidecar_answers());
    activator.leave_through(egress);
    activator.call_models_as(Arc::new(AccountLink::default()));
    host
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The server that speaks the engine's protocol.
fn protocol_engine() -> String {
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap()
}

/// The same server, where two prompts do more: "lose the stream" cuts every event stream before
/// anything about it is published, and "may I" asks for an approval before it runs.
fn eventful_engine() -> String {
    let (script, prompt) = (protocol_engine(), "function prompt(session, body) {\n");
    assert_eq!(script.matches(prompt).count(), 1);
    let more = r#"
  if (body.text === "lose the stream") {
    for (const stream of streams) stream.destroy()
    streams.clear()
  }
  if (body.text === "may I")
    publish("permission.asked", { id: "per_1", sessionID: session.id, action: "bash", resources: ["ls -la"] }, session)
"#;
    script.replace(prompt, &format!("{prompt}{more}"))
}

/// The turn of `session` as its timeline shows it: the texts the user sent and what it does now.
fn shown(host: &DesktopHost, session: &SessionId) -> (usize, Option<ExecutionStatus>) {
    let snapshot = host.session_snapshot();
    let timeline = snapshot.timeline(session);
    let of_user = |message: &&TimelineMessage| message.role == MessageRole::User;
    let sent = timeline.map_or(0, |timeline| timeline.messages().iter().filter(of_user).count());
    (sent, timeline.map(|timeline| timeline.status().clone()))
}

#[test]
fn what_a_real_engine_reports_reaches_the_timeline_and_the_end_of_a_turn_lets_the_engine_go() {
    let (root, folder) = (TempRoot::new("c4-live", BuildChannel::Dev), TempRoot::new("c4-live-app", BuildChannel::Dev));
    let outside = Outside::new(CountingEngine::managed());
    let (activator, instance) = managed(&root, &folder, &eventful_engine());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, mut rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    save_own_key(&host);
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();

    // The engine reports the end of this turn before it answers the prompt.
    press_send(&host, window, "hello engine");
    let session = || host.draft_key(window).and_then(|key| key.session);
    let ended = |host: &DesktopHost, sent: usize| {
        session().is_some_and(|session| shown(host, &session) == (sent, Some(ExecutionStatus::Idle)))
    };
    poll_until(&host, "the turn on the timeline", |host| ended(host, 1));
    poll_until(&host, "the admission", |host| host.draft(window).is_empty() && host.pending_background_jobs() == 0);

    // It asks for an approval: the card stands in the chat it came from and one answer settles it.
    press_send(&host, window, "may I");
    poll_until(&host, "the approval card", |host| host.pending_approvals().len() == 1);
    let card = host.pending_approvals().remove(0);
    assert_eq!((Some(card.session), card.title.as_str()), (session(), "bash: ls -la"));
    assert_eq!(card.facts.action, ApprovalAction::Shell { program: String::from("ls -la") });
    assert!(card.origin.is_some(), "the request came from the open workspace");
    // A window decides the card it drew.
    refresh(&mut rt);
    host.answer_approval(window, ApprovalAnswer::AllowOnce).unwrap().expect("a receipt");
    poll_until(&host, "the second turn", |host| ended(host, 2) && host.pending_background_jobs() == 0);
    assert_eq!(host.pending_approvals(), []);

    // Everything about this turn is lost with the stream: the history says that it ran and ended.
    press_send(&host, window, "lose the stream");
    poll_until(&host, "the turn from the history", |host| ended(host, 3));
    poll_until(&host, "the reads", |host| host.pending_background_jobs() == 0);

    // No turn holds the engine any more, so it is reclaimed and its process ends.
    assert_eq!(host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    let process = activator.process(EnginePurpose::Interactive).unwrap();
    let connection = process.connection().unwrap().clone();
    outside.idle();
    poll_until(&host, "the end of the idle engine", |_| activator.process(EnginePurpose::Interactive).is_none());
    assert!(!connection.subscription().is_connected() && connection.phase() == ConnectionPhase::Retired);
    assert!(ended(&host, 3), "stopping an idle engine changes nothing it said");

    // The next prompt goes to a new engine, whose stream is followed like the first one's.
    press_send(&host, window, "and again");
    poll_until(&host, "the turn on the next engine", |host| {
        session().is_some_and(|session| {
            let snapshot = host.session_snapshot();
            let generation = snapshot.timeline(&session).and_then(SessionTimeline::generation);
            generation > Some(GENERATION) && shown(host, &session).1 == Some(ExecutionStatus::Idle)
        })
    });
    let report = host.shutdown(Duration::from_secs(20));
    assert_eq!(report.owned_children_remaining, 0);
}

#[test]
fn reports_about_approvals_and_models_reach_the_host_also_when_the_stream_missed_them() {
    let root = TempRoot::new("c4-reports", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    press_send(&host, window, "work");
    host.flush_background();
    let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();
    let start = outside.engine.started().remove(0);
    let fence =
        EpochFence { account_epoch: start.account_epoch, engine_generation: start.generation, workspace_id: None };
    let asked = |name: &str, action: &str, resource: &str| EngineApproval {
        request: ApprovalRequestId::new(name).unwrap(),
        session: session.clone(),
        fence: fence.clone(),
        directory: Ok(outside.config().workspace.unwrap()),
        action: action.to_owned(),
        resources: vec![resource.to_owned()],
        save: vec![resource.to_owned()],
        source: None,
        metadata: serde_json::Value::Null,
        message: None,
    };
    let live = &outside.engine.live;
    let cards = |host: &DesktopHost| -> Vec<String> {
        host.pending_approvals().into_iter().map(|card| card.request.as_str().to_owned()).collect()
    };
    let settled = |name: &str| EngineLiveNotification::ApprovalSettled {
        request: ApprovalRequestId::new(name).unwrap(),
        session: session.clone(),
        is_allowed: Some(true),
    };

    // Another client answers one of two: only its card leaves.
    live.report(EngineLiveNotification::ApprovalAsked(asked("per_1", "webfetch", "https://example.com/a")));
    live.report(EngineLiveNotification::ApprovalAsked(asked("per_2", "edit", "notes.md")));
    poll_until(&host, "both cards", |host| cards(host) == ["per_1", "per_2"]);
    let actions: Vec<ApprovalAction> = host.pending_approvals().into_iter().map(|card| card.facts.action).collect();
    let destination = EgressDestination::new("example.com", 443).unwrap();
    let fetch = ApprovalAction::Outbound { destination, transport: OutboundTransport::Https };
    assert_eq!(actions, [fetch, ApprovalAction::Write]);
    live.report(settled("per_1"));
    poll_until(&host, "the answer from elsewhere", |host| cards(host) == ["per_2"]);

    // The stream broke: what was asked and answered meanwhile is read, once.
    live.report(EngineLiveNotification::SessionEvent {
        session: session.clone(),
        directory: Ok(outside.config().workspace.unwrap()),
        event: LiveEvent { generation: start.generation, seq: EventSeq::new(1), event: TimelineEvent::ExecutionIdle },
    });
    let waits = asked("per_2", "edit", "notes.md");
    *live.approvals.lock().unwrap() =
        vec![asked("per_1", "webfetch", "https://example.com/a"), waits, asked("per_3", "read", ".env")];
    let history = |seq| HistorySnapshot {
        generation: start.generation,
        seq: EventSeq::new(seq),
        messages: Vec::new(),
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    live.histories.lock().unwrap().insert(session.clone(), history(9));
    live.report(EngineLiveNotification::GapDetected { cursor: None });
    poll_until(&host, "the missed card", |host| host.pending_background_jobs() == 0 && cards(host).len() == 2);
    assert_eq!(cards(&host), ["per_2", "per_3"], "an answered request does not come back from an older read");
    assert_eq!(*live.read.lock().unwrap(), std::slice::from_ref(&session), "one read for one gap");
    assert_eq!(shown(&host, &session).1, Some(ExecutionStatus::Idle));

    // One that the engine does not name any more is over, although nobody said so.
    *live.approvals.lock().unwrap() = vec![asked("per_3", "read", ".env")];
    live.histories.lock().unwrap().insert(session.clone(), history(10));
    live.report(EngineLiveNotification::GapDetected { cursor: None });
    poll_until(&host, "the end of the other", |host| host.pending_background_jobs() == 0 && cards(host) == ["per_3"]);

    // The engine offers another model now.
    let offered = |host: &DesktopHost| match host.models_snapshot().engine.facts {
        EngineModelFacts::Ready(models) => models.len(),
        _ => 0,
    };
    assert_eq!(offered(&host), 1);
    outside.engine.registers(&[(PLATFORM, "fable"), (PLATFORM, "saga")]);
    live.report(EngineLiveNotification::ModelsChanged);
    poll_until(&host, "the new model", |host| offered(host) == 2);

    // A report of an engine the account has left behind reaches nobody.
    sign_out(&host, window);
    live.report(EngineLiveNotification::ApprovalAsked(asked("per_4", "edit", "notes.md")));
    host.poll_background();
    host.flush_background();
    assert_eq!(cards(&host), Vec::<String>::new());
    let frame = host.runtime_diagnostics();
    assert_eq!((frame.frame().sync_network(), frame.frame().blocking_io()), (0, 0));
}

#[test]
fn a_stop_waits_for_no_prompt_and_for_no_full_lane_and_what_a_full_lane_refuses_is_said_at_once() {
    let root = TempRoot::new("c4-controls", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, window, _rt) = signed_in_host(&root, &outside);
    let engine = &outside.engine;
    press_send(&host, window, "work");
    host.flush_background();
    let session = engine.prompts.submitted()[0].session_id.clone().unwrap();
    let generation = engine.started()[0].generation;
    let running = ExecutionStatus::Running { turn_id: None };
    let started = |seq| LiveEvent {
        generation,
        seq: EventSeq::new(seq),
        event: TimelineEvent::ExecutionStarted { turn_id: None },
    };
    host.session_live_event(session.clone(), started(1));
    assert_eq!(shown(&host, &session).1, Some(running.clone()));

    // The follow-up is on its way for as long as the engine takes; the stop is not behind it.
    let slow = engine.prompts.hold();
    press_send(&host, window, "and then this");
    let load = |lane| host.runtime_diagnostics().lane_loads()[lane];
    // It is written down first, which the host hears of as it goes on. The engine is told which folders are open
    // meanwhile: work of its own, which the stop waits for as little.
    poll_until(&host, "the follow-up", |_| slow.entered() == 1 && load("control").held() == 0);
    host.conversation_action(window, ConversationAction::Stop).unwrap();
    let stop = EngineControl::Interrupt { session: session.clone(), turn: None };
    // The engine took it before the host looks again.
    let deadline = Instant::now() + Duration::from_secs(10);
    while load("control").unread == 0 {
        assert!(Instant::now() < deadline, "the stop never ended: {:?}", host.runtime_diagnostics().lane_loads());
        std::thread::yield_now();
    }
    poll_until(&host, "the stop", |host| engine.controls.sent() == [stop.clone()] && host.engine_controls().len() == 1);
    assert_eq!(host.engine_controls(), [(stop.clone(), Ok(()))]);
    let (prompt, control) = (load("prompt"), load("control"));
    assert_eq!((slow.entered(), prompt.running, control.held()), (1, 1, 0), "the prompt is still being sent");
    slow.open();
    host.flush_background();

    // An engine that does not answer controls fills the lane: the press that finds no room is told
    // so at once. The stop of the turn finds one all the same, behind what was asked before.
    host.session_live_event(session.clone(), started(2));
    let stuck = engine.controls.hold();
    let withdraw = |name: String| ConversationAction::CancelQueued(InboxItemId::new(name).unwrap());
    let busy = Err(HostError::Busy(TaskSubmitError::QueueFull));
    let taken = (0..200).take_while(|n| host.conversation_action(window, withdraw(format!("msg_{n}"))).is_ok()).count();
    stuck.wait_entered(1);
    let load = host.runtime_diagnostics().lane_loads()["control"];
    assert_eq!((load.waiting, load.running), (taken - 1, 1), "{load:?}");
    assert!(taken < load.capacity, "the lane is bounded, and the last places are for stopping");
    assert_eq!(host.conversation_action(window, withdraw("msg_late".to_owned())), busy);
    host.conversation_action(window, ConversationAction::Stop).unwrap();
    assert_eq!(shown(&host, &session).1, Some(ExecutionStatus::Stopping));

    // The engine answers again and refuses the stop: the window says why, and the turn is shown as
    // the engine has it.
    stuck.open();
    host.flush_background();
    assert_eq!(host.job_error(window), None);
    assert_eq!(engine.controls.sent().last(), Some(&stop), "it left after what was asked before");
    host.session_live_event(session.clone(), started(3));
    engine.controls.failures.lock().unwrap().push_back(ControlFailure::Refused);
    let history = HistorySnapshot {
        generation,
        seq: EventSeq::new(9),
        messages: Vec::new(),
        execution: HistoryExecution::Running { turn_id: None },
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    engine.live.histories.lock().unwrap().insert(session.clone(), history);
    host.conversation_action(window, ConversationAction::Stop).unwrap();
    assert_eq!(shown(&host, &session).1, Some(ExecutionStatus::Stopping));
    poll_until(&host, "the refusal", |host| host.job_error(window).is_some() && host.pending_background_jobs() == 0);
    assert_eq!(host.job_error(window), Some(HostError::Control(ControlFailure::Refused)));
    assert_eq!(shown(&host, &session).1, Some(running));
    host.conversation_action(window, ConversationAction::Stop).unwrap();
    host.flush_background();
    assert_eq!(engine.controls.sent().iter().filter(|control| **control == stop).count(), 4);
}

#[test]
fn an_engine_process_that_dies_is_replaced_when_something_needs_it_and_not_before() {
    let (root, folder) = (TempRoot::new("c4-lost", BuildChannel::Dev), TempRoot::new("c4-lost-app", BuildChannel::Dev));
    let (activator, _instance) = managed(&root, &folder, &protocol_engine());
    let (engine, _clock) = lazy(activator.clone());
    let _aux = wire_managed_ports(&activator, false);
    let demand = EngineDemand::user("conversation.send");
    let first = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
    let session = SessionId::new("ses_1").unwrap();
    assert!(engine.turn_started_in(&session, first.ports().generation));
    assert_eq!(engine.running_turns(), std::slice::from_ref(&session));
    let process = activator.process(EnginePurpose::Interactive).unwrap();

    assert!(Command::new("/bin/kill").args(["-9", &process.pid().to_string()]).status().unwrap().success());
    until("the loss", || engine.running_generation().is_none());
    assert_eq!(engine.control(&EngineControl::Interrupt { session, turn: None }), Err(ControlFailure::EngineOffline));
    until("that it is put away, and nothing replaces it", || activator.process(EnginePurpose::Interactive).is_none());

    let second = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
    assert!(second.ports().generation > first.ports().generation, "{second:?}");
    assert_ne!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process.pid());
    assert!(engine.running_turns().is_empty(), "the turn ended with its engine");
    // What still held the lost engine cannot give back or stop the one that replaced it.
    engine.give_back(first);
    let key = engine.key(EnginePurpose::Interactive).unwrap();
    assert_eq!(engine.registry().view(&key).unwrap().occupancy.leases, 1);
    engine.give_back(second);
    let report = engine.registry().shutdown_and_drain(Duration::from_secs(10));
    assert_eq!(report.owned_children_remaining, 0);
    assert!(activator.process(EnginePurpose::Interactive).is_none());
}

/// The user has it started anew: it ends with the turn it works on, which no idleness would do, and what it
/// printed is in the log. A log of its own that has become large makes way for a new one.
#[test]
fn an_engine_the_user_starts_anew_ends_with_its_turn_and_leaves_what_it_printed_in_the_log() {
    let (root, folder) = (TempRoot::new("c4-anew", BuildChannel::Dev), TempRoot::new("c4-anew-app", BuildChannel::Dev));
    let script = protocol_engine() + "\nconsole.error('a word of the engine, token=abcdef')\n";
    let (activator, _instance) = managed(&root, &folder, &script);
    let (engine, clock) = lazy(activator.clone());
    let _aux = wire_managed_ports(&activator, false);
    let logs = folder.path.join("logs");
    engine.registry().diagnostics().write_to(Arc::new(LogFiles::start(&logs, clock).unwrap()));
    let own_logs = root.path.join("opencode/data/opencode/log");
    std::fs::create_dir_all(&own_logs).unwrap();
    std::fs::File::create(own_logs.join("opencode.log")).unwrap().set_len(26 * 1024 * 1024).unwrap();

    let demand = EngineDemand::user("engine.restart");
    engine.end_running(demand);
    let first = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
    let kept: Vec<_> = std::fs::read_dir(&own_logs).unwrap().map(|file| file.unwrap().file_name()).collect();
    assert!(kept.len() == 1 && kept[0] != "opencode.log", "{kept:?}");
    let session = SessionId::new("ses_1").unwrap();
    assert!(engine.turn_started_in(&session, first.ports().generation));
    let process = activator.process(EnginePurpose::Interactive).unwrap();

    engine.end_running(demand);
    assert!(engine.running_turns().is_empty(), "the turn ends with its engine");
    let second = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
    assert!(second.ports().generation > first.ports().generation, "{second:?}");
    assert_ne!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process.pid());
    let left = Command::new("/bin/kill").args(["-0", &process.pid().to_string()]).output().unwrap();
    assert!(!left.status.success(), "the first one is gone");
    engine.give_back(second);
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(10)).owned_children_remaining, 0);

    engine.registry().diagnostics().log().unwrap().settle(Duration::from_secs(10));
    let run = std::fs::read_dir(&logs).unwrap().next().unwrap().unwrap().path();
    let printed = std::fs::read_to_string(run.join("server.log")).unwrap();
    let words = printed.lines().filter(|line| line.ends_with("a word of the engine, token=[REDACTED]")).count();
    assert_eq!(words, 2, "{printed}");
}

#[test]
fn a_real_start_nobody_waits_for_any_more_ends_at_once_and_leaves_no_process() {
    let (root, folder) = (TempRoot::new("c4-stop", BuildChannel::Dev), TempRoot::new("c4-stop-app", BuildChannel::Dev));
    // Takes its start message and never says that it is ready.
    let (activator, _instance) = managed(&root, &folder, "process.parentPort.on('message', () => {})");
    let (engine, _clock) = lazy(activator.clone());
    let _aux = wire_managed_ports(&activator, false);
    let answer = engine.request(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let EngineAnswer::Starting(starting) = answer else { panic!("the engine cannot be ready") };
    until("the launch", || activator.process(EnginePurpose::Interactive).is_some());
    let pid = activator.process(EnginePurpose::Interactive).unwrap().pid();
    let asked = Instant::now();
    engine.cancel(&starting);
    until("the end of the start", || activator.process(EnginePurpose::Interactive).is_none());
    // Far below the minute the start itself may take.
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
    let left = Command::new("/bin/kill").args(["-0", "--", &format!("-{pid}")]).output().unwrap();
    assert!(!left.status.success(), "a process of the start is left");
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
}

fn start_of(generation: u64) -> EngineStart {
    EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: AccountEpoch::new(1),
        generation: EngineGeneration::new(generation),
        cancel: CancelFlag::default(),
    }
}

#[test]
fn the_installation_of_the_data_root_is_looked_for_by_every_start_and_a_missing_one_leaves_no_trace() {
    let (root, home) = (TempRoot::new("c4-none", BuildChannel::Dev), TempRoot::new("c4-none-home", BuildChannel::Dev));
    let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
    let bundled = ManagedEngineConfig::bundled(&layout);
    let config = ManagedEngineConfig { home: Some(home.path.clone()), ..bundled.clone() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator = ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap();
    let _aux = wire_managed_ports(&activator, true);
    for generation in 1..=2 {
        let failure = activator.activate_engine(&start_of(generation)).unwrap_err();
        assert_eq!((failure.code.as_str(), failure.cleaned_up), ("engine-not-installed", true));
    }
    let nothing = std::fs::read_dir(&root.path).unwrap().next().is_none() && !home.path.exists();
    assert!(nothing, "looking for an engine wrote something");

    // The files arrive, and the same activator goes on to start them. These are no programs.
    let install = &bundled.install;
    let ManagedNodeRuntime::Node(node) = &install.runtime else { panic!("the bundled runtime is a Node") };
    for file in [node, &install.entry, &install.fence_addon, &install.ext_plugin.as_ref().unwrap().join("server.js")] {
        assert!(file.starts_with(layout.path(LayoutKey::Runtimes)), "{}", file.display());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "").unwrap();
    }
    let failure = activator.activate_engine(&start_of(3)).unwrap_err();
    assert_eq!((failure.code.as_str(), failure.cleaned_up), ("engine-spawn-failed", true));
}

/// Takes the start the engine is really given and applies its fence with the system's own launcher.
#[test]
fn an_engine_is_told_to_fence_itself_off_from_the_desktops_files_and_credentials() {
    let (root, folder) =
        (TempRoot::new("c4-fence", BuildChannel::Dev), TempRoot::new("c4-fence-app", BuildChannel::Dev));
    let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
    let key = layout.path(LayoutKey::Credentials).join("key");
    std::fs::create_dir_all(layout.path(LayoutKey::Credentials)).unwrap();
    std::fs::write(&key, "secret").unwrap();
    let granted = folder.path.join("granted");
    std::fs::create_dir_all(&granted).unwrap();
    let granted = std::fs::canonicalize(granted).unwrap().to_str().unwrap().to_owned();
    let user = PolicyPartition { account: AccountPartition::Anonymous, workspace: WorkspacePartition::UserGlobal };
    let rule = folder_rule(&CanonicalDirectory::new(granted.as_str()).unwrap(), SavedAt::parse("2026-12-24").unwrap());
    root.compose().policy.save_rules(&[user], &[rule]).unwrap();
    std::fs::write(layout.path(LayoutKey::Settings), "{}").unwrap();

    // Keeps what it was told, without the password, where it runs; it never becomes ready.
    let script = "import { renameSync, writeFileSync } from 'node:fs'\n\
                  process.parentPort.on('message', ({ data }) => {\n\
                    if (data.type !== 'start') return\n\
                    writeFileSync('told', JSON.stringify({ fence: data.fence, paths: data.bootstrap.paths }))\n\
                    renameSync('told', 'told.json')\n\
                  })";
    let (activator, _instance) = managed(&root, &folder, script);
    let (engine, _clock) = lazy(activator.clone());
    let _aux = wire_managed_ports(&activator, false);
    let answer = engine.request(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let EngineAnswer::Starting(starting) = answer else { panic!("the engine cannot be ready") };
    let told = layout.path(LayoutKey::EngineScratchCwd).join("told.json");
    until("the start message", || told.is_file());
    engine.cancel(&starting);
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(told).unwrap()).unwrap();
    let workspace = told["paths"]["initialDirectory"].as_str().unwrap();
    assert!(Path::new(workspace).ends_with("home/code-puppy") && Path::new(workspace).is_dir(), "{told}");

    if host_target() != HostTarget::MacOs {
        return;
    }
    let profile = told["fence"]["profile"].as_str().unwrap();
    let fenced = |program: &str, path: &Path| {
        Command::new("/usr/bin/sandbox-exec").args(["-p", profile, program]).arg(path).output().unwrap()
    };
    let storage = &told["paths"]["engineStorage"];
    for own in [&storage["data"], &storage["cache"], &storage["state"]] {
        assert!(fenced("/usr/bin/touch", &Path::new(own.as_str().unwrap()).join("written")).status.success(), "{own}");
    }
    let scratch = layout.path(LayoutKey::EngineScratchCwd).join("written");
    assert!(fenced("/usr/bin/touch", &scratch).status.success());
    // These lie in a temporary folder, which is writable anyway: the profile must name them itself.
    for folder in [workspace, granted.as_str()] {
        assert!(profile.contains(&format!("(subpath \"{folder}\")")), "{folder} is not in {profile}");
    }
    let inputs = [LayoutKey::Settings, LayoutKey::PolicyCapabilityRules, LayoutKey::EngineModels, LayoutKey::Runtimes];
    for desktop in inputs {
        assert!(!fenced("/usr/bin/touch", layout.path(desktop)).status.success(), "{desktop:?} is writable");
    }
    assert!(fenced("/bin/cat", layout.path(LayoutKey::Settings)).status.success(), "the engine reads its inputs");
    let read = fenced("/bin/cat", &key);
    assert!(!read.status.success() && read.stdout.is_empty(), "a credential file is readable");
}

#[cfg(unix)]
struct KillProcessGroup(u32);

#[cfg(unix)]
impl Drop for KillProcessGroup {
    fn drop(&mut self) {
        if self.0 > 0 {
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", self.0)]).output();
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &self.0.to_string()]).output();
        }
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    let output = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    output.status.success() && !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// Real host account change and quit: detached child and grandchild processes started by the engine
/// end with it (first asked with SIGTERM, then killed after grace), while what the user started in
/// the application's own terminal is untouched.
#[cfg(unix)]
#[test]
fn when_an_engine_ends_what_it_started_ends_too_and_the_users_terminal_stays() {
    use codepuppy_platform::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor};
    use codepuppy_ui::host::{Key, Mods};
    use feature_workspace::{FeatureAction as WorkspaceAction, TERMINAL_SCREEN_KEY, WorkspaceTab};

    struct PlainShell(Arc<dyn PtySupervisor>);
    impl PtySupervisor for PlainShell {
        fn open(
            &self,
            lease: &codepuppy_contracts::primitives::ResourceLease,
            spec: &PtySessionSpec,
        ) -> Result<PtySessionHandle, PtyError> {
            let spec = PtySessionSpec { program: "/bin/sh".into(), args: Vec::new(), ..spec.clone() };
            self.0.open(lease, &spec)
        }
        fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
            self.0.write(session, input)
        }
        fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
            self.0.resize(session, size)
        }
        fn takes_size(&self, session: PtySessionHandle) -> bool {
            self.0.takes_size(session)
        }
        fn wake_on_output(&self, wake: Arc<dyn Fn() + Send + Sync>) {
            self.0.wake_on_output(wake);
        }
        fn is_fenced(&self, session: PtySessionHandle) -> bool {
            self.0.is_fenced(session)
        }
        fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
            self.0.take_output(session)
        }
        fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
            self.0.release(session, grace)
        }
        fn shutdown(&self, deadline: Instant) -> usize {
            self.0.shutdown(deadline)
        }
    }

    let (root, folder) =
        (TempRoot::new("c4-end-tree", BuildChannel::Dev), TempRoot::new("c4-end-tree-app", BuildChannel::Dev));
    std::fs::create_dir_all(&folder.path).unwrap();
    let folder_real = std::fs::canonicalize(&folder.path).unwrap();
    let work_dir = folder_real.join("project");
    std::fs::create_dir_all(&work_dir).unwrap();
    let stubborn_flag = folder_real.join("stubborn");
    let grand_file = folder_real.join("grand.mjs");
    let child_file = folder_real.join("child.mjs");
    std::fs::write(
        &grand_file,
        format!(
            "import {{ existsSync, renameSync, writeFileSync }} from 'node:fs'\n\
             const dir = {folder_real:?}\n\
             const gen = process.env.ENGINE_GEN\n\
             process.on('SIGTERM', () => {{ writeFileSync(`${{dir}}/grand-term-${{gen}}`, 'term'); if (!existsSync({stubborn_flag:?})) process.exit(0) }})\n\
             const pids = `${{dir}}/pids-${{gen}}.json`\n\
             const tmp = pids + '.tmp'\n\
             writeFileSync(tmp, JSON.stringify({{ child: Number(process.env.CHILD_PID), grandchild: process.pid }}))\n\
             renameSync(tmp, pids)\n\
             setInterval(() => {{}}, 60_000)"
        ),
    )
    .unwrap();
    std::fs::write(
        &child_file,
        format!(
            "import {{ spawn }} from 'node:child_process'\n\
             import {{ existsSync, writeFileSync }} from 'node:fs'\n\
             const dir = {folder_real:?}\n\
             const gen = process.env.ENGINE_GEN\n\
             process.on('SIGTERM', () => {{ writeFileSync(`${{dir}}/child-term-${{gen}}`, 'term'); if (!existsSync({stubborn_flag:?})) process.exit(0) }})\n\
             spawn(process.execPath, [{grand_file:?}], {{ stdio: 'ignore', env: {{ ...process.env, CHILD_PID: String(process.pid), ENGINE_GEN: gen }} }})\n\
             setInterval(() => {{}}, 60_000)"
        ),
    )
    .unwrap();
    let script = format!(
        "{}\n\
         import {{ spawn as spawnDescendant }} from 'node:child_process'\n\
         let spawnedTree = false\n\
         process.parentPort.on('message', ({{ data }}) => {{\n\
           if (data.type === 'start' && !spawnedTree) {{\n\
             spawnedTree = true\n\
             const gen = String(data.bootstrap?.sidecarGeneration ?? 0)\n\
             spawnDescendant(process.execPath, [{child_file:?}], {{ detached: true, stdio: 'ignore', env: {{ ...process.env, ENGINE_GEN: gen }} }}).unref()\n\
           }}\n\
         }})",
        protocol_engine()
    );
    let (activator, instance) = managed(&root, &folder, &script);
    let outside = Outside::new(CountingEngine::managed());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let mut composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let pty = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShell(pty)));
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);

    // Open a real terminal in the application and start a user process inside it.
    let (ws_win, mut ws_rt) = open_drawn(&host, Surface::Workspace);
    host.workspace_action(ws_win, WorkspaceAction::OpenDirectory { path: work_dir.to_str().unwrap().to_owned() })
        .unwrap();
    host.flush_background();
    host.workspace_action(ws_win, WorkspaceAction::SelectTab(WorkspaceTab::Terminal)).unwrap();
    refresh(&mut ws_rt);
    host.workspace_action(ws_win, WorkspaceAction::NewTerminal).unwrap();
    let focus_deadline = Instant::now() + Duration::from_secs(10);
    while focused(&ws_rt).as_deref() != Some(TERMINAL_SCREEN_KEY) {
        assert!(Instant::now() < focus_deadline, "terminal never gained focus: {:?}", focused(&ws_rt));
        refresh(&mut ws_rt);
        std::thread::sleep(Duration::from_millis(10));
    }
    let term_pid_file = work_dir.join("term-sleep.pid");
    let cmd = format!("/bin/sleep 60 & echo $! > '{}'", term_pid_file.display());
    type_text(&mut ws_rt, &cmd);
    key(&mut ws_rt, Key::Enter, Mods::NONE);
    let term_deadline = Instant::now() + Duration::from_secs(15);
    let term_pid: u32 = loop {
        host.poll_background();
        if let Ok(text) = std::fs::read_to_string(&term_pid_file)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            break pid;
        }
        assert!(Instant::now() < term_deadline, "the application's own terminal never started the user's command");
        std::thread::sleep(Duration::from_millis(20));
    };
    let _term_guard = KillProcessGroup(term_pid);
    assert!(process_alive(term_pid), "user process in application terminal runs");

    let pids_of = |gen_num: u64| folder_real.join(format!("pids-{gen_num}.json"));
    let term_of = |who: &str, gen_num: u64| folder_real.join(format!("{who}-term-{gen_num}"));

    // 1. Change of account: engine + detached child + grandchild end; user terminal process survives.
    sign_in(&host, &outside, window, SUBJECT);
    save_own_key(&host);
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "first");
    poll_until(&host, "first prompt settled", |host| {
        host.draft(window).is_empty() && host.pending_background_jobs() == 0
    });
    let gen1 = activator.process(EnginePurpose::Interactive).expect("first engine running");
    let g1_num = gen1.generation().get();
    until("first engine started its tree", || pids_of(g1_num).is_file());
    let pids1: serde_json::Value = serde_json::from_slice(&std::fs::read(pids_of(g1_num)).unwrap()).unwrap();
    let (child1, grand1) = (pids1["child"].as_u64().unwrap() as u32, pids1["grandchild"].as_u64().unwrap() as u32);
    let _g1 = (KillProcessGroup(child1), KillProcessGroup(grand1));
    assert!(process_alive(child1) && process_alive(grand1));

    sign_out(&host, window);
    poll_until(&host, "first engine stopped after account change", |_| {
        gen1.state() == RuntimeState::Dormant && !process_alive(gen1.pid())
    });
    assert!(!process_alive(child1), "account change must end engine's detached child");
    assert!(!process_alive(grand1), "account change must end engine's grandchild");
    assert_eq!(std::fs::read_to_string(term_of("child", g1_num)).unwrap_or_default(), "term");
    assert_eq!(std::fs::read_to_string(term_of("grand", g1_num)).unwrap_or_default(), "term");
    assert!(process_alive(term_pid), "what the user started in the application's own terminal must stay alive");

    // 2. Quit with stubborn descendants (ignoring SIGTERM): asked first, killed after grace; bystander stays.
    std::fs::write(&stubborn_flag, "1").unwrap();
    sign_in(&host, &outside, window, "acct_user_2");
    save_own_key(&host);
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "second");
    poll_until(&host, "second prompt settled", |host| {
        host.draft(window).is_empty()
            && host.pending_background_jobs() == 0
            && activator.process(EnginePurpose::Interactive).is_some_and(|p| p.generation().get() > g1_num)
    });
    let gen2 = activator.process(EnginePurpose::Interactive).expect("second engine running");
    let g2_num = gen2.generation().get();
    until("second engine started its stubborn tree", || pids_of(g2_num).is_file());
    let pids2: serde_json::Value = serde_json::from_slice(&std::fs::read(pids_of(g2_num)).unwrap()).unwrap();
    let (child2, grand2) = (pids2["child"].as_u64().unwrap() as u32, pids2["grandchild"].as_u64().unwrap() as u32);
    let _g2 = (KillProcessGroup(child2), KillProcessGroup(grand2));
    assert!(process_alive(child2) && process_alive(grand2));

    let mut bystander = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let _bystander_guard = KillProcessGroup(bystander.id());
    let report = host.shutdown(Duration::from_secs(10));
    assert_eq!(report.owned_children_remaining, 0);
    assert!(!process_alive(child2), "quit must end engine's stubborn detached child");
    assert!(!process_alive(grand2), "quit must end engine's stubborn grandchild");
    assert_eq!(std::fs::read_to_string(term_of("child", g2_num)).unwrap_or_default(), "term");
    assert_eq!(std::fs::read_to_string(term_of("grand", g2_num)).unwrap_or_default(), "term");
    assert!(process_alive(bystander.id()), "unrelated process must stay alive after quit");
    let _ = bystander.kill();
    let _ = bystander.wait();
}

/// Pressing "Send now" while the engine is being replaced and takes nothing new must send the
/// message to the next engine, once.
#[test]
fn a_send_now_while_an_engine_is_being_replaced_goes_to_the_next_one_once() {
    use codepuppy_contracts::entities::WorkspaceId;
    use codepuppy_session::{DraftKey, ElicitationReply, SendNow};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TaggedControls {
        generation: EngineGeneration,
        sent: Arc<Mutex<Vec<(EngineGeneration, EngineControl)>>>,
    }

    impl EngineControlPort for TaggedControls {
        fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
            self.sent.lock().unwrap().push((self.generation, request.clone()));
            Ok(())
        }

        fn settle_elicitation(&self, _reply: &ElicitationReply) -> Result<(), ControlFailure> {
            Ok(())
        }
    }

    struct ReplacingEngine {
        inner: Arc<CountingEngine>,
        sent: Arc<Mutex<Vec<(EngineGeneration, EngineControl)>>>,
        taken_back: AtomicU64,
        started_taken_back: Mutex<std::collections::BTreeMap<EngineInstanceId, u64>>,
        stop_gate: Mutex<Option<Arc<StepGate>>>,
    }

    impl EngineActivatorPort for ReplacingEngine {
        fn engine_owner(&self) -> ServerOwner {
            self.inner.engine_owner()
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let ports = self.inner.activate_engine(start)?;
            self.started_taken_back.lock().unwrap().insert(ports.instance, self.taken_back.load(Ordering::SeqCst));
            let control = Arc::new(TaggedControls { generation: start.generation, sent: Arc::clone(&self.sent) });
            Ok(EngineRuntimePorts { control, ..ports })
        }

        fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
            let gate = self.stop_gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.pass();
            }
            self.inner.deactivate_engine(instance, within_ms)
        }

        fn disconnect_engine(&self, instance: EngineInstanceId) {
            self.inner.disconnect_engine(instance);
        }

        fn folder_taken_back(&self) {
            self.taken_back.fetch_add(1, Ordering::SeqCst);
        }

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            match aspect {
                Aspect::Folders => self
                    .started_taken_back
                    .lock()
                    .unwrap()
                    .get(&instance)
                    .is_some_and(|had| *had != self.taken_back.load(Ordering::SeqCst)),
                other => self.inner.is_behind(instance, other),
            }
        }
    }

    let inner = CountingEngine::managed();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let activator = Arc::new(ReplacingEngine {
        inner: Arc::clone(&inner),
        sent: Arc::clone(&sent),
        taken_back: AtomicU64::new(0),
        started_taken_back: Mutex::default(),
        stop_gate: Mutex::default(),
    });
    let (engine, _clock) = lazy(activator.clone());
    let send_now = |item: &str| {
        let session = SessionId::new("ses_1").unwrap();
        let key = DraftKey {
            window: WindowId::new(1),
            workspace: WorkspaceId::new("ws_1").unwrap(),
            session: Some(session.clone()),
        };
        EngineControl::SendNow(SendNow {
            key,
            session,
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            item: InboxItemId::new(item).unwrap(),
            tier: None,
            is_chosen: false,
            is_kept: false,
        })
    };

    // 1. Busy engine gen 1 behind in Account (takes nothing new): SendNow waits for gen 2 and runs once.
    let hold1 = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let gen1 = hold1.ports().generation;
    inner.change_access();
    let req1 = send_now("msg_account");
    let worker = std::thread::spawn({
        let engine = Arc::clone(&engine);
        let req = req1.clone();
        move || engine.control(&req)
    });
    std::thread::sleep(Duration::from_millis(60));
    assert!(sent.lock().unwrap().is_empty(), "SendNow must not reach outdated gen 1: {:?}", *sent.lock().unwrap());
    engine.give_back(hold1);
    assert_eq!(worker.join().unwrap(), Ok(()));
    let recorded = std::mem::take(&mut *sent.lock().unwrap());
    assert_eq!(recorded.len(), 1, "sent once: {recorded:?}");
    assert!(recorded[0].0 > gen1 && recorded[0].1 == req1, "{recorded:?}");

    // 2. Busy engine gen 2 behind in Folders (takes nothing new): SendNow waits for gen 3 and runs once.
    let hold2 = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("conversation.send")).unwrap();
    let gen2 = hold2.ports().generation;
    engine.folder_taken_back();
    let req2 = send_now("msg_folder");
    let worker = std::thread::spawn({
        let engine = Arc::clone(&engine);
        let req = req2.clone();
        move || engine.control(&req)
    });
    std::thread::sleep(Duration::from_millis(60));
    assert!(sent.lock().unwrap().is_empty(), "SendNow must not reach outdated gen 2: {:?}", *sent.lock().unwrap());
    engine.give_back(hold2);
    assert_eq!(worker.join().unwrap(), Ok(()));
    let recorded = std::mem::take(&mut *sent.lock().unwrap());
    assert_eq!(recorded.len(), 1, "sent once: {recorded:?}");
    assert!(recorded[0].0 > gen2 && recorded[0].1 == req2, "{recorded:?}");

    // 3. Engine gen 3 is already Stopping: SendNow waits for gen 4 and runs once.
    let gen3 = engine.running_generation().unwrap();
    let gate = Arc::new(StepGate::default());
    *activator.stop_gate.lock().unwrap() = Some(Arc::clone(&gate));
    engine.end_running(EngineDemand::user("conversation.send"));
    gate.wait_entered(1);
    let req3 = send_now("msg_stopping");
    let worker = std::thread::spawn({
        let engine = Arc::clone(&engine);
        let req = req3.clone();
        move || engine.control(&req)
    });
    std::thread::sleep(Duration::from_millis(60));
    assert!(sent.lock().unwrap().is_empty(), "SendNow must not reach stopping gen 3");
    *activator.stop_gate.lock().unwrap() = None;
    gate.open();
    assert_eq!(worker.join().unwrap(), Ok(()));
    let recorded = std::mem::take(&mut *sent.lock().unwrap());
    assert_eq!(recorded.len(), 1, "sent once: {recorded:?}");
    assert!(recorded[0].0 > gen3 && recorded[0].1 == req3, "{recorded:?}");
}
