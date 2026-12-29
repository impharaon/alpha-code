//! G8 (C5, ADR-063#entry, ADR-059#runtime, ADR-060#boundaries, AC-01, AC-03..AC-15, HC-05): the seven
//! product entries of the desktop, walked the way a user walks them. Every journey runs the
//! Production composition behind real headless Rune windows: presses, typed text, the keyboard and an
//! input method go in, and what counts is what the window draws, what the data root holds and what
//! reached the other side.
//!
//! The other side is on this computer. [`Platform`] answers for the website, the cloud and the
//! published catalog, [`Engine`] speaks the engine's own HTTP protocol and event stream, and
//! [`ToUpstream`] is where every egress tunnel ends. The adapters between them and the host are
//! Production's own, and a request to anywhere else is refused and fails its journey
//! ([`World::nothing_left_this_computer`]).
//!
//! `scripts/native-architecture/g8.ts` reads this file for its proofs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::thread;

use codepuppy_account::PlatformPurposeScope;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec};
use codepuppy_cloud::{CloudToolCall, DispatchOutcome, FirstPartyCloudTool, ModerationVerdict};
use codepuppy_contracts::entities::{
    AccountEpoch, AutomationId, CanonicalDirectory, EngineGeneration, EnginePurpose, InstallScope, PackageId,
    PreviewResourceRef, ProviderId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{ModelSource, SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, Sha256Digest};
use codepuppy_contracts::runtime::ActivationReason;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::application::approval_desk::EngineControl;
use codepuppy_desktop::application::extensions_host::{
    ConnectorInstance, ConnectorLaunch, ConnectorLauncher, CustomizationServices,
};
use codepuppy_desktop::application::{AskingEngine, BackgroundPlan, BackgroundResume};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::engine::EngineStart;
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::runtime::{StartContext, StartFailure, StopReport};
use codepuppy_desktop::{AccountEpochSink, DesktopHost, HostError, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{
    CloudCallReply, CloudCallTool, HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeError,
    HostCodeRequestId,
};
use codepuppy_engine::{HostReply, ManagedLimits, ManagedNodeRuntime, ProjectionOutcome, SidecarInbound};
use codepuppy_extensions::conversion::local::{LocalFile, convert};
use codepuppy_extensions::standing::PackageRuntimeState;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_platform::web_surface::{EpochWipeReport, WalletOwner};
use codepuppy_storage::packages_db::{ComponentRecord, LedgerComponentKind, PackageInstall};
use codepuppy_ui::components::Component;
use codepuppy_ui::host::{A11yRole, Env, Ime, Key, Mods, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node, ThemeChoice, action_list_key, list_item_key};
use codepuppy_workspace::{ClearAbortReason, ClearLevel, ClearPhase};
use entrypoints::*;
use feature_conversation::COMPOSER;
use feature_customization::{OPTIONS_SAVE, option_input};
use feature_models::PickerAction;
use packages::{PLUGIN_ENTRY, host_code, install, pid};
use production::{account_of, poll_until};
use serde_json::{Value, json};
use support::*;

/// Opens a headless window on `surface` and waits until what the start brings back is there.
fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

// ── 1. account ──────────────────────────────────────────────────────────────────────────────

/// AC-13: a browser sign-in brings the balance, the membership and the platform's models by itself;
/// two refused calls renew the credential once; another account takes over everything the first one
/// had open, and an answer that was meant for the first one is thrown away.
#[test]
fn the_account_entry_signs_in_renews_once_and_hands_over_to_another_account() {
    let world = World::new("g8-account");
    let composed = world.compose();
    let partitions = composed.composition.layout.path(LayoutKey::Partitions).to_path_buf();
    let egress = composed.environment.egress.clone().unwrap();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Account);
    assert_eq!(world.platform.asked_on_purpose(), [], "nobody is asked before the user signs in");

    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    let opened = world.browser.opened().pop().unwrap();
    assert!(opened.contains("code_challenge_method=S256"), "{opened}");
    assert_eq!(balance(&rt), yuan(100_000));
    assert_eq!(label_of(&rt, "account/picture").as_deref(), Some("acct_a@example.test"));
    let offered = host.models_snapshot().choices;
    assert!(offered.iter().any(|model| model.key.model_id.as_str() == "deepseek-v4-flash"), "{offered:?}");
    assert_eq!(world.platform.askers("GET /v1/models"), ["acct_a"]);

    // The wallet opens with a session the website itself vouched for, in a partition of this account.
    // The browser, which may be signed in as somebody else, is not asked for anything.
    let kept = || std::fs::read_dir(&partitions).into_iter().flatten().count();
    let pages = world.browser.opened();
    let wallet = || host.epoch_log().pop().unwrap().wiped.wallet;
    assert_eq!((kept(), wallet()), (0, None));
    press(&mut rt, "account/top-up");
    assert_eq!(world.platform.count("POST /api/auth/desktop-session"), 1);
    assert_eq!(world.browser.opened(), pages, "no page but the one of the sign-in");
    assert_eq!(wallet(), Some(format!("{}/wallet?tab=recharge", world.platform.url)));
    assert!(host.open_wallet().is_some(), "it has a window of its own");
    assert_eq!(kept(), 1);

    // The user's dispatch and three tools of an engine are refused at the same moment. One renewal
    // serves them all, and each is sent again.
    let together = Arc::new(StepGate::default());
    let epoch_a = host.account_snapshot().unwrap().epoch;
    {
        let mut state = world.platform.state();
        let serial = state.issued;
        for scope in PlatformPurposeScope::ROUTE_BUNDLE {
            state.expired.insert(access_token("acct_a", scope.wire(), serial));
        }
        state.refuse_together = Some(Arc::clone(&together));
    }
    let dispatch = || CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let (answer, dispatched) = channel();
    host.cloud_submit(None, dispatch(), move |outcome| answer.send(outcome).unwrap());
    let answers = host.sidecar_answers();
    let generation = world.engine.next_generation();
    let searched = thread::scope(|scope| {
        let answers = &answers;
        let searches = [r#"{"query":"q1"}"#, r#"{"query":"q2"}"#, r#"{"query":"q3"}"#].map(|query| {
            scope.spawn(move || {
                cloud_tool_on(answers, generation, epoch_a, "ses_a", CloudCallTool::CloudWebSearch, query)
            })
        });
        together.wait_entered(4);
        together.open();
        searches.map(|search| search.join().unwrap())
    });
    for reply in searched {
        assert!(matches!(reply, CloudCallReply::Succeeded { ok: true, .. }), "{reply:?}");
    }
    refresh(&mut rt);
    assert!(matches!(dispatched.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })));
    assert_eq!(together.overstayed(), 0, "all of them were under way at once");
    let exchanges = world.platform.count("POST /auth/token");
    assert_eq!(exchanges, 2, "the sign-in and one renewal");
    assert_eq!(world.platform.state().dispatched.len(), 1, "a refused dispatch had no effect");
    assert_eq!(host.account_snapshot().unwrap().epoch, epoch_a, "a renewal is not another account");

    // Account a has its wallet, a tunnel of its engine and a dispatch under way.
    let generation = egress.proxy().current_fence().engine_generation;
    let (purpose, cancel) = (EnginePurpose::Interactive, CancelFlag::default());
    let start = EngineStart { purpose, account_epoch: epoch_a, generation, cancel };
    let out = egress.way_out(&start).unwrap().unwrap();
    let mut tunnel = connect(&out, "registry.npmjs.org:443");
    assert_eq!(proxy_status(&mut tunnel), "HTTP/1.1 200");
    assert!(carries(&mut tunnel));
    let held = Arc::new(StepGate::default());
    world.platform.state().dispatches = Some(Arc::clone(&held));
    let (answer, late) = channel();
    host.cloud_submit(None, dispatch(), move |outcome| answer.send(outcome).unwrap());
    held.wait_entered(1);
    world.platform.state().wallets.insert("acct_b".into(), 700);

    // The user switches; the browser signs account b in while that answer is still on its way.
    world.platform.state().signing_in = "acct_b".into();
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    until(&mut rt, "the authorize page", |_| world.browser.opened().last().unwrap().contains("/auth/authorize"));
    let link = format!("codepuppy://auth/callback?state={}&code=code-b", world.browser.last_state());
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the switch", |rt| account_of(host_of(rt)).as_deref() == Some("acct_b"));
    held.open();
    refresh(&mut rt);
    let change = host.epoch_log().last().cloned().unwrap();
    assert!(change.epoch > epoch_a, "{change:?}");
    assert_eq!(change.models_epoch, change.epoch);
    assert_eq!(change.wiped.closed.len(), 1, "the wallet of account a is closed: {change:?}");
    assert_eq!(change.wiped.wiped.len(), 1, "the wallet's partition is gone: {change:?}");
    assert_eq!(change.wiped.failures, []);
    assert_eq!((kept(), wallet()), (0, None), "account b has opened none");
    assert!(host.open_wallet().is_none(), "and the window of account a is gone with it");
    assert_eq!(change.revoked_tunnels, 1);
    assert_eq!(change.waiting_cloud_runs, 2, "the task it had and the one it asked for");
    assert!(!carries(&mut tunnel), "the tunnel of account a is closed");
    assert_eq!(proxy_status(&mut connect(&out, "registry.npmjs.org:443")), "HTTP/1.1 407");
    let late = late.recv().unwrap();
    assert!(matches!(late, Ok(DispatchOutcome::DiscardedStaleEpoch { .. })), "{late:?}");
    assert_eq!(balance(&rt), yuan(700), "account b sees its own balance");
    let of_a = |run: &codepuppy_cloud::PendingRun| run.account.as_str() == "acct_a";
    assert!(host.cloud_snapshot().unwrap().pending.iter().all(of_a), "and no task of account a");
    assert_eq!(host.job_error(id_of(&rt)), None);
    world.nothing_left_this_computer();
}

// ── 2. models ───────────────────────────────────────────────────────────────────────────────

/// The model of the window cannot run for `reason`: the page, a send of `draft` and the open picker
/// say the same. The picker stays open.
fn assert_blocked(rt: &mut Runtime<WindowShell>, reason: SelectedInvalidReason, draft: &str) {
    let blocked = SendBlockReason::Selected(reason);
    assert_eq!(host_of(rt).window_models(id_of(rt)).send_block, Some(blocked));
    assert_eq!(says(rt, "models/selected-invalid"), Some(Message::selected_invalid(reason).key()));
    if !draft.is_empty() {
        fill(rt, "models/draft", draft);
    }
    press(rt, "models/send");
    assert_eq!(says(rt, "models/send-blocked"), Some(Message::send_block(blocked, false).key()));
    press(rt, "models/picker");
    assert_eq!(says(rt, "models/picker-send-blocked"), Some(Message::send_block(blocked, false).key()));
}

/// AC-03, AC-07: an endpoint of the user's own is typed in, partly with an input method, chosen, and
/// is there after a cold start to be edited. A model the platform takes back stays the user's choice,
/// and every place that shows it gives the same reason why it cannot run.
#[test]
fn the_models_entry_keeps_a_custom_endpoint_and_an_explicit_choice() {
    let world = World::new("g8-models");
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/custom-add");
    assert_text_fields(&rt, "models/custom-id");
    fill(&mut rt, "models/custom-id", "my-lab");
    compose(&mut rt, "models/custom-name", "shi yan shi", "我的实验室");
    fill(&mut rt, "models/custom-url", "https://lab.example.test/v1");
    fill(&mut rt, "models/custom-model", "lab-large");
    fill(&mut rt, "models/custom-key", "sk-g8-own-key");
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the model of the endpoint", |rt| element(rt, "models/picker-option-custom").is_some());
    choose(&mut rt, "models/picker-option-custom", "lab-large");
    let lab = model_key(ModelSource::Custom, "my-lab", "lab-large");
    assert_eq!(host.window_models(id_of(&rt)).selected, Some(lab.clone()));
    host.shutdown(PATIENCE);
    drop(rt);
    drop(host);

    // A new process over the same data root: the endpoint is there under its name, and is edited.
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    let row = |part| action_list_key("models/custom-enabled", 0, part);
    press(&mut rt, &row("edit"));
    assert_eq!(value(&rt, "models/custom-name"), "我的实验室");
    compose(&mut rt, "models/custom-name", "er hao", "二号");
    press(&mut rt, "models/custom-save");
    let stored = std::fs::read_to_string(&world.engine.endpoints).unwrap();
    assert!(stored.contains("我的实验室二号") && stored.contains("https://lab.example.test/v1"), "{stored}");
    assert!(!stored.contains("sk-g8-own-key"), "the key is not in the document");
    until(&mut rt, "the model of the endpoint", |rt| element(rt, "models/picker-option-custom").is_some());
    choose(&mut rt, "models/picker-option-custom", "lab-large");
    assert_eq!(host.window_models(id_of(&rt)).send_block, None, "it can be used");

    // The user signs in, picks a platform model, also for new chats, and the platform takes it back.
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_m");
    go(&mut rt, Surface::Models);
    press(&mut rt, "models/picker");
    choose(&mut rt, "models/picker-option-platform", "DeepSeek V4 Pro");
    let pro = model_key(ModelSource::Platform, PLATFORM, "deepseek-v4-pro");
    assert_eq!(host.window_models(id_of(&rt)).selected, Some(pro.clone()));
    // Another account has another engine, which the open picker has just started.
    until(&mut rt, "the models of its engine", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_none());
    show_providers(&mut rt);
    pick_option(&mut rt, NEW_CHAT_MODEL, "DeepSeek V4 Pro");
    world.platform.state().models.retain(|model| model != "deepseek-v4-pro");
    world.engine.state().platform.retain(|(_, model)| model != "deepseek-v4-pro");
    // To look at the account has it asked what it may use.
    go(&mut rt, Surface::Account);
    let gone = SelectedInvalidReason::ProviderGone;
    go(&mut rt, Surface::Models);
    assert_eq!(host.window_models(id_of(&rt)).selected, Some(pro), "the choice is the user's");
    assert_eq!(host.window_models(id_of(&rt)).executable_target, None, "nothing takes its place");
    assert_eq!(text_of(&rt, "models/selected").as_deref(), Some("codepuppy/deepseek-v4-pro"));
    assert_blocked(&mut rt, gone, "say hello");
    show_providers(&mut rt);
    let kept = rt.elements().into_iter().any(|info| info.text.as_deref() == Some("deepseek-v4-pro"));
    assert!(kept, "the settings keep it for new chats too");

    // The same for a model whose account ran out of credit, and here there is a way out.
    pick_option(&mut rt, NEW_CHAT_MODEL, "DeepSeek V4 Flash");
    go(&mut rt, Surface::Models);
    choose(&mut rt, "models/picker-option-platform", "DeepSeek V4 Flash");
    assert_eq!(host.window_models(id_of(&rt)).send_block, None);
    world.platform.state().without_credit.insert("acct_m".into());
    // To look at the account has it asked what it may use.
    go(&mut rt, Surface::Account);
    let credit = SelectedInvalidReason::NeedsCredit;
    show_providers(&mut rt);
    let reason = I18nCatalog::new(Locale::EnUs).text(Message::selected_invalid(credit));
    let said = rt.elements().into_iter().filter(|info| info.text.as_deref() == Some(reason)).count();
    assert_eq!(said, 2, "over the page, and at the model that is saved for new chats");
    go(&mut rt, Surface::Models);
    assert_blocked(&mut rt, credit, "");
    assert_eq!(badge(&rt, "models/badge-unavailable"), Some(Message::selected_invalid(credit).key()));
    press(&mut rt, "models/picker-recovery");
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Account, "the button leads to the account");
    assert_eq!(host.draft(id_of(&rt)), "say hello", "and what was typed waits");
    assert_eq!(world.engine.prompts_of("say hello"), 0, "a blocked prompt never reached the engine");
    world.nothing_left_this_computer();
}

// ── 3. conversation and approvals ───────────────────────────────────────────────────────────

/// AC-01, AC-08, AC-09: a chat with an attachment, two windows that answer the same request in
/// opposite ways, a connection the engine keeps open until it is replaced, a stop, and answers that
/// were lost on the way. Nothing is ever sent or answered twice.
#[test]
fn the_conversation_entry_settles_one_answer_and_never_sends_twice() {
    let world = World::new("g8-conversation");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    until(&mut rt, "the chats", |rt| host_of(rt).session_snapshot().projects.is_known());
    ready_to_chat(&world, &mut rt, "acct_c");
    assert_text_fields(&rt, COMPOSER);

    // A film: its digest is taken and its transcript asked for at once. Nobody makes one here, which
    // the chip says, and the file goes out as it is.
    let film = b"not really a film";
    std::fs::write(world.folder.path.join("会议.mp4"), film).unwrap();
    attach(&mut rt, &world.folder.path.join("会议.mp4"));
    let failed = Some(Message::ConversationTranscriptFailed.key());
    until(&mut rt, "the chip", |rt| said_of_file(rt, 0) == failed);
    let asked = host.engine_controls();
    let digest = Sha256Digest::hash_bytes(film);
    let of_film =
        |control: &EngineControl| matches!(control, EngineControl::StartTranscript { key, .. } if key.digest == digest);
    assert_eq!(asked.iter().filter(|(control, _)| of_film(control)).count(), 1, "{asked:?}");
    let session = send(&world, &mut rt, "整理会议记录");
    let files = world.engine.state().posted[0]["files"].clone();
    // Its bytes stay here (`packages/ext/src/staged-attachment-part.ts`).
    assert_eq!(files[0]["name"], "codepuppy-media.json", "{files}");
    world.engine.say(&session, "第一条需求");
    until(&mut rt, "the answer", |rt| shows(rt, "第一条需求"));

    // The same chat in a second window, opened by a link.
    let mut other = window(&host, Surface::Workspace);
    host.ingest_deep_link(&format!("codepuppy://chat?session={session}")).unwrap();
    until(&mut other, "the chat", |rt| shows(rt, "第一条需求"));

    // Both windows show the request; one allows it for good and the other denies it before either
    // answer is through.
    let race = |rt: &mut Runtime<WindowShell>, other: &mut Runtime<WindowShell>, request: &str, answers: [&str; 2]| {
        world.engine.ask(&session, request, "bash", &[&format!("cargo test {request}")]);
        for rt in [&mut *rt, &mut *other] {
            until(rt, "the card", |rt| element(rt, &card("deny")).is_some());
        }
        press_only(rt, &card(answers[0]));
        press_only(other, &card(answers[1]));
        refresh(rt);
        refresh(other);
    };
    race(&mut rt, &mut other, "per_1", ["allow-always", "deny"]);
    let answers = world.engine.answers_to("per_1");
    assert_eq!(answers.len(), 1, "one answer for one request: {answers:?}");
    assert_eq!(answers[0].0, "once", "\"always\" is this desktop's own promise, the engine hears once");
    assert!(answers[0].1.contains("cargo test per_1"), "the rule was on disk before the answer: {}", answers[0].1);
    race(&mut rt, &mut other, "per_2", ["deny", "allow-always"]);
    let answers = world.engine.answers_to("per_2");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0].0, "reject");
    let rules = std::fs::read_to_string(&world.engine.state().rules).unwrap();
    assert!(!rules.contains("per_2"), "the late answer promised nothing: {rules}");

    // The stream breaks, and the read that catches up still lists the settled request, as one that
    // began before the answer does. No card comes back, and nobody is answered twice.
    let again = json!({
        "id": "per_1", "sessionID": session, "action": "bash", "resources": ["cargo test per_1"],
    });
    world.engine.state().asking.push(again);
    world.engine.cut_streams();
    world.engine.say(&session, "第二条需求");
    until(&mut rt, "what the stream missed", |rt| shows(rt, "第二条需求"));
    follows_the_new_stream(&world, &mut rt);
    refresh(&mut rt);
    assert!(element(&rt, "conversation/approval").is_none(), "{:?}", host.pending_approvals());
    assert_eq!(world.engine.answers_to("per_1").len(), 1);
    world.engine.state().asking.clear();

    // The engine connects to a site nobody allowed yet: the connection waits for its card and then
    // carries bytes.
    let mut tunnel = connect(world.engine.state().ways.last().unwrap(), "docs.example.test:443");
    until(&mut rt, "the card of the connection", |rt| element(rt, &card("allow-once")).is_some());
    assert_eq!(*world.upstream.dialled.lock().unwrap(), Vec::<String>::new(), "nothing left before the answer");
    press(&mut rt, &card("allow-once"));
    assert_eq!(proxy_status(&mut tunnel), "HTTP/1.1 200");
    assert!(carries(&mut tunnel));

    // Stop interrupts the turn once.
    until(&mut rt, "the running turn", |rt| element(rt, "conversation/stop").is_some());
    press(&mut rt, "conversation/stop");
    until(&mut rt, "the stop", |rt| node(rt, "conversation/stop").is_none());
    assert!(!world.engine.is_running(&session));
    let interrupts = |world: &World| {
        let interrupt = format!("POST /api/session/{session}/interrupt");
        world.engine.state().served.iter().filter(|line| **line == interrupt).count()
    };
    assert_eq!(interrupts(&world), 1);
    assert!(carries(&mut tunnel), "a stopped turn does not end the engine's connection");

    // The engine takes the next prompt, and its answer is lost: the desktop looks whether it arrived
    // and does not send it again.
    world.engine.state().lose_next_answer = true;
    assert_eq!(send(&world, &mut rt, "继续整理"), session);
    until(&mut rt, "the prompt", |rt| shows(rt, "继续整理") && node(rt, "conversation/reconciling").is_none());
    assert_eq!(world.engine.prompts_of("继续整理"), 1);
    let message = world.engine.state().prompts.last().unwrap().1.clone();
    let lookup = format!("GET /api/session/{session}/message/{message}");
    assert!(world.engine.state().served.contains(&lookup), "it looked for the prompt by its own id");
    assert_eq!(value(&rt, COMPOSER), "", "it was sent, so the field is free");
    world.engine.say(&session, "第三条需求");
    until(&mut rt, "its answer", |rt| shows(rt, "第三条需求"));

    // The engine dies in the middle of that turn. The next prompt starts another one, which closes
    // what the first one had open; its credential opens nothing any more.
    world.engine.crash();
    fill(&mut rt, COMPOSER, "重新开始");
    until(&mut rt, "the end of the turn", |rt| {
        let send = rt.elements().into_iter().find(|info| info.key.as_deref() == Some("conversation/send"));
        send.is_some_and(|send| !send.disabled)
    });
    press(&mut rt, "conversation/send");
    until(&mut rt, "the new turn", |_| world.engine.prompts_of("重新开始") == 1);
    // The one that was warmed up said which chats there are and ended with the sign-in. The next one was asked
    // which models the account has and took the messages until it died.
    let asked_for = [ActivationReason::Prewarm, ActivationReason::CapabilityDiscovery, ActivationReason::UserAction];
    assert_eq!(engine_asked_for(host_of(&rt)), asked_for);
    assert_eq!(world.engine.start_count(), asked_for.len());
    assert!(!carries(&mut tunnel), "the connection of the engine that is gone is closed");
    let first = connect(&world.engine.state().ways[1], "docs.example.test:443");
    assert_eq!(proxy_status(&mut { first }), "HTTP/1.1 407");
    for sent in ["整理会议记录", "继续整理", "重新开始"] {
        assert_eq!(world.engine.prompts_of(sent), 1, "{sent}");
    }
    assert_eq!(world.engine.state().decided.len(), 2, "one answer for each request");
    world.nothing_left_this_computer();
}

// ── 4. workspace and preview ────────────────────────────────────────────────────────────────

/// AC-06, AC-10: a window without a folder stays without one; the folder the user opens shows its
/// files and what git says about them; each window has terminals of its own; and the preview of a
/// file goes with its folder.
#[test]
fn the_workspace_entry_opens_only_what_was_chosen_and_keeps_windows_apart() {
    let world = World::new("g8-workspace");
    let files = [("src/inner/main.rs", "one\n"), ("src/lib.rs", "lib\n"), ("README.md", "# read me\n")];
    repository(&world.folder.path, &files);
    let folder = world.directory().as_str().to_owned();
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Workspace);
    let id = id_of(&rt);
    let data_root = world.root.path.to_str().unwrap();
    assert_eq!(host.chat(id), None, "no folder was chosen");
    assert!(host.workspaces_snapshot().open.is_empty());
    assert!(element(&rt, feature_workspace::WAY_KEY).is_none() && element(&rt, "workspace/tab-terminal").is_none());
    assert!(!drawn(&rt).iter().any(|(_, text)| text.contains(data_root)), "the data root is never offered");

    assert_text_fields(&rt, "workspace/folder-input");
    fill(&mut rt, "workspace/folder-input", &folder);
    press(&mut rt, "workspace/open-folder");
    until(&mut rt, "the folder", |rt| rail::lists(rt, "src"));
    let name = world.folder.path.file_name().unwrap().to_str().unwrap();
    let way = |rt: &Runtime<WindowShell>, at| label_of(rt, &list_item_key(feature_workspace::WAY_KEY, at));
    let is_in =
        |rt: &Runtime<WindowShell>, folder| rt.elements().iter().any(|info| info.text.as_deref() == Some(folder));
    assert!(is_in(&rt, name), "the open folder has its name");
    rail::enter(&mut rt, "src");
    rail::enter(&mut rt, "inner");
    rail::finds(&mut rt, "main.rs");
    assert_eq!([way(&rt, 0), way(&rt, 1)].map(Option::unwrap), [name, "src"]);
    assert!(is_in(&rt, "inner"));

    // What git says: seen line by line, put back, staged.
    std::fs::write(world.folder.path.join("src/inner/main.rs"), "two\n").unwrap();
    std::fs::write(world.folder.path.join("src/lib.rs"), "library\n").unwrap();
    rail::of_folder(&mut rt, Message::WorkspaceReviewAll);
    let change = |entry, part| action_list_key("workspace/changes", entry, part);
    until(&mut rt, "both changes", |rt| element(rt, &change(1, "open")).is_some());
    press(&mut rt, &change(0, "open"));
    until(&mut rt, "the diff", |rt| element(rt, "workspace/hunks").is_some());
    assert!(is_in(&rt, "one") && is_in(&rt, "two"), "what went and what came");
    press(&mut rt, &change(0, "revert"));
    until(&mut rt, "the change to go", |rt| element(rt, &change(1, "open")).is_none());
    assert_eq!(std::fs::read_to_string(world.folder.path.join("src/inner/main.rs")).unwrap(), "one\n");
    press(&mut rt, &change(0, "stage"));
    until(&mut rt, "nothing left to stage", |rt| element(rt, "workspace/changes-none").is_some());
    let staged = Command::new("git").args(["diff", "--name-only"]).current_dir(&world.folder.path).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&staged.stdout), "", "git has it staged");
    assert_eq!(std::fs::read_to_string(world.folder.path.join("src/lib.rs")).unwrap(), "library\n");

    // Two windows, a terminal each. The one that closes takes its own along and no other.
    let mut other = window(&host, Surface::Workspace);
    let (mine, theirs) = (terminal(&mut rt), terminal(&mut other));
    told(&mut other, &format!("test \"$PWD\" = '{folder}' && echo here=$((1+1))."), |line| line == "here=2.");
    host.close_window(id);
    drop(rt);
    until(&mut other, "the end of the closed window's shell", |_| !runs(mine));
    told(&mut other, "echo still=$$.", |line| line == format!("still={theirs}."));
    let mut rt = other;

    // A preview belongs to its folder: opening another one takes it away.
    rail::enter(&mut rt, "README.md");
    until(&mut rt, "the preview", |rt| rail::reads(rt).is_some());
    assert_eq!(rail::reads(&rt).as_deref(), Some("# read me\n"));
    let second = TempRoot::new("g8-workspace-second", BuildChannel::Dev);
    std::fs::create_dir_all(&second.path).unwrap();
    rail::of_folder(&mut rt, Message::WorkspaceClose);
    until(&mut rt, "the closed folder", |rt| element(rt, "workspace/choose").is_some());
    until(&mut rt, "the end of the shell", |_| !runs(theirs));
    fill(&mut rt, "workspace/folder-input", second.path.to_str().unwrap());
    press(&mut rt, "workspace/open-folder");
    until(&mut rt, "the second folder", |rt| element(rt, feature_workspace::WAY_KEY).is_some());
    let page = format!("{:?}", host.page(id_of(&rt)).unwrap());
    assert!(!page.contains("read me") && !page.contains(&folder), "nothing of the first folder is left: {page}");
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// The preview authority of a folder whose files have a recorded digest. Production records none for
/// a file on disk, so this one stands in for it; the reader and its check are Production's.
struct Recorded {
    root: CanonicalDirectory,
    digest: Sha256Digest,
}

impl codepuppy_preview::Ports for Recorded {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
        let PreviewResourceRef::WorkspaceFile { relative_path, .. } = resource else {
            return Err(codepuppy_preview::DomainError::NotAuthorised);
        };
        Ok(codepuppy_preview::AuthorisedResource {
            fence: fence.clone(),
            location: Some(codepuppy_preview::ResolvedLocation {
                root: self.root.clone(),
                real_path: format!("{}/{relative_path}", self.root.as_str()),
            }),
            plan: codepuppy_preview::ReadPlan::Bytes {
                facts: codepuppy_preview::ContentFacts { name: relative_path.clone(), ..Default::default() },
                integrity: codepuppy_preview::ExpectedIntegrity {
                    total_bytes: None,
                    final_digest: Some(self.digest),
                    chunk_digests: Vec::new(),
                },
            },
        })
    }
}

/// AC-10: bytes that are not the recorded ones are never shown, and the window says why.
#[test]
fn the_preview_refuses_a_file_that_is_not_the_recorded_one() {
    let world = World::new("g8-digest");
    let report = world.folder.path.join("report.md");
    std::fs::write(&report, "the report").unwrap();
    let mut composed = world.compose();
    let recorded = Recorded { root: world.directory(), digest: Sha256Digest::hash_bytes(b"the report") };
    composed.environment.preview_authority = Some(Arc::new(recorded));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Workspace);
    rail::enter(&mut rt, "report.md");
    until(&mut rt, "the preview", |rt| rail::reads(rt).is_some());
    assert_eq!(rail::reads(&rt).as_deref(), Some("the report"));

    // The same length, one byte changed.
    std::fs::write(&report, "the rep0rt").unwrap();
    rail::enter(&mut rt, "report.md");
    until(&mut rt, "the refusal", |rt| element(rt, "workspace/preview-blocked").is_some());
    assert_eq!(says(&rt, "workspace/preview-blocked"), Some(Message::WorkspaceIntegrityMismatch.key()));
    assert!(!format!("{:?}", host.page(id_of(&rt)).unwrap()).contains("rep0rt"));
    world.nothing_left_this_computer();
}

// ── 5. customization ────────────────────────────────────────────────────────────────────────

/// AC-14: what the signed catalog offers is installed, tried, switched off and taken away by presses.
/// A connector that was signed in to stays so when nobody uses it for a while; a plugin that takes the
/// engine down stays out until the user lets it back in.
#[test]
fn the_customization_entry_installs_signs_in_quarantines_and_removes() {
    let world = World::new("g8-customization");
    let payload = publish_catalog(&world.platform);
    let mut composed = world.compose();
    let services = composed.environment.customization.take().unwrap();
    let watched = Arc::new(Watched::over(services.launcher.clone().unwrap()));
    composed.environment.customization =
        Some(CustomizationServices { launcher: Some(watched.clone() as Arc<dyn ConnectorLauncher>), ..services });
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Customization);
    show_catalog(&mut rt);
    assert!(offered(&rt).len() > 10, "nobody pressed anything for it: {:?}", offered(&rt));

    // The signed package with a connector: installed from its own ZIP.
    let video = pid("package:video");
    let state_of = |host: &DesktopHost, id: &PackageId| host.package_state(id, &InstallScope::Global);
    install_offered(&mut rt, "Audio and video", &video);
    assert_eq!(state_of(&host, &video), Some(PackageRuntimeState::Active));

    // A catalog whose signature does not fit is refused, and the last good one stays.
    show_packages(&mut rt);
    let known = offered(&rt);
    let sequence = "v2/channels/stable.json";
    let good = world.platform.state().catalog[sequence].clone();
    let changed = String::from_utf8(good.clone()).unwrap().replace("\"sequence\": 10", "\"sequence\": 11");
    world.platform.state().catalog.insert(sequence.into(), changed.into());
    press(&mut rt, "customization/refresh");
    assert!(host.job_error(id_of(&rt)).is_some(), "the page says that the refresh failed");
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!(offered(&rt), known);
    world.platform.state().catalog.insert(sequence.into(), good);
    press(&mut rt, "customization/refresh");
    assert_eq!(host.job_error(id_of(&rt)), None);

    // It is tried on the engine, switched off and taken away.
    let status = |rt: &Runtime<WindowShell>| package_status(rt).unwrap();
    open_installed(&mut rt, &video);
    world.engine.offers_local("codepuppy-video");
    let try_it = |rt: &mut Runtime<WindowShell>| choose_in(rt, DETAIL_MENU, Message::CustomizationTestConnection);
    assert_eq!(status(&rt), Message::CustomizationStatusEnabled.key(), "nobody has seen it work");
    try_it(&mut rt);
    let healthy = Some(Message::CustomizationConnectorHealthy.key().to_owned());
    assert_eq!((host.job_error(id_of(&rt)), page_says(&rt)), (None, healthy.clone()));
    assert_eq!(status(&rt), Message::CustomizationWordReady.key());

    // Nobody uses it for longer than an idle connector is kept: the engine ends its transport, what
    // the user agreed to stays in the ledger, and the next use connects it anew.
    let (started, stopped) = (|| watched.started.load(SeqCst), || watched.stopped.load(SeqCst));
    let asked = |what: &str| world.engine.asked(&format!("POST /api/experimental/mcp/codepuppy-video/{what}"));
    let agreed = world.agreed();
    assert!(agreed.contains(video.as_str()), "{agreed}");
    world.clock.advance_millis(300_000);
    until(&mut rt, "the end of the idle connector", |rt| {
        world.clock.advance_millis(1_000);
        host_of(rt).poll_background();
        asked("disconnect") == 1
    });
    assert_eq!(world.engine.state().connectors["codepuppy-video"], "disabled");
    assert_eq!((asked("connect"), world.agreed()), (1, agreed));
    until(&mut rt, "the connector to be let go of", |_| stopped() == 1);
    try_it(&mut rt);
    assert_eq!((host.job_error(id_of(&rt)), page_says(&rt)), (None, healthy.clone()));
    assert_eq!((asked("connect"), started()), (2, 2), "the next use connected it once more");

    // It ran a moment ago, and its program is gone since: it is started for the test, and the page says at what.
    let gone = "[codepuppy:dependency_missing] ENOENT: no such file or directory, posix_spawn 'uvx'";
    world.engine.state().breaks.insert("codepuppy-video".into(), gone);
    assert_eq!(world.engine.state().connectors["codepuppy-video"], "connected");
    try_it(&mut rt);
    let because = "This test failed: A program it needs to start is missing";
    assert_eq!((page_says(&rt).as_deref(), asked("connect")), (Some(because), 3));
    assert_eq!(status(&rt), Message::CustomizationConnectorFailed.key());
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTurnOn);
    assert_eq!(status(&rt), Message::CustomizationWordOff.key());
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationRemove);
    assert_eq!((host.job_error(id_of(&rt)), state_of(&host, &video)), (None, None));

    // The one signed connector that wants a sign-in is published without a copy in this build, so its
    // definition goes into the ledger directly. The rest is the user's: signed in on the engine, tried.
    let supabase = pid("package:supabase");
    host.install_package(&connector_of(&payload, &supabase)).unwrap();
    refresh(&mut rt);
    open_installed(&mut rt, &supabase);
    assert_eq!(status(&rt), Message::CustomizationWordSignIn.key());
    press(&mut rt, "customization/detail:authorize");
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert_eq!(world.browser.opened(), ["https://supabase.example.test/authorize?state=s"]);
    assert_eq!(status(&rt), Message::CustomizationStatusEnabled.key(), "signed in, and nobody has seen it work");
    try_it(&mut rt);
    assert_eq!((host.job_error(id_of(&rt)), page_says(&rt)), (None, healthy.clone()));
    assert_eq!(status(&rt), Message::CustomizationWordReady.key());

    // Nobody uses it for longer than an idle connector is kept: it goes, the sign-in stays, and the
    // next test starts it again without one.
    until(&mut rt, "the end of the removed connector", |_| stopped() == 2);
    assert_eq!(started(), 3);
    world.clock.advance_millis(300_000);
    until(&mut rt, "the end of the idle connector", |rt| {
        world.clock.advance_millis(1_000);
        host_of(rt).poll_background();
        stopped() == 3
    });
    assert_eq!(world.engine.asked("POST /api/experimental/mcp/supabase/disconnect"), 0, "that would sign it out");
    assert_eq!(status(&rt), Message::CustomizationWordReady.key(), "never back to the sign-in");
    assert!(element(&rt, "customization/detail:authorize").is_none());
    try_it(&mut rt);
    assert_eq!((host.job_error(id_of(&rt)), page_says(&rt)), (None, healthy));
    assert_eq!(started(), 4, "the next use started it once more");
    assert_eq!(world.browser.opened().len(), 1, "nobody had to sign in again");

    // A plugin takes the engine down while it loads: it is not loaded again until the user lets it,
    // which outlives a cold start, as the tombstone of the first package does.
    let guard = host_code("guard");
    let guard_id = pid(guard["id"].as_str().unwrap());
    install_plugin(&world, &host, &guard);
    let answers = host.sidecar_answers();
    let begin = |generation: u64| {
        let load = SidecarInbound::HostCodeBegin(HostCodeBeginRequest {
            request_id: HostCodeRequestId::new("load").unwrap(),
            package_id: guard_id.clone(),
            scope_key: String::new(),
            entry_id: PLUGIN_ENTRY.into(),
            directory: world.directory(),
            digest: HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"guard runtime") },
        });
        let epoch = host.account_snapshot().unwrap().epoch;
        let engine = AskingEngine { generation: EngineGeneration::new(generation), account_epoch: epoch, fence: None };
        match answers.answer(&engine, &load) {
            Some(HostReply::HostCodeBegin(reply)) => reply,
            other => panic!("{other:?}"),
        }
    };
    let first = begin(11);
    assert!(matches!(first, HostCodeBeginReply::Admitted(_)), "{first:?}");
    answers.engine_broke(EngineGeneration::new(11), TripReason::SidecarUnexpectedExit);
    refresh(&mut rt);
    assert!(matches!(state_of(&host, &guard_id), Some(PackageRuntimeState::Quarantined(_))));
    assert_eq!(begin(12), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    host.shutdown(PATIENCE);
    drop((rt, answers, host));

    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    assert!(host.package_tombstoned(&video).unwrap(), "what the user removed is not brought back");
    assert_eq!(state_of(&host, &video), None);
    assert_eq!(state_of(&host, &supabase), Some(PackageRuntimeState::Active), "still signed in");
    open_installed(&mut rt, &guard_id);
    assert_eq!(status(&rt), Message::CustomizationWordCrashed.key());
    assert!(element(&rt, "customization/detail-crashed").is_some());
    press(&mut rt, "customization/detail:reset");
    assert_eq!(state_of(&host, &guard_id), Some(PackageRuntimeState::Active));
    assert!(element(&rt, "customization/detail-crashed").is_none());
    assert_eq!(host.job_error(id_of(&rt)), None);
    world.nothing_left_this_computer();
}

/// A connector that drops out while its page is open is said to be broken there, and one that comes back to be ready:
/// the engine tells that something changed, and nobody presses anything for it.
#[test]
fn a_connector_that_drops_out_changes_the_page_without_a_press() {
    let world = World::new("g8-drops-out");
    publish_catalog(&world.platform);
    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    show_catalog(&mut rt);
    // The test of another one starts the engine, which has the folder of the user open.
    install_offered(&mut rt, "Audio and video", &pid("package:video"));
    world.engine.offers_local("codepuppy-video");
    world.engine.state().folders = vec![world.directory()];
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTestConnection);

    let servers = json!({ "mcpServers": { "docs": { "type": "http", "url": "https://docs.example.test/mcp" } } });
    let plugin = convert("/tmp/docs.json", LocalFile::Servers(servers)).unwrap();
    let docs = pid(plugin.definition["id"].as_str().unwrap());
    host.import_plugin(id_of(&rt), plugin, InstallScope::Global).unwrap();
    until(&mut rt, "the question whether to install it", |rt| element(rt, "customization/consent:allow").is_some());
    press(&mut rt, "customization/consent:allow");
    open_installed(&mut rt, &docs);
    let told = || world.engine.asked("PUT /api/experimental/mcp/docs") > 0;
    until(&mut rt, "the engine to be told of it", |_| told() && !world.engine.state().streams.is_empty());

    world.engine.state().breaks.insert("docs".to_owned(), "connect ECONNREFUSED 192.0.2.1:443");
    for (status, says) in [
        ("connected", Message::CustomizationWordReady),
        ("failed", Message::CustomizationConnectorFailed),
        ("connected", Message::CustomizationWordReady),
    ] {
        let mut engine = world.engine.state();
        engine.connectors.insert("docs".to_owned(), status);
        engine.publish("mcp.status.changed", &json!({ "server": "docs" }), "");
        drop(engine);
        until(&mut rt, says.key(), |rt| package_status(rt).as_deref() == Some(says.key()));
    }
    world.nothing_left_this_computer();
}

/// A clear of the credentials takes what the user gave the connectors too: the keys they typed, and the
/// sign-ins the engine keeps, which only an engine removes. What stays is said to stay, and the clear can be
/// asked for again. The next start knows of none of it, and the packages and chats are as they were.
#[test]
fn a_clear_of_the_credentials_takes_the_keys_and_the_sign_ins_of_connectors() {
    const KEY: &str = "FAKE-typed-key";
    let world = World::new("g8-clear-credentials");
    let payload = publish_catalog(&world.platform);
    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    let (keyed, signed) = (pid("package:github"), pid("package:supabase"));
    for connector in [&keyed, &signed] {
        host.install_package(&connector_of(&payload, connector)).unwrap();
    }
    world.engine.keeps("ses_kept", world.directory().as_str(), "Pricing", 5);
    let state_of = |host: &DesktopHost, id: &PackageId| host.package_state(id, &InstallScope::Global);
    let waits = |host: &DesktopHost| {
        [&keyed, &signed].map(|id| matches!(state_of(host, id), Some(PackageRuntimeState::NeedsAuth(_))))
    };
    assert_eq!(waits(&host), [true, true]);

    open_installed(&mut rt, &keyed);
    press(&mut rt, "customization/detail:fill");
    fill(&mut rt, option_input(0), KEY);
    press(&mut rt, OPTIONS_SAVE);
    open_installed(&mut rt, &signed);
    press(&mut rt, "customization/detail:authorize");
    assert_eq!((host.job_error(id_of(&rt)), waits(&host)), (None, [false, false]));
    // The key is stored sealed: a file of its own says that it is there, and none has it as it was typed.
    let sealed = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::PackageSecrets));
    let holds_key = || {
        let stored = files(&world.root.path);
        assert!(!stored.values().any(|bytes| contains(bytes, KEY.as_bytes())), "it can be read as it was typed");
        stored.keys().any(|path| path.starts_with(&sealed))
    };
    let sign_ins = || world.engine.state().sign_ins.len();
    // The ledger has a note of every sign-in, behind the packages.
    let is_noted = || !world.agreed().ends_with(" []");
    assert!(holds_key() && sign_ins() == 1 && is_noted(), "{}", world.agreed());

    let clear = |rt: &mut Runtime<WindowShell>| {
        ask_to_clear(rt, ClearLevel::Credentials);
        press_only(rt, "app/clear-dialog:confirm");
        until(rt, "the end of the clear", |rt| {
            let phase = host_of(rt).clear_phase();
            matches!(phase, ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
        });
    };
    // The engine does not let go of what it keeps, or there is none to ask: the rest goes, and the window says
    // what did not.
    let stays = Some(HostError::ClearStayed(codepuppy_desktop::application::ClearLeftBehind {
        connectors: true,
        ..Default::default()
    }));
    let refusals: [fn(&mut EngineState); 2] = [|engine| engine.clings = true, |engine| engine.broken = true];
    for refuses in refusals {
        refuses(&mut world.engine.state());
        clear(&mut rt);
        assert_eq!((host.job_error(id_of(&rt)), sign_ins(), holds_key()), (stays.clone(), 1, false));
        assert!(matches!(host.clear_phase(), ClearPhase::Aborted { reason: ClearAbortReason::WipeFailed, .. }));
        let mut engine = world.engine.state();
        (engine.clings, engine.broken) = (false, false);
    }
    clear(&mut rt);
    assert_eq!((host.job_error(id_of(&rt)), sign_ins(), holds_key(), is_noted()), (None, 0, false, false));
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    assert_eq!(waits(&host), [true, true], "and the page says so");
    assert!(world.engine.state().chats.contains_key("ses_kept"));
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    drop((rt, host));

    let host = world.start();
    let _rt = window(&host, Surface::Customization);
    assert_eq!((waits(&host), sign_ins(), holds_key()), ([true, true], 0, false), "nor after the next start");
    world.nothing_left_this_computer();
}

/// The pages of the wallet, whose removal waits at `removing` once it `is_slow`. Nothing may be written meanwhile.
#[derive(Default)]
struct SlowPages {
    is_slow: AtomicBool,
    removing: StepGate,
}

impl AccountEpochSink for SlowPages {
    fn account_epoch_changed(&self, _: AccountEpoch, _: WalletOwner) -> EpochWipeReport {
        EpochWipeReport::default()
    }

    fn wipe_ended_epochs(&self) -> EpochWipeReport {
        if self.is_slow.swap(false, SeqCst) {
            self.removing.pass();
        }
        EpochWipeReport::default()
    }
}

/// What the user saves or signs in to while the credentials are removed is not there afterwards: a key is not stored
/// once the account it was typed under has gone, and the engine is asked again after a sign-in that was made beside.
/// What was typed is still in its fields and can be saved.
#[test]
fn a_key_or_a_sign_in_made_while_the_credentials_go_does_not_come_back() {
    clear_beside_a_sign_in("g8-clear-beside", false);
}

/// The same when the service answers a sign-in only as the clear ends it.
#[test]
fn a_sign_in_that_is_answered_late_does_not_come_back_after_the_credentials_went() {
    clear_beside_a_sign_in("g8-clear-late", true);
}

fn clear_beside_a_sign_in(name: &str, agrees_late: bool) {
    let world = World::new(name);
    let payload = publish_catalog(&world.platform);
    let (pages, lists) = (Arc::new(SlowPages::default()), Arc::new(StepGate::default()));
    let mut composed = world.compose();
    composed.environment.web_surfaces = Some(pages.clone());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let [mut rt, mut beside] = [(); 2].map(|()| window(&host, Surface::Customization));
    let mut models = window(&host, Surface::Models);
    let (keyed, signed) = (pid("package:github"), pid("package:supabase"));
    for connector in [&keyed, &signed] {
        host.install_package(&connector_of(&payload, connector)).unwrap();
    }
    for (rt, connector) in [(&mut rt, &keyed), (&mut beside, &signed)] {
        open_installed(rt, connector);
    }
    press(&mut rt, "customization/detail:fill");
    fill(&mut rt, option_input(0), "FAKE-late-key");
    press(&mut models, "models/picker");
    press(&mut models, "models/byok-missing#0:edit");
    fill(&mut models, "models/custom-key", "FAKE-late-own-key");
    let has_key = || !host.account_service().unwrap().byok_status().configured.is_empty();
    let waits = || {
        let of = |id| host.package_state(id, &InstallScope::Global);
        [&keyed, &signed].map(|id| matches!(of(id), Some(PackageRuntimeState::NeedsAuth(_))))
    };
    // An engine ran on this data root before.
    write(&world.engine.state().database.clone(), b"");
    world.engine.state().lists = Some(lists.clone());
    world.engine.state().agrees_late = agrees_late;
    pages.is_slow.store(true, SeqCst);
    host.clear_as_asked(id_of(&rt), ClearLevel::Credentials).unwrap();

    // The engine has just said that no sign-in is left as the user signs in to one.
    until(&mut rt, "what the engine keeps", |_| lists.entered() == 1);
    lists.release(1);
    until(&mut rt, "what the engine still keeps", |_| lists.entered() == 2);
    let pages_opened = world.browser.opened().len();
    press_only(&mut beside, "customization/detail:authorize");
    if agrees_late {
        until(&mut beside, "the page of the service", |_| world.browser.opened().len() > pages_opened);
    } else {
        until(&mut beside, "the sign-in", |_| !world.engine.state().sign_ins.is_empty());
        until(&mut beside, "its record", |_| !waits()[1]);
    }
    lists.release(100);
    // The credentials go now, and both keys are saved.
    until(&mut rt, "the removal", |_| pages.removing.entered() == 1);
    press_only(&mut rt, OPTIONS_SAVE);
    press_only(&mut models, "models/byok-save");
    until(&mut rt, "both wait", |rt| {
        let loads = host_of(rt).runtime_diagnostics().lane_loads();
        loads["host"].is_held && loads["account"].is_held
    });
    pages.removing.release(1);
    until(&mut rt, "the end of the clear", |rt| {
        !matches!(host_of(rt).clear_phase(), ClearPhase::Quiescing { .. } | ClearPhase::Wiping { .. })
    });
    settle_writes(&mut rt);
    settle_writes(&mut models);

    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
    assert_eq!((waits(), has_key()), ([true, true], false), "stored again after they went");
    assert_eq!(world.engine.state().sign_ins.len(), 0);
    press(&mut rt, OPTIONS_SAVE);
    press(&mut models, "models/byok-save");
    assert_eq!((waits(), has_key()), ([false, true], true), "nothing has to be typed again");
    assert_eq!((pages.removing.overstayed(), lists.overstayed()), (0, 0));
    world.nothing_left_this_computer();
}

/// The endpoint the user added stays when the credentials go, its key does not: not the one it had, and not a new
/// one that is saved while they go. What was typed is still in the form and can be saved.
#[test]
fn a_new_key_of_an_endpoint_saved_while_the_credentials_go_does_not_come_back() {
    let world = World::new("g8-clear-endpoint-key");
    let pages = Arc::new(SlowPages::default());
    let mut composed = world.compose();
    composed.environment.web_surfaces = Some(pages.clone());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Settings);
    let mut models = window(&host, Surface::Models);
    press(&mut models, "models/picker");
    press(&mut models, "models/custom-add");
    for (field, text) in [
        ("models/custom-id", "my-lab"),
        ("models/custom-name", "my-lab"),
        ("models/custom-url", "https://lab.example.test/v1"),
        ("models/custom-model", "lab-large"),
        ("models/custom-key", "FAKE-first-key"),
    ] {
        fill(&mut models, field, text);
    }
    host.picker_action(id_of(&models), PickerAction::SaveCustomProvider).unwrap();
    settle_writes(&mut models);
    let keyed = || {
        let known = host.account_service().unwrap().snapshot().byok_providers;
        known.iter().map(|id| id.as_str().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(keyed(), ["my-lab"]);

    let edit = PickerAction::EditCustomProvider(ProviderId::new("my-lab").unwrap());
    host.picker_action(id_of(&models), edit).unwrap();
    refresh(&mut models);
    fill(&mut models, "models/custom-key", "FAKE-new-key");
    pages.is_slow.store(true, SeqCst);
    host.clear_as_asked(id_of(&rt), ClearLevel::Credentials).unwrap();
    until(&mut rt, "the removal", |_| pages.removing.entered() == 1);
    host.picker_action(id_of(&models), PickerAction::SaveCustomProvider).unwrap();
    until(&mut rt, "the save waits", |rt| host_of(rt).runtime_diagnostics().lane_loads()["account"].is_held);
    pages.removing.release(1);
    until(&mut rt, "the end of the clear", |rt| {
        !matches!(host_of(rt).clear_phase(), ClearPhase::Quiescing { .. } | ClearPhase::Wiping { .. })
    });
    settle_writes(&mut rt);
    settle_writes(&mut models);
    assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
    assert_eq!(keyed(), [] as [String; 0], "stored again after they went");

    host.picker_action(id_of(&models), PickerAction::SaveCustomProvider).unwrap();
    settle_writes(&mut models);
    assert_eq!(keyed(), ["my-lab"], "nothing has to be typed again");
    assert_eq!(pages.removing.overstayed(), 0);
    world.nothing_left_this_computer();
}

fn ends_clearing(host: &DesktopHost) {
    poll_until(host, "the end of the clear", |host| {
        matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
    });
}

/// Another directory takes the place of the data root while everything is cleared, and is gone again after it. Nothing
/// of what is installed has gone, so it works on in this run, and a clear of the credentials finds the sign-ins.
#[test]
fn packages_and_their_sign_ins_are_there_again_once_the_data_root_is_back_after_a_clear() {
    for clears_at_once in [false, true] {
        let world = World::new("g8-clear-comes-back");
        let payload = publish_catalog(&world.platform);
        let pages = Arc::new(SlowPages::default());
        let mut composed = world.compose();
        composed.environment.web_surfaces = Some(pages.clone());
        let host = composed.desktop_host(world.config(Some(world.directory())));
        let mut rt = window(&host, Surface::Customization);
        let signed = pid("package:supabase");
        host.install_package(&connector_of(&payload, &signed)).unwrap();
        open_installed(&mut rt, &signed);
        press(&mut rt, "customization/detail:authorize");
        let state = |host: &DesktopHost| host.package_state(&signed, &InstallScope::Global);
        let is_noted = || !world.agreed().ends_with(" []");
        let before = state(&host);
        assert!(is_noted() && before.is_some(), "{before:?}");

        pages.is_slow.store(true, SeqCst);
        host.clear_as_asked(id_of(&rt), ClearLevel::Data).unwrap();
        until(&mut rt, "the removal", |_| pages.removing.entered() == 1);
        let (root, aside) = (world.root.path.clone(), world.root.path.with_extension("aside"));
        std::fs::remove_dir_all(&aside).ok();
        std::fs::rename(&root, &aside).unwrap();
        std::fs::create_dir(&root).unwrap();
        pages.removing.release(1);
        ends_clearing(&host);
        assert_eq!(host.job_error(id_of(&rt)), Some(HostError::OperationRefused(Message::AppDataBlocked)));
        // The texts the user has not sent are kept again once nothing is cleared: that has to be over before the
        // directory goes.
        settle_writes(&mut rt);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::rename(&aside, &root).unwrap();

        if clears_at_once {
            // What the window heard of the first clear is still there: only how this one ended counts.
            host.clear_as_asked(id_of(&rt), ClearLevel::Credentials).unwrap();
            ends_clearing(&host);
            let ended = host.clear_phase();
            assert!(matches!(ended, ClearPhase::Completed { .. }), "{ended:?}");
            assert!(!is_noted(), "it says that all of them went: {}", world.agreed());
        } else {
            until(&mut rt, "what is installed", |rt| state(host_of(rt)) == before);
        }
        world.nothing_left_this_computer();
    }
}

/// Every file below `folder` with what is in it.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        match std::fs::read_dir(&path) {
            Ok(_) => found.extend(files(&path)),
            Err(_) => drop(found.insert(path.clone(), std::fs::read(&path).unwrap_or_default())),
        }
    }
    found
}

fn contains(bytes: &[u8], what: &[u8]) -> bool {
    bytes.windows(what.len()).any(|found| found == what)
}

/// Installs `plugin` with the user's consent, and its runtime where the published snapshot has an
/// engine load it from.
fn install_plugin(world: &World, host: &DesktopHost, plugin: &Value) {
    host.install_package(&install(plugin, false, true)).unwrap();
    let snapshot = std::fs::read(world.root.compose().runtime_snapshot.path()).unwrap();
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let packages = snapshot["packages"].as_array().unwrap();
    let installed = packages.iter().find(|package| package["packageId"] == plugin["id"]).unwrap();
    let load_target = Path::new(installed["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
    std::fs::create_dir_all(load_target).unwrap();
    std::fs::write(load_target.join("server.mjs"), "export default async () => ({})").unwrap();
}

/// The connector launcher of Production, which counts what it starts and what is ended.
struct Watched {
    launcher: Arc<dyn ConnectorLauncher>,
    started: AtomicUsize,
    stopped: Arc<AtomicUsize>,
}

struct WatchedConnector {
    connector: Arc<dyn ConnectorInstance>,
    stopped: Arc<AtomicUsize>,
}

impl Watched {
    fn over(launcher: Arc<dyn ConnectorLauncher>) -> Watched {
        Watched { launcher, started: AtomicUsize::new(0), stopped: Arc::default() }
    }
}

impl ConnectorLauncher for Watched {
    fn launch(
        &self,
        launch: &ConnectorLaunch,
        start: &StartContext,
    ) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let connector = self.launcher.launch(launch, start)?;
        self.started.fetch_add(1, SeqCst);
        Ok(Arc::new(WatchedConnector { connector, stopped: Arc::clone(&self.stopped) }))
    }

    fn present(&self) -> Option<EngineGeneration> {
        self.launcher.present()
    }
}

impl ConnectorInstance for WatchedConnector {
    fn stop(&self, within_ms: u32) -> StopReport {
        self.stopped.fetch_add(1, SeqCst);
        self.connector.stop(within_ms)
    }
}

/// The published connector of the package `id`, as the materializer hands it to the host.
fn connector_of(payload: &Value, id: &PackageId) -> PackageInstall {
    let packages = payload["packages"].as_array().unwrap();
    let published = packages.iter().find(|package| package["id"] == id.as_str()).unwrap();
    let entries = published["manifest"]["entries"].as_array().unwrap();
    let mut connector = entries.iter().find(|entry| entry["kind"] == "mcp").unwrap().clone();
    connector["sourcePath"] = json!("README.md");
    let mut definition = packages::bare("supabase");
    definition["id"] = json!(id.as_str());
    definition["secrets"] = published["manifest"]["secrets"].clone();
    definition["tree"].as_array_mut().unwrap().push(packages::file_node("README.md", b"supabase"));
    packages::reseal(&mut definition);
    let mut installed = install(&definition, false, false);
    definition["entries"] = json!([connector]);
    installed.manifest_json = definition.to_string();
    installed.manifest_digest = Sha256Digest::hash_bytes(packages::canonical(&definition).as_bytes());
    installed.components.push(ComponentRecord {
        kind: LedgerComponentKind::Mcp,
        name: connector["sourceName"].as_str().unwrap().to_owned(),
        entry_id: connector["id"].as_str().unwrap().to_owned(),
        component_digest: Sha256Digest::hash_bytes(connector.to_string().as_bytes()),
        enabled: true,
        policy_resources_json: None,
        runtime: None,
    });
    installed
}

// ── 6. automation ───────────────────────────────────────────────────────────────────────────

/// A task that is due every hour from now on.
fn hourly(world: &World, id: &str, prompt: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(id).unwrap(),
        name: id.to_owned(),
        prompt: prompt.to_owned(),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: world.clock.now_utc(),
        next_due: None,
    }
}

/// AC-06, AC-13: the disk does not give the stored sign-in back just as the system starts the application for a task
/// that is due. The task waits for the next look at it: nobody signed out, and without the account there is no model to
/// run it on.
#[test]
fn a_task_that_is_due_waits_for_a_sign_in_that_could_not_be_read_at_once() {
    let world = World::new("g8-automation-unread");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_r");
    host.upsert_automation(hourly(&world, "brief", "写一份晨报")).unwrap();
    host.shutdown(PATIENCE);
    drop((rt, host));

    let stored = world.root.compose().layout.path(LayoutKey::Auth).to_path_buf();
    // Something else stands in its place, which nobody can read either.
    let aside = stored.with_extension("aside");
    std::fs::rename(&stored, &aside).unwrap();
    std::fs::create_dir(&stored).unwrap();
    world.clock.advance_millis(3_600_000);
    let host = world.start();
    let plan = BackgroundPlan { id: String::from("automations"), revision: 1 };
    let (sent, is_given_back) = (|| world.engine.prompts_of("写一份晨报"), AtomicBool::new(false));
    let goes_on = || {
        if host.unreadable_credentials() == [LayoutKey::Auth] && !is_given_back.swap(true, SeqCst) {
            std::fs::remove_dir(&stored).unwrap();
            std::fs::rename(&aside, &stored).unwrap();
            world.clock.advance_millis(5_000);
        }
        sent() > 0 || runs_of(&host).iter().any(|run| run.phase.is_terminal())
    };
    assert_eq!(host.run_background_schedule(&plan, goes_on), BackgroundResume::Resumed);
    let phases: Vec<RunPhase> = runs_of(&host).into_iter().map(|run| run.phase).collect();
    assert_eq!((account_of(&host).as_deref(), sent()), (Some("acct_r"), 1), "{phases:?}");
}

/// AC-06, AC-11: a task that is due runs without a window, once however often the system wakes the
/// application; one started from a window goes on when the window closes; one whose start got no
/// answer is found again after a restart; and its report and cloud task are looked at without
/// running anything.
#[test]
fn the_automation_entry_runs_each_slot_once_with_and_without_a_window() {
    let world = World::new("g8-automation");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_r");
    host.upsert_automation(hourly(&world, "brief", "写一份晨报")).unwrap();
    host.shutdown(PATIENCE);
    drop((rt, host));
    let earlier = world.engine.start_count();
    let looks = || world.platform.count("GET /catalog/v2/channels/trust.json");
    let looked = looks();

    // An hour later the operating system starts the application for its schedule, without a window.
    world.clock.advance_millis(3_600_000);
    let host = world.start();
    let plan = BackgroundPlan { id: String::from("automations"), revision: 1 };
    let sent = || world.engine.prompts_of("写一份晨报");
    assert_eq!(host.run_background_schedule(&plan, || sent() > 0), BackgroundResume::Resumed);
    assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::AlreadyResumed);
    let session = world.engine.session_of("写一份晨报");
    keep_going(&world, &host, "the turn", |_| world.engine.is_running(&session));
    for _ in 0..3 {
        host.on_system_wake();
        host.flush_background();
    }
    assert_eq!((sent(), runs_of(&host).len()), (1, 1), "one slot, one run");
    assert_eq!(world.engine.start_count() - earlier, 1, "one primary engine");
    assert_eq!(looks(), looked, "nobody is there who wants to know what extensions there are");
    world.engine.say(&session, "今天有三件事");
    world.engine.end_turn(&session);
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 0));

    // A window comes up and shows its report. The engine is only read for it, and only once.
    let mut rt = window(&host, Surface::Automations);
    press(&mut rt, "app/new-automation");
    assert_text_fields(&rt, "automation/sentence");
    show_automation(&mut rt, "brief");
    let last_run = |rt: &Runtime<WindowShell>| text_of(rt, "automation/run-0-status");
    let succeeded = Some(said(&rt, Message::AutomationRunSucceeded));
    assert_eq!(last_run(&rt), succeeded);
    let served = || world.engine.state().served.clone();
    let before = served().len();
    press(&mut rt, "automation/result#0");
    press(&mut rt, "automation/run-report");
    until(&mut rt, "the report", |rt| host_of(rt).preview_pane(id_of(rt)).is_some());
    go(&mut rt, Surface::Workspace);
    assert_eq!(rail::reads(&rt).as_deref(), Some("今天有三件事"));
    let read = served().split_off(before);
    assert!(read.iter().all(|line| line.starts_with("GET ")), "a report is only read: {read:?}");
    let before = served().len();
    go(&mut rt, Surface::Automations);
    press(&mut rt, "automation/result#0");
    press(&mut rt, "automation/run-report");
    go(&mut rt, Surface::Workspace);
    assert_eq!(rail::reads(&rt).as_deref(), Some("今天有三件事"));
    let read = served().split_off(before);
    assert!(read.iter().all(|line| line.starts_with("GET ")), "opening it again only reads: {read:?}");

    // The user runs it now, its engine starts a cloud task, and the window closes in the middle. The
    // run belongs to the application: it goes on and ends without a window, once its task has ended.
    go(&mut rt, Surface::Automations);
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the run", |rt| sent() == 2 && runs_of(host_of(rt)).len() == 2);
    let session = runs_of(&host)[1].staged.session_id.as_str().to_owned();
    until(&mut rt, "the turn", |_| world.engine.is_running(&session));
    let epoch = host.account_snapshot().unwrap().epoch;
    let review = r#"{"kind":"code-review"}"#;
    let reply = cloud_tool(&host.sidecar_answers(), epoch, &session, CloudCallTool::CloudDispatch, review);
    assert!(matches!(reply, CloudCallReply::Succeeded { ok: true, .. }), "{reply:?}");
    let job = "job_acct_r_1";
    host.on_system_wake();
    until(&mut rt, "the cloud task", |rt| text_of(rt, "automation/run-0-cloud-0").is_some());
    assert!(text_of(&rt, "automation/run-0-cloud-0").unwrap().starts_with(job));
    let closed = id_of(&rt);
    host.close_window(closed);
    drop(rt);
    assert!(host.window(closed).is_none(), "no window is left");
    world.engine.say(&session, "评审完成");
    world.engine.end_turn(&session);
    for _ in 0..3 {
        host.on_system_wake();
        host.flush_background();
    }
    assert!(matches!(runs_of(&host)[1].phase, RunPhase::Running { .. }), "its turn is over, its cloud task is not");
    world.platform.state().jobs.insert(job.to_owned(), json!("completed"));
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 1));
    let mut rt = window(&host, Surface::Automations);
    show_automation(&mut rt, "brief");
    assert_eq!(text_of(&rt, "automation/run-0-cloud-0-status"), succeeded);
    assert_eq!(world.platform.state().dispatched.len(), 1);

    // The engine takes the next one, its answer is lost, and the application ends, which ends the engine and the
    // turn. The next start finds that very run by its own id and says that it was not done; nothing is sent again.
    world.engine.state().lose_next_answer = true;
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the run", |rt| sent() == 3 && runs_of(host_of(rt)).len() == 3);
    let lost = runs_of(&host)[2].clone();
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let mut rt = window(&host, Surface::Automations);
    keep_going(&world, &host, "the end of the run", |host| runs_of(host)[2].phase.is_terminal());
    let runs = runs_of(&host);
    assert_eq!((runs.len(), sent()), (3, 3), "every run was sent once: {runs:?}");
    assert_eq!((&runs[2].run_id, &runs[2].staged), (&lost.run_id, &lost.staged));
    show_automation(&mut rt, "brief");
    assert_eq!(last_run(&rt), Some(said(&rt, Message::AutomationRunFailed)));
    let result = text_of(&rt, "automation/run-0-result");
    assert_eq!(result.as_deref(), Some("The engine ended halfway, so this run wasn’t finished"));
    world.nothing_left_this_computer();
}

/// REQ-024: a model reads a sentence no phrase fits, when the user asks for it. What the keywords of the account
/// stop goes to none, and the question is no conversation: its session is gone with the answer.
#[test]
fn the_automation_entry_has_a_model_read_what_no_phrase_fits() {
    let world = World::new("g8-automation-model");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_m");
    let sentence = feature_automation::TextInput::Sentence.key();
    let reads = |rt: &Runtime<WindowShell>, words: &str| {
        rt.elements().iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains(words)))
    };
    until(&mut rt, "the keywords", |rt| host_of(rt).moderate_text("合成词", None) != ModerationVerdict::Clear);
    go(&mut rt, Surface::Automations);
    fill(&mut rt, sentence, "饭点前把合成词发出去");
    until(&mut rt, "the engine every window starts", |_| world.engine.start_count() == 1);
    press(&mut rt, "automation/ask-model");
    let blocked = said(&rt, Message::AutomationModelBlocked);
    until(&mut rt, "the refusal", |rt| reads(rt, &blocked));
    assert!(world.engine.state().prompts.is_empty(), "it went to a model");
    assert_eq!(world.engine.start_count(), 1, "nor did an engine start for it");

    empty(&mut rt, sentence);
    fill(&mut rt, sentence, "饭点前检查部署");
    assert!(!reads(&rt, &blocked), "that was the sentence before");
    press(&mut rt, "automation/ask-model");
    until(&mut rt, "the question", |_| !world.engine.state().prompts.is_empty());
    let (session, _, asked) = world.engine.state().prompts[0].clone();
    assert!(asked.ends_with("饭点前检查部署"), "{asked}");
    let answer = r#"{"name":"检查部署","schedule":{"kind":"cron","expr":"30 11 * * 1-5"},"prompt":"检查部署是否正常"}"#;
    world.engine.say(&session, answer);
    world.engine.end_turn(&session);
    until(&mut rt, "the answer", |rt| {
        world.clock.advance_millis(100);
        reads(rt, "11:30")
    });
    until(&mut rt, "the end of its session", |_| !world.engine.state().chats.contains_key(&session));
    press(&mut rt, "automation/new-create");
    until(&mut rt, "the automation", |_| !host.automation_snapshot().unwrap().tasks.is_empty());
    let made = host.automation_snapshot().unwrap().tasks.remove(0);
    assert_eq!((made.name.as_str(), made.prompt.as_str()), ("检查部署", "检查部署是否正常"));
    assert_eq!(made.schedule, ScheduleSpec::cron("30 11 * * 1-5").unwrap());
    assert_eq!((world.engine.state().prompts.len(), runs_of(&host).len()), (1, 0));
}

// ── 7. settings, and what every page owes its user ──────────────────────────────────────────

/// AC-04, AC-05, AC-06, AC-15: two windows change neighbouring fields at the same moment and both
/// changes last; the engine keeps the last copy it could use of what the capability editor saves; and
/// the reset of all data ends every terminal and leaves a first run.
#[test]
fn the_settings_entry_keeps_every_windows_edit_and_a_reset_leaves_nothing_running() {
    let world = World::new("g8-settings");
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let composition = composed.composition.clone();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let (mut rt, mut other) = (window(&host, Surface::Settings), window(&host, Surface::Settings));
    let size = a11y_node(&other, "settings/font-size").unwrap();
    assert_eq!((size.role(), size.numeric_value()), (A11yRole::SpinButton, Some(14.0)));
    press(&mut rt, "settings/tab-appearance");

    // Both edit the same group while neither has seen the other's change.
    press_only(&mut rt, "settings/theme#1");
    type_font_size(&mut other, 17);
    press_only(&mut rt, "settings/tab-general");
    press_only(&mut rt, "settings/followup#1");
    for rt in [&mut rt, &mut other] {
        refresh(rt);
        assert_eq!(host.presented(id_of(rt)).unwrap().font_size, 17);
    }
    let saved = |host: &DesktopHost| {
        let ui = host.settings_snapshot().ui.unwrap().value;
        (ui.appearance.color_scheme, ui.appearance.font_size, ui.general.followup)
    };
    let expected = (ThemeChoice::Dark, 17, PromptDelivery::Steer);
    assert_eq!(saved(&host), expected);
    host.shutdown(PATIENCE);
    drop((rt, other, host));

    // A cold start shows them again.
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let (mut rt, mut other) = (window(&host, Surface::Settings), window(&host, Surface::Workspace));
    assert_eq!(saved(&host), expected);
    assert_eq!(value(&rt, "settings/font-size"), "17");

    // The capability document, typed on the page. No engine runs: the next one takes a copy as it starts, for the
    // conversations and the automation runs alike. One that runs follows it (`wave2_extensions_automation_cloud`).
    let kept = || {
        let path = composition.engine_config.last_good_path();
        std::fs::read_to_string(path).unwrap_or_default()
    };
    let project = || composition.project_engine_config().outcome;
    let server = |name: &str| {
        let servers = json!({ name: { "type": "remote", "url": format!("https://{name}.example.test") } });
        json!({ "mcp": { "servers": servers } }).to_string()
    };
    press(&mut rt, "settings/tab-tools");
    let write = |rt: &mut Runtime<WindowShell>, text: &str| {
        empty(rt, "settings/capability-text");
        type_text(rt, text);
        press(rt, "settings/capability-save");
        assert_eq!(host.job_error(id_of(rt)), None);
    };
    write(&mut rt, &server("docs"));
    assert_eq!(project(), ProjectionOutcome::Written);
    write(&mut rt, &server("search"));
    assert_eq!(project(), ProjectionOutcome::Written);
    let now = kept();
    assert!(now.contains("search.example.test") && !now.contains("docs.example.test"), "{now}");
    std::fs::write(composition.layout.path(LayoutKey::Config), "{ \"mcp\": ").unwrap();
    assert!(matches!(project(), ProjectionOutcome::KeptLastGood { .. }));
    assert!(kept().contains("search.example.test"), "it keeps the last one it could use");

    // Two windows have a terminal each. The reset runs behind the page, ends both, and every window
    // shows a first run.
    let second = terminal(&mut other);
    go(&mut rt, Surface::Workspace);
    let first = terminal(&mut rt);
    assert!(runs(first) && runs(second));
    ask_to_clear(&mut rt, ClearLevel::Data);
    press_only(&mut rt, "app/clear-dialog:confirm");
    until(&mut rt, "the reset", |rt| matches!(host_of(rt).clear_phase(), ClearPhase::Completed { .. }));
    assert!(!runs(first) && !runs(second), "no terminal is left");
    refresh(&mut other);
    assert_eq!(host.presented(id_of(&other)).unwrap().font_size, 14);
    assert!(!composition.layout.path(LayoutKey::Settings).exists());
    assert_eq!((host.job_error(id_of(&rt)), host.job_error(id_of(&other))), (None, None));
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// AC-05: Chinese goes in through the input method. What is being composed is shown and is not part of
/// the text; the choice is; a composition that is given up leaves nothing behind.
#[test]
fn chinese_is_composed_chosen_given_up_and_sent_as_it_was_written() {
    let world = World::new("g8-input-method");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_i");
    let composing = |rt: &Runtime<WindowShell>| match node(rt, COMPOSER) {
        Some(Node::Component(Component::ComposerSurface(field))) => field.preedit,
        other => panic!("{other:?}"),
    };
    press(&mut rt, COMPOSER);
    ime(&mut rt, Ime::Preedit("qing zheng li".into(), Some((13, 13)), Vec::new()));
    assert_eq!(composing(&rt).as_deref(), Some("qing zheng li"), "it is shown while it is composed");
    assert_eq!(host.draft(id_of(&rt)), "", "and is no text yet");
    assert_eq!(a11y_node(&rt, COMPOSER).unwrap().value().unwrap_or_default(), "");
    ime(&mut rt, Ime::Commit("请整理".into()));
    assert_eq!((composing(&rt), value(&rt, COMPOSER)), (None, "请整理".into()));

    // Given up: the composition goes, the text stays.
    ime(&mut rt, Ime::Preedit("ji yao".into(), Some((6, 6)), Vec::new()));
    ime(&mut rt, Ime::Preedit(String::new(), None, Vec::new()));
    assert_eq!((composing(&rt), value(&rt, COMPOSER)), (None, "请整理".into()));
    ime(&mut rt, Ime::Commit("纪要吧".into()));
    // One press of Backspace takes one whole character.
    key(&mut rt, Key::Backspace, Mods::NONE);
    assert_eq!(value(&rt, COMPOSER), "请整理纪要");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("请整理纪要") == 1);
    let session = world.engine.session_of("请整理纪要");
    world.engine.say(&session, "好的，马上开始");
    until(&mut rt, "the answer", |rt| shows(rt, "好的，马上开始") && shows(rt, "请整理纪要"));
    world.nothing_left_this_computer();
}

/// Goes to `surface` with the keyboard alone: Tab to what leads there, and the space bar.
fn go_by_keyboard(rt: &mut Runtime<WindowShell>, surface: Surface) {
    let mode = match surface {
        Surface::Workspace => Some(Surface::Conversation),
        Surface::Account => Some(Surface::Settings),
        _ => None,
    };
    for way in mode.into_iter().chain([surface]) {
        tab_to(rt, way.tab_key());
        type_text(rt, " ");
    }
}

/// AC-04, AC-05: every page is reached with the keyboard alone, in a light and in a dark system, and a
/// screen reader hears a role and a name for everything it can operate.
#[test]
fn every_page_is_operated_by_keyboard_and_named_for_a_screen_reader() {
    let world = World::new("g8-keyboard");
    let host = world.start();
    let mut drawn_as = Vec::new();
    for dark in [false, true] {
        let mut rt = host.open_window(Surface::Account).headless(VIEWPORT, Env::new(dark, 2.0));
        rt.frame(0.0);
        assert_eq!(host.presented(id_of(&rt)).unwrap().system_dark, dark);
        let mut pages = Vec::new();
        // The picker page has no entry: its command leads there.
        for surface in Surface::ALL.into_iter().filter(|surface| *surface != Surface::Models) {
            go_by_keyboard(&mut rt, surface);
            assert!(host.shows(id_of(&rt), surface), "Tab leads to it");
            let way = a11y_node(&rt, surface.tab_key()).unwrap();
            assert!(way.label().is_some_and(|label| !label.trim().is_empty()), "{surface:?} has no label");
            // What leads to a page says that it is shown; the toggle of the rail, that it is open.
            let is_shown = if surface == Surface::Workspace { way.is_expanded() } else { way.is_selected() };
            assert_eq!((way.role(), is_shown), (A11yRole::Button, Some(true)), "{surface:?}");
            assert_accessible(&rt);
            pages.push(rendered(&rt));
        }
        // A switch and a field of a page, by the keyboard.
        go(&mut rt, Surface::Settings);
        tab_to(&mut rt, "settings/font-size");
        let field = a11y_node(&rt, "settings/font-size").unwrap();
        assert_eq!((field.label(), field.numeric_value()), (Some("Font size"), Some(14.0)));
        assert_eq!(field.role(), A11yRole::SpinButton);
        press(&mut rt, "settings/tab-appearance");
        tab_to(&mut rt, "settings/theme#2");
        // It is saved for every window, so the last pick gives the next one the system's look back.
        for (arrow, scheme) in [(Key::Down, ThemeChoice::Light), (Key::Up, ThemeChoice::System)] {
            key(&mut rt, arrow, Mods::NONE);
            key(&mut rt, Key::Enter, Mods::NONE);
            host.flush_background();
            refresh(&mut rt);
            assert_eq!(host.presented(id_of(&rt)).unwrap().theme.choice, scheme);
        }
        host.close_window(id_of(&rt));
        drawn_as.push(pages);
    }
    assert_eq!(drawn_as[0], drawn_as[1], "the theme changes colours, not what is there");
}

/// AC-06: two windows of one application share the account and nothing else: page, draft, folder and
/// what they opened are their own, and closing one takes nothing from the other.
#[test]
fn two_windows_share_the_account_and_keep_everything_else_apart() {
    let world = World::new("g8-windows");
    let host = world.start();
    let mut rt = host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0));
    let mut other = host.open_window(Surface::Models).headless(VIEWPORT, Env::new(true, 2.0));
    for rt in [&mut rt, &mut other] {
        rt.frame(0.0);
        refresh(rt);
    }
    ready_to_chat(&world, &mut rt, "acct_w");
    go(&mut other, Surface::Account);
    assert_eq!(balance(&other), yuan(100_000), "one sign-in serves both");
    go(&mut other, Surface::Conversation);
    fill(&mut rt, COMPOSER, "from the first");
    fill(&mut other, COMPOSER, "from the second");
    assert_eq!([value(&rt, COMPOSER), value(&other, COMPOSER)], ["from the first", "from the second"]);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("from the first") == 1);
    refresh(&mut other);
    assert_eq!(value(&other, COMPOSER), "from the second", "a send takes only its own draft");
    assert!(node(&other, "conversation/stop").is_none(), "nor does the other window stand in that chat");
    let session = world.engine.session_of("from the first");
    host.close_window(id_of(&rt));
    drop(rt);
    refresh(&mut other);
    assert_eq!(value(&other, COMPOSER), "from the second");
    // It chose no model, and the platform took back the one new chats run on: the chat says so instead of
    // doing nothing.
    world.platform.state().models.retain(|model| model != "deepseek-v4-flash");
    go(&mut other, Surface::Account);
    go(&mut other, Surface::Conversation);
    press(&mut other, "conversation/send");
    assert!(element(&other, WINDOW_ERROR_KEY).is_some());
    assert_eq!(world.engine.prompts_of("from the second"), 0);
    go(&mut other, Surface::Models);
    press(&mut other, "models/picker");
    choose(&mut other, "models/picker-option-platform", "DeepSeek V4 Pro");
    go(&mut other, Surface::Conversation);
    assert!(element(&other, WINDOW_ERROR_KEY).is_none());
    press(&mut other, "conversation/send");
    until(&mut other, "its own turn", |_| world.engine.prompts_of("from the second") == 1);
    assert_ne!(world.engine.session_of("from the second"), session, "it is another chat");
    world.nothing_left_this_computer();
}

/// AC-01, AC-13, AC-14: what goes wrong outside is said in the window that asked, nothing the user
/// made is lost, and the same press works once the cause is gone.
#[test]
fn every_failure_is_said_in_its_window_and_the_next_press_can_succeed() {
    let world = World::new("g8-faults");
    publish_catalog(&world.platform);
    world.platform.state().offline = true;
    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    let other = window(&host, Surface::Customization);
    let alert = |rt: &Runtime<WindowShell>| element(rt, WINDOW_ERROR_KEY).is_some();

    // The page has what the app came with, and does not complain of its own refresh.
    show_catalog(&mut rt);
    until(&mut rt, "the page's own refresh", |rt| host_of(rt).pending_background_jobs() == 0);
    assert!(!alert(&rt), "nobody asked for anything yet");
    let install = install_key(&rt, "Audio and video");
    press(&mut rt, &install);
    assert!(alert(&rt) && host.job_error(id_of(&rt)).is_some(), "no package could be had");
    assert_eq!(host.job_error(id_of(&other)), None, "the window that did not ask hears nothing");
    world.platform.state().offline = false;
    press(&mut rt, &install);
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert!(!alert(&rt) && !offered(&rt).iter().any(|name| name == "Audio and video"), "it is installed");
    world.platform.state().offline = true;
    press(&mut rt, "customization/refresh");
    assert!(alert(&rt), "nor could it be looked for what is new");
    world.platform.state().offline = false;
    press(&mut rt, "customization/refresh");
    assert_eq!((host.job_error(id_of(&rt)), alert(&rt)), (None, false));

    // The engine does not come up. The prompt stays typed, and goes out once with the next press.
    ready_to_chat(&world, &mut rt, "acct_f");
    world.engine.crash();
    world.engine.state().broken = true;
    fill(&mut rt, COMPOSER, "try this");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the failure", alert);
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts_of("try this")), ("try this", 0));
    world.engine.state().broken = false;
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("try this") == 1);
    refresh(&mut rt);
    assert_eq!((value(&rt, COMPOSER), alert(&rt)), (String::new(), false));
    world.nothing_left_this_computer();
}

// ── the engine's own process ────────────────────────────────────────────────────────────────

/// A plugin that asks for the installed items of one kind gets those only. The question goes through
/// the pipe of a real engine process, whose envelope has a `kind` of its own.
#[test]
fn an_engine_process_that_asks_for_one_kind_of_item_gets_no_other() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let node = std::env::split_paths(&path).map(|folder| folder.join("node")).find(|file| file.is_file());
    let node = node.expect("the live test needs `node` on PATH");
    let world = World::new("g8-kinds");
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let guard = host_code("guard");
    let ask = |id: u32, kind: &str| json!({ "type": "codepuppy.hub.status.request", "id": id, "directory": folder, "kind": kind });
    let questions = json!([ask(1, "opencode-plugin"), ask(2, "mcp")]);

    // The server that speaks the engine's protocol, which asks before it says that it is ready.
    let script = include_str!("../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
    let ready = r#"port.postMessage({ type: "ready", prewarmOutcome: "ready", prewarmMs: 1 })"#;
    assert_eq!(script.matches(ready).count(), 1);
    let asks = format!(
        r#"const asked = {questions}
        const answers = Promise.withResolvers()
        waiting.push({{ left: asked.length, received: [], answers }})
        asked.forEach((message) => port.postMessage(message))
        answers.promise.then(({{ received }}) => {{
          received.forEach((reply) => console.log("told", JSON.stringify(reply)))
          {ready}
        }})"#
    );
    let entry = folder.join("engine.mjs");
    std::fs::write(&entry, script.replace(ready, &asks)).unwrap();
    std::fs::create_dir_all(folder.join("ext")).unwrap();
    std::fs::write(folder.join("ext/server.js"), "").unwrap();
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(node),
        entry: entry.clone(),
        fence_addon: entry,
        ext_plugin: Some(folder.join("ext")),
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = world.root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&world.root.layout(), &roots, config, instance.ownership()).unwrap());
    let host = world.compose_on(activator.clone(), instance).desktop_host(world.config(Some(world.directory())));
    // The engine that is warmed up for the first window has it.
    install_plugin(&world, &host, &guard);
    let mut rt = window(&host, Surface::Models);
    until(&mut rt, "the engine", |_| activator.process(EnginePurpose::Interactive).is_some());
    let told = || -> Vec<Value> {
        let output = activator.process(EnginePurpose::Interactive).unwrap().output();
        let replies = output.iter().filter_map(|line| line.strip_prefix("told "));
        replies.map(|reply| serde_json::from_str(reply).unwrap()).collect()
    };
    until(&mut rt, "both answers", |_| told().len() == 2);
    let told = told();
    let items = |id: u32| told.iter().find(|reply| reply["id"] == id).unwrap()["items"].as_array().unwrap().clone();
    let plugins: Vec<Value> = items(1).iter().map(|item| item["packageId"].clone()).collect();
    assert_eq!(plugins, [guard["id"].clone()]);
    assert_eq!(items(2), Vec::<Value>::new(), "the installed package is no connector");
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
}
