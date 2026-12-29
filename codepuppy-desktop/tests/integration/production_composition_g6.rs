//! G6 (C4, ADR-060#boundaries, ADR-059#runtime, AC-04, AC-15, AC-18..AC-20, HC-04, HC-05): the
//! Production composition reaches a real provider for each of the ten capabilities of
//! `capability-wiring.json`, and only when something uses it. Each capability is used the way the
//! user or the schedule uses it, through the one entry the application starts with, and counts as
//! acquired when its effect is seen outside the host: a file in the data root, a request on the
//! wire, a page in the browser, a call at the engine. The same journeys over defective compositions
//! fail and name the capability, so a stand-in cannot pass for a provider.
//!
//! `scripts/native-architecture/g6.ts` checks the same wiring in the source.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use codepuppy_account::{
    Command as AccountCommand, DiscoveredEndpoints, Edition, EnvironmentTier, KeyMark, KeySource,
    ProcessEndpointOverrides, ServiceAt,
};
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec, TurnOutcome};
use codepuppy_cloud::{CloudFailure, CloudToolCall, DispatchOutcome, FirstPartyCloudTool};

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, AutomationId, CanonicalDirectory, EngineGeneration, EnginePurpose, InstallScope,
    McpAppViewId, PackageId, PreviewResourceRef, ProjectId, SessionId, WebSurfaceProfile, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId};
use codepuppy_contracts::ports::{ClockPort, SequentialIdMint};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, Redacted, ResourceLease, Sha256Digest};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, RuntimeState, StartupPhase};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::application::approval_desk::EgressDesk;
use codepuppy_desktop::application::extensions_host::CustomizationError;
use codepuppy_desktop::application::{AskingEngine, SidecarAnswers};
use codepuppy_desktop::composition::egress::{EgressListener, NotListening, WayOut};
use codepuppy_desktop::composition::engine::{EngineActivatorPort, EngineDemand, EngineStart};
use codepuppy_desktop::composition::local::LexicalWorkspaces;
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::composition::production::{Wired, production_ports};
use codepuppy_desktop::composition::{CompositionError, DenyPreviews};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::runtime::{ResourceKind, RuntimeDiagnostics};
use codepuppy_desktop::{
    AccountEpochSink, AccountGateway, CompositionProfile, DesktopHost, GatewayError, HostEnvironment, HostError,
    HostSeams, LinkOutcome, ProductionPorts, Surface, UnavailableAccountGateway, WindowShell, compose_for_profile,
    compose_with_sealer, production_host,
};
use codepuppy_engine::sidecar_wire::{CloudCallContext, CloudCallRequest, CloudCallTool, JsonDocument};
use codepuppy_engine::{
    ClientTimeouts, ConnectionPhase, EngineEndpoint, EngineHttpClient, HandshakeError, HostReply, ManagedEngineSpec,
    ManagedLimits, ManagedNodeRuntime, SidecarInbound,
};
use codepuppy_extensions::conversion::local::{LocalFile, convert};
use codepuppy_extensions::standing::PackageRuntimeState;
use codepuppy_models::custom_providers::CustomProviderEdit;
use codepuppy_platform::proxy::{DialFailure, DialScope, EgressDialer};
use codepuppy_platform::web_surface::{
    BackendOperation, EpochWipeReport, McpAppBinding, OffscreenCaptureSpec, SurfaceBounds, SurfacePlacement,
    SurfaceSpec, WalletOwner, preview_document_url,
};
use codepuppy_platform::{
    EgressProxyHost, EgressTarget, HostTarget, HttpResponse, ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend,
    PreviewDocumentSource, ProxyFence, PtySessionSpec, PtySize, WebSurfaceError, WebSurfaceHandle, directory_identity,
    host_target,
};
use codepuppy_preview::{
    CancellationToken, PageMeasure, PagePort, PageSize, PageTrouble, Picture, PictureJob, PreviewBody,
    PreviewRequestId, PreviewStatus, SealedPage, UnseenPage, decode_picture,
};
use codepuppy_session::timeline::{EventSeq, ExecutionStatus, HistoryExecution, HistorySnapshot};
use codepuppy_settings::runtimes::{self, RuntimeId};
use codepuppy_storage::{CredentialSealer, UnavailableSealer};
use codepuppy_ui::host::{Key, Mods, Runtime};
use codepuppy_workspace::{ClearLevel, ClearPhase, WorkspaceFsPorts};
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction};
use feature_customization::{FeatureAction as CustomizationAction, ItemRef};
use feature_models::FeatureAction as ModelsAction;
use feature_settings::FeatureAction as SettingsAction;
use feature_workspace::FeatureAction as WorkspaceAction;
use fixtures::endpoint;
use packages::{PLUGIN_ENTRY, definition, host_code, install, pid, prefixed, repo};
use production::*;
use serde_json::{Value, json};
use support::*;

const WIRING: &str = include_str!("../../../scripts/native-architecture/baseline/capability-wiring.json");
const SUBJECT: &str = "acct_g6";

/// The carrier Production wires.
type ProductionCarrier = ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>;

// ── one capability, used the way it is used ─────────────────────────────────────────────────

/// What a journey needs of the world, and what is wrong with the composition it runs on.
#[derive(Clone, Copy, Default)]
struct Setup {
    /// Changes the data root before the host is composed.
    root: Option<fn(&TempRoot)>,
    /// Replaces something in the composed Production environment.
    environment: Option<fn(&mut HostEnvironment)>,
}

struct Run {
    root: TempRoot,
    outside: Outside,
    host: DesktopHost,
    window: WindowId,
    rt: RefCell<Runtime<WindowShell>>,
}

/// The answer of a journey: `Err` says what the capability did not do.
type Acquired = Result<(), String>;

fn ensure(holds: bool, what: impl Into<String>) -> Acquired {
    if holds { Ok(()) } else { Err(what.into()) }
}

fn failed<E: std::fmt::Debug>(what: &str) -> impl Fn(E) -> String + '_ {
    move |error| format!("{what}: {error:?}")
}

impl Run {
    /// The Production host with the defects of `setup`, its first window drawn and L2 restored.
    fn new(setup: Setup) -> Run {
        let root = TempRoot::new("g6", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        outside.engine.registers(&[(BYOK, "deepseek-chat")]);
        if let Some(prepare) = setup.root {
            prepare(&root);
        }
        let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
        if let Some(change) = setup.environment {
            change(&mut composed.environment);
        }
        let host = composed.desktop_host(outside.config());
        let (window, rt) = open_drawn(&host, Surface::Models);
        after_the_warm_up(&host, &outside);
        Run { root, outside, host, window, rt: RefCell::new(rt) }
    }

    fn at(&self, key: LayoutKey) -> PathBuf {
        self.root.compose().layout.path(key).to_path_buf()
    }

    /// The host of the next start, over what is on disk now. This one still runs and has its data root to
    /// itself, so it is a copy that is started on.
    fn next_start(&self) -> (TempRoot, DesktopHost) {
        let disk = TempRoot::new("g6-next", BuildChannel::Dev);
        copy_folder(&self.root.path, &disk.path);
        let next = self.outside.start(&disk);
        (disk, next)
    }

    /// Draws the window again, as it is after a change.
    fn redraw(&self) {
        let mut rt = self.rt.borrow_mut();
        rt.invalidate();
        rt.frame(0.0);
    }

    /// `what` did not happen, with what the window says about it.
    fn not(&self, what: &str) -> String {
        format!("{what}: {:?}", self.host.job_error(self.window))
    }

    /// Whether the engine was started once after the one that was warmed up, for the user's own action, by the
    /// request that waited for it, and not before.
    fn engine_started_for(&self, purpose: EnginePurpose, subject: &str) -> Acquired {
        let starts: Vec<EngineStart> = self.outside.engine.started();
        ensure(starts.len() == 1 && starts[0].purpose == purpose, format!("engine starts: {starts:?}"))?;
        let diagnostics = self.host.runtime_diagnostics();
        let entries = diagnostics.activations();
        let engines: Vec<_> = entries.iter().filter(|entry| entry.kind == Some(ResourceKind::Engine)).collect();
        let [warmed_up, entry] = engines.as_slice() else {
            return Err(format!("the engine's start was not recorded: {engines:?}"));
        };
        ensure(warmed_up.record.reason == ActivationReason::Prewarm, format!("somebody asked before: {warmed_up:?}"))?;
        ensure(entry.record.subject.as_str() == subject, format!("started for {}", entry.record.subject.as_str()))?;
        ensure(diagnostics.unintended_activations() == 0, "it started although nobody asked")?;
        let spans = diagnostics.spans_of(&entry.record.trigger_id);
        ensure(
            spans.iter().any(|span| span.cache_hit == Some(false) && span.error_code.is_none()),
            format!("no receipt of the request that started it: {spans:?}"),
        )
    }

    fn send(&self, text: &str) {
        save_own_key(&self.host, "sk-own");
        let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        self.host.models_action(self.window, ModelsAction::Select(model)).unwrap();
        press_send(&self.host, self.window, text);
        self.host.flush_background();
    }
}

/// Saves the user's own key of the provider whose models the engine of these tests registers: without one
/// nothing is sent to it.
fn save_own_key(host: &DesktopHost, key: &str) {
    let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new(key.to_owned()));
    let account = host.account_service().unwrap();
    // Off the thread that draws, as the page saves it.
    let save = move || account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap();
    std::thread::spawn(save).join().unwrap();
    host.account_changed();
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

fn settings_save(run: &Run) -> Acquired {
    let action = SettingsAction::SetFontSize(17);
    run.host.settings_action(run.window, action).map_err(failed("the font size was refused"))?;
    run.host.flush_settings();
    let saved = std::fs::read(run.at(LayoutKey::Settings)).map_err(failed("no settings file"))?;
    ensure(String::from_utf8_lossy(&saved).contains("17"), "the settings file does not hold the font size")?;
    let (_disk, next) = run.next_start();
    ensure(next.settings_snapshot() == run.host.settings_snapshot(), "the next start does not know it")
}

fn account_sign_in(run: &Run) -> Acquired {
    let (host, outside) = (&run.host, &run.outside);
    let before = outside.browser.opened().len();
    let press = AccountAction::SignIn(AccountEditionChoice::Intl);
    host.account_action(run.window, press).map_err(failed("the press was refused"))?;
    host.flush_background();
    ensure(outside.browser.opened().len() > before, run.not("no authorize page was opened"))?;
    let opened = outside.browser.opened().pop().unwrap_or_default();
    ensure(
        opened.contains("code_challenge=") && opened.contains("code_challenge_method=S256"),
        format!("no PKCE challenge in {opened}"),
    )?;
    outside.http.answer(200, &token_response(SUBJECT));
    host.ingest_deep_link(&callback_link(outside, "code-g6")).map_err(failed("the callback was refused"))?;
    host.flush_background();
    ensure(published_account(host).as_deref() == Some(SUBJECT), run.not("nobody is signed in"))?;
    // The credentials are kept, and only sealed.
    let folder = run.at(LayoutKey::Credentials);
    let stored: Vec<Vec<u8>> = files_below(&folder);
    ensure(!stored.is_empty(), "no credentials were stored")?;
    let plain = |bytes: &Vec<u8>| String::from_utf8_lossy(bytes).contains("test-refresh");
    ensure(!stored.iter().any(plain), "a credential was stored unsealed")?;
    ensure(outside.keys.asked() > 0, "the key store was never asked")
}

fn files_below(folder: &std::path::Path) -> Vec<Vec<u8>> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    entries
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() { files_below(&path) } else { vec![std::fs::read(path).unwrap()] }
        })
        .collect()
}

fn models_custom(run: &Run) -> Acquired {
    let add = CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"));
    run.host.edit_custom_providers(add).map_err(failed("the endpoint was refused"))?;
    let document = run.root.compose().custom_providers.path().to_path_buf();
    let saved = std::fs::read_to_string(document).map_err(failed("no endpoint document"))?;
    ensure(saved.contains("https://api.acme.test/v1"), "the endpoint document does not hold it")?;
    // What the engine registers reaches the picker once it runs.
    run.outside.engine.registers(&[(BYOK, "deepseek-chat"), ("acme", "m1")]);
    run.send("use the engine");
    match run.host.models_snapshot().engine.facts {
        EngineModelFacts::Ready(models) if models.contains(&model_ref("acme", "m1")) => Ok(()),
        facts => Err(format!("the engine's registrations did not arrive: {facts:?}")),
    }
}

fn conversation_send(run: &Run) -> Acquired {
    ensure(run.outside.engine.start_count() == 0, "the engine ran before anyone needed it")?;
    run.send("hello");
    ensure(run.outside.engine.prompts.submitted().len() == 1, "the engine received no prompt")?;
    ensure(run.host.draft(run.window).is_empty(), "an admitted prompt is still a draft")?;
    run.engine_started_for(EnginePurpose::Interactive, "conversation.send")
}

fn conversation_approval(run: &Run) -> Acquired {
    use codepuppy_contracts::primitives::EpochFence;
    use codepuppy_desktop::Place;
    use codepuppy_engine::{EngineApproval, EngineLiveNotification};
    use codepuppy_ui::components::ApprovalTarget;

    let host = &run.host;
    ensure(run.outside.engine.start_count() == 0, "the engine ran before anyone needed it")?;
    let session = SessionId::new("ses_g6").unwrap();
    // Opening the chat starts the interactive engine, and the approval request comes from that running engine.
    let history = HistorySnapshot {
        generation: EngineGeneration::new(2),
        seq: EventSeq::new(1),
        messages: Vec::new(),
        execution: HistoryExecution::Running { turn_id: None },
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    run.outside.engine.live.histories.lock().unwrap().insert(session.clone(), history);
    host.open_chat_session(run.window, Some(session.clone())).map_err(failed("no chat"))?;
    host.flush_background();
    let start = run.outside.engine.started().into_iter().next().ok_or("no engine started for the chat")?;
    let directory = host.chat(run.window).ok_or("no chat")?.directory;
    let request = ApprovalRequestId::new("apr_g6").unwrap();
    run.outside.engine.live.report(EngineLiveNotification::ApprovalAsked(EngineApproval {
        request: request.clone(),
        session,
        fence: EpochFence {
            account_epoch: start.account_epoch,
            engine_generation: start.generation,
            workspace_id: None,
        },
        directory: Ok(directory),
        action: String::from("shell"),
        resources: vec![String::from("cargo test")],
        save: vec![String::from("cargo test")],
        source: None,
        metadata: json!({}),
        message: None,
    }));
    poll_until(host, "the engine's approval card", |host| !host.pending_approvals().is_empty());
    host.flush_background();
    // The user sees and answers the card the window shows.
    run.redraw();
    let shown = host.place(run.window, Place::Approval).and_then(|node| {
        node.component::<ApprovalTarget>("conversation/approval:target").and_then(|asked| asked.target.clone())
    });
    ensure(shown.as_deref() == Some("cargo test"), format!("the card was not shown: {shown:?}"))?;
    let decided = host.answer_approval(run.window, ApprovalAnswer::AllowAlways);
    decided.map_err(failed("the decision failed"))?.ok_or("nothing was decided")?;
    ensure(*run.outside.engine.approvals.0.lock().unwrap() == [(request, true)], "the engine received no reply")?;
    let policy = files_below(&run.root.path).iter().any(|bytes| {
        let text = String::from_utf8_lossy(bytes);
        text.contains("cargo test") && text.contains("allow")
    });
    ensure(policy, "the rule was not saved")?;
    run.engine_started_for(EnginePurpose::Interactive, "conversation.open")
}

fn workspace_files(run: &Run) -> Acquired {
    let real = run.outside.config().workspace.unwrap();
    let missing = CanonicalDirectory::new(format!("{}/never-created", real.as_str())).unwrap();
    let link = |directory: &CanonicalDirectory| -> Result<CanonicalDirectory, String> {
        let link = format!("codepuppy://chat?directory={}", directory.as_str().replace('/', "%2F"));
        let taken = run.host.ingest_deep_link(&link).map_err(failed("the link was refused"))?;
        ensure(taken == LinkOutcome::Opening(run.window), format!("the folder was not looked up: {taken:?}"))?;
        poll_until(&run.host, "the link", |host| host.pending_background_jobs() == 0);
        Ok(run.host.chat(run.window).ok_or("no chat")?.directory)
    };
    ensure(run.host.chat(run.window).ok_or("no chat")?.directory == real, "the folder is not attached")?;
    #[cfg(unix)]
    {
        // Another way to the same folder is the same workspace.
        let way = run.root.path.join("way-in");
        std::os::unix::fs::symlink(real.as_str(), &way).map_err(failed("no link"))?;
        let way = CanonicalDirectory::new(way.to_string_lossy().into_owned()).unwrap();
        ensure(link(&way)? == real, "a linked folder became a workspace of its own")?;
        ensure(run.host.workspaces_snapshot().open.len() == 1, "one folder, one workspace")?;
    }
    ensure(link(&missing)? == real, "a folder that does not exist was attached")?;
    let said = run.host.job_error(run.window);
    ensure(matches!(said, Some(HostError::Workspace(_))), format!("the window does not say so: {said:?}"))
}

fn workspace_preview(run: &Run) -> Acquired {
    let chat = run.host.chat(run.window).ok_or("no chat")?;
    let folder = PathBuf::from(chat.directory.as_str());
    std::fs::write(folder.join("report.txt"), "inside").unwrap();
    std::fs::write(run.root.path.join("secret.txt"), "outside").unwrap();
    let show = |path: &str| -> PreviewStatus {
        let resource =
            PreviewResourceRef::WorkspaceFile { workspace_id: chat.workspace.clone(), relative_path: path.into() };
        run.host.open_preview(run.window, resource).ok();
        run.host.flush_background();
        run.host.preview_pane(run.window).map(|pane| pane.status).unwrap_or_default()
    };
    let shown = |status: &PreviewStatus| match status {
        PreviewStatus::Ready(ready) => match &ready.body {
            PreviewBody::Text { text, .. } => Some(text.to_string()),
            _ => None,
        },
        _ => None,
    };
    let inside = show("report.txt");
    ensure(shown(&inside).as_deref() == Some("inside"), format!("the file is not shown: {inside:?}"))?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(run.root.path.join("secret.txt"), folder.join("escape.txt")).unwrap();
        let escaped = show("escape.txt");
        ensure(shown(&escaped).is_none(), "a link out of the workspace was read")?;
    }
    let above = show("../secret.txt");
    ensure(shown(&above).as_deref() != Some("outside"), "a path out of the workspace was read")
}

fn customization_install(run: &Run) -> Acquired {
    ensure(!run.at(LayoutKey::PackagesDb).is_file(), "a start created the ledger")?;
    let kit = definition("kit");
    run.host.install_package(&install(&kit, false, false)).map_err(failed("the install failed"))?;
    ensure(run.at(LayoutKey::PackagesDb).is_file(), "there is no ledger file")?;
    let (_disk, next) = run.next_start();
    let (_, _rt) = open_drawn(&next, Surface::Customization);
    poll_until(&next, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    ensure(next.package_state(&pid("acme:kit"), &InstallScope::Global).is_some(), "the next start does not know it")
}

fn automation_run(run: &Run) -> Acquired {
    save_own_key(&run.host, "sk-own");
    let id = AutomationId::new("brief").unwrap();
    let task = AutomationTask {
        id: id.clone(),
        name: String::from("brief"),
        prompt: String::from("brief me"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: run.outside.clock.now_utc(),
        next_due: None,
    };
    run.host.upsert_automation(task).map_err(failed("the automation was not saved"))?;
    let running = || {
        let runs = run.host.automation_snapshot().map(|snapshot| snapshot.runs).unwrap_or_default();
        runs.iter().find(|one| matches!(one.phase, RunPhase::Running { .. })).map(|one| one.run_id.clone())
    };
    // The schedule is due.
    run.outside.clock.advance_millis(3_600_000);
    let due = run.host.tick_automations().map_err(failed("the due slot did not start"))?;
    let scheduled = running().ok_or_else(|| run.not("the due slot does not run"))?;
    ensure(due == 1, format!("{due} slots started"))?;
    let starts = run.outside.engine.start_count();
    ensure(starts == 1, format!("{starts} engines started for one run"))?;
    let separate = run.host.runtime_diagnostics().separate_activations();
    ensure(separate.get(&ActivationReason::ScheduledTask) == Some(&1), format!("started for {separate:?}"))?;
    // A minute later the user runs it again by hand, on the same engine.
    run.outside.clock.advance_millis(60_000);
    run.host.settle_automation(&scheduled, TurnOutcome::Cancelled).map_err(failed("the run did not end"))?;
    run.host.automation_action(run.window, AutomationAction::RunNow(id)).map_err(failed("the press was refused"))?;
    run.host.flush_background();
    ensure(running().is_some_and(|by_hand| by_hand != scheduled), run.not("nothing runs by hand"))?;
    ensure(run.outside.engine.start_count() == 1, "a second engine started")
}

fn automation_cloud(run: &Run) -> Acquired {
    account_sign_in(run)?;
    // The gateway's answer to a queued job, as the transport's own contract test records it.
    run.outside.http.answer(202, &json!({ "schema_version": 1, "job_id": "job_1", "status": "queued" }));
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let outcome = run.host.cloud_dispatch(&call).map_err(failed("the dispatch failed"))?;
    ensure(matches!(outcome, DispatchOutcome::Accepted { .. }), format!("not accepted: {outcome:?}"))?;
    let sent = run.outside.http.sent();
    let last = sent.last().ok_or("nothing was sent")?;
    ensure(
        (last.verb, last.bearer) == ("POST", true) && last.url.ends_with("/v1/cloud/jobs"),
        format!("sent something else: {last:?}"),
    )
}

type Journey = fn(&Run) -> Acquired;

/// Takes something out of a set of ports, or puts something else in.
type Defect = fn(&mut ProductionPorts);

const JOURNEYS: [(&str, Journey); 10] = [
    ("account.sign-in", account_sign_in),
    ("models.custom", models_custom),
    ("conversation.send", conversation_send),
    ("conversation.approval", conversation_approval),
    ("workspace.files", workspace_files),
    ("workspace.preview", workspace_preview),
    ("customization.install", customization_install),
    ("automation.run", automation_run),
    ("automation.cloud", automation_cloud),
    ("settings.save", settings_save),
];

/// Uses every capability on its own Production host with the defects of `setup`; the ones that did
/// not reach a provider, each with why.
fn unacquired(setup: Setup) -> Vec<(&'static str, String)> {
    JOURNEYS
        .into_iter()
        .filter_map(|(capability, journey)| journey(&Run::new(setup)).err().map(|why| (capability, why)))
        .collect()
}

#[test]
fn every_capability_reaches_its_real_provider_through_production() {
    let wiring: Value = serde_json::from_str(WIRING).unwrap();
    let listed: Vec<&str> =
        wiring["capabilities"].as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(JOURNEYS.map(|(capability, _)| capability).to_vec(), listed, "every capability has a journey");
    assert_eq!(unacquired(Setup::default()), []);
}

#[test]
fn a_defective_composition_is_named_by_the_capability_it_cannot_serve() {
    let environment = |change: fn(&mut HostEnvironment)| Setup { environment: Some(change), ..Setup::default() };
    // The ledger's file cannot be opened: the same as a composition without `PackagesDb`.
    let no_ledger = Setup {
        root: Some(|root| std::fs::create_dir_all(root.compose().layout.path(LayoutKey::PackagesDb)).unwrap()),
        ..Setup::default()
    };
    let defects: [(&str, Setup, &[&str]); 10] = [
        (
            "UnavailableAccountGateway",
            environment(|environment| environment.gateway = Arc::new(UnavailableAccountGateway)),
            // A cloud run is paid by the account that is signed in.
            &["account.sign-in", "automation.cloud"],
        ),
        (
            "no RegistrationSource",
            environment(|environment| environment.registration = None),
            // Nobody hears which models the engine has, so neither a chat nor an unattended run (Ruling A5) goes out.
            &["models.custom", "conversation.send", "automation.run"],
        ),
        (
            "no engine activator",
            environment(|environment| {
                environment.engine = None;
                environment.prompts = None;
                environment.approvals = None;
                environment.automation_engine = None;
            }),
            &["models.custom", "conversation.send", "conversation.approval", "automation.run"],
        ),
        ("no ApprovalReplyPort", environment(|environment| environment.approvals = None), &["conversation.approval"]),
        (
            "LexicalWorkspaces",
            environment(|environment| environment.workspace_fs = Some(Arc::new(LexicalWorkspaces))),
            &["workspace.files"],
        ),
        (
            "DenyPreviews",
            environment(|environment| environment.preview_authority = Some(Arc::new(DenyPreviews))),
            &["workspace.preview"],
        ),
        ("no PackagesDb", no_ledger, &["customization.install"]),
        (
            "no AutomationEnginePort",
            environment(|environment| environment.automation_engine = None),
            &["automation.run"],
        ),
        ("no CloudTransportPort", environment(|environment| environment.cloud_transport = None), &["automation.cloud"]),
        (
            "settings in memory",
            environment(|environment| environment.settings = Some(Box::new(MemorySettings::default()))),
            &["settings.save"],
        ),
    ];
    for (defect, setup, expected) in defects {
        let refused = unacquired(setup);
        let named: Vec<&str> = refused.iter().map(|(capability, _)| *capability).collect();
        assert_eq!(named, expected, "{defect}: {refused:?}");
    }
}

// ── the composition refuses a defective set itself ──────────────────────────────────────────

/// What Production wires at `root`, before a host is built over it.
fn production_ports_of(root: &TempRoot, outside: &Outside) -> ProductionPorts {
    let sealer = Arc::new(codepuppy_platform::PlatformCredentialSealer::new(
        outside.keys.clone(),
        codepuppy_platform::KeyStoreLabel::new("g6", "dev").unwrap(),
        Arc::new(fixtures::CountingSecrets::default()),
    ));
    let roots = codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot;
    let composition =
        compose_with_sealer(&root.layout(), &roots, sealer.clone()).unwrap().with_package_sealer(sealer.clone());
    let sealer = Some(Wired::<dyn CredentialSealer>::of(sealer));
    let diagnostics = Arc::new(RuntimeDiagnostics::default());
    production_ports(&composition, BuildChannel::Dev, sealer, outside.seams(), diagnostics)
}

fn app_binding() -> McpAppBinding {
    McpAppBinding {
        view: McpAppViewId::new("view-1").unwrap(),
        origin_id: "a1".to_owned(),
        proxy_port: 47011,
        proxy_token: Redacted::new("0123456789abcdef".repeat(4)),
        connect_origins: vec!["https://api.example.com".to_owned()],
        resource_origins: Vec::new(),
        document: Arc::from(*b"<p>app"),
        proxy: None,
    }
}

#[test]
fn production_refuses_a_port_without_its_adapter_by_capability() {
    let root = TempRoot::new("g6-verify", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let ports = || production_ports_of(&root, &outside);
    assert!(HostEnvironment::production(ports()).is_ok());

    let missing: [(&str, &str, Defect); 11] = [
        ("account.sign-in", "AccountGateway", |ports| ports.account_gateway = None),
        ("account.sign-in", "CredentialSealer", |ports| ports.credential_sealer = None),
        ("models.custom", "RegistrationSource", |ports| ports.registration = None),
        ("conversation.send", "PromptTransportPort", |ports| ports.prompts = None),
        ("conversation.send", "EngineControlPort", |ports| ports.engine_control = None),
        ("conversation.send", "EngineActivatorPort", |ports| ports.engine = None),
        ("conversation.approval", "ApprovalReplyPort", |ports| ports.approvals = None),
        ("workspace.files", "WorkspaceFsPorts", |ports| ports.workspace_fs = None),
        ("workspace.preview", "PreviewReadPort", |ports| ports.preview_reader = None),
        ("automation.run", "AutomationEnginePort", |ports| ports.automation_engine = None),
        ("automation.cloud", "CloudTransportPort", |ports| ports.cloud_transport = None),
    ];
    for (capability, port, remove) in missing {
        let mut ports = ports();
        remove(&mut ports);
        match HostEnvironment::production(ports).err() {
            Some(CompositionError::MissingProvider { capability: named, port: at }) => {
                assert_eq!((named, at), (capability, port));
            }
            other => panic!("{capability} without {port}: {other:?}"),
        }
    }

    let stand_ins: [(&str, &str, Defect); 3] = [
        ("account.sign-in", "UnavailableAccountGateway", |ports| {
            ports.account_gateway = Some(Wired::<dyn AccountGateway>::of(Arc::new(UnavailableAccountGateway)));
        }),
        ("account.sign-in", "UnavailableSealer", |ports| {
            ports.credential_sealer = Some(Wired::<dyn CredentialSealer>::of(Arc::new(UnavailableSealer)));
        }),
        ("workspace.files", "LexicalWorkspaces", |ports| {
            ports.workspace_fs = Some(Wired::<dyn WorkspaceFsPorts>::of(Arc::new(LexicalWorkspaces)));
        }),
    ];
    for (capability, stand_in, replace) in stand_ins {
        let mut ports = ports();
        replace(&mut ports);
        let refused = HostEnvironment::production(ports).err().expect(stand_in);
        assert_eq!(refused.capability(), Some(capability));
        assert!(
            matches!(refused, CompositionError::NotAProductionAdapter { adapter, .. } if adapter.ends_with(stand_in))
        );
    }

    // Nothing that could ever start an engine: the application does not start pretending otherwise.
    let seams = codepuppy_desktop::HostSeams { engine: None, ..outside.seams() };
    let roots = codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot;
    let refused = codepuppy_desktop::compose_for_profile(
        CompositionProfile::Production,
        &root.layout(),
        &roots,
        seams,
        root.claim(),
    );
    assert!(matches!(refused.err(), Some(CompositionError::MissingProvider { .. })));
}

/// `web.surface`: every profile opens on the backend Production wires, whose type is fixed, and is
/// answered from what is registered with it. Only the wallet has storage, below this data root.
#[test]
fn every_web_surface_profile_opens_on_the_production_carrier() {
    struct Report;
    impl PreviewDocumentSource for Report {
        fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
            (*digest == Sha256Digest::hash_bytes(REPORT)).then(|| Arc::from(REPORT))
        }
    }
    const REPORT: &[u8] = b"<!doctype html><p>report";
    let root = TempRoot::new("g6-web", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let carrier = production_ports_of(&root, &outside).web_surfaces;
    assert!(!root.path.exists(), "wiring it creates nothing");
    carrier.backend().serve_documents(Arc::new(Report));

    let capture =
        OffscreenCaptureSpec { css_width: 800, css_height: 600, device_scale_factor_percent: 200, timeout_ms: 5_000 };
    let report = preview_document_url(&Sha256Digest::hash_bytes(REPORT));
    let web = HostEnvironment::registry().unwrap().entry(EnvironmentTier::Prod).unwrap().direct.web.as_str().to_owned();
    let surfaces = [
        (SurfaceSpec::McpAppSandbox(app_binding()), "codepuppy-mcp-app://shell-a1/".to_owned()),
        (SurfaceSpec::HtmlPreviewSandbox, report.clone()),
        (SurfaceSpec::OffscreenHtmlCapture(capture), report),
        (SurfaceSpec::WalletSession, web),
    ];
    let stored = |root: &TempRoot| wallet_storages(root).len() == 1;
    for (spec, url) in &surfaces {
        let profile = spec.profile();
        assert!(!root.path.exists(), "{profile:?} is the first to write");
        let handle = carrier.open_surface(spec, AccountEpoch::new(1)).unwrap_or_else(|error| {
            panic!("web.surface: {profile:?}: {error}");
        });
        assert_eq!(carrier.navigate(handle, url), Ok(()), "web.surface: {profile:?}");
        assert_eq!(
            carrier.navigate(handle, "https://evil.example.com/"),
            Err(WebSurfaceError::NavigationRefused(profile))
        );
        let shown = carrier.backend().surface(handle).unwrap();
        assert_eq!(shown.storage.is_some(), stored(&root), "{profile:?}");
        assert_eq!(shown.slot.is_none(), profile == WebSurfaceProfile::OffscreenHtmlCapture);
        let frame = shown.capture.map(|frame| (frame.pixel_width, frame.pixel_height));
        assert_eq!(frame, shown.slot.is_none().then_some((1600, 1200)));
    }
    assert!(stored(&root), "the wallet session has its storage");
}

/// `web.surface`, EP-13: a web page of the workspace that is opened in a window is loaded by the
/// carrier Production wires, from the bytes the host was let read, where the layout has its region. The
/// polls the windows make bring it there, take it off another page and close it, without the thread that
/// draws using the disk.
#[test]
fn a_web_page_of_the_workspace_is_shown_by_the_carrier_of_production_where_the_window_draws_it() {
    const PAGE: &str = "<!doctype html><h1>季度报告</h1>";
    let root = TempRoot::new("g6-preview", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = PathBuf::from(outside.config().workspace.unwrap().as_str());
    std::fs::write(folder.join("report.html"), PAGE).unwrap();
    let (host, carrier, window, mut rt) = restored_host(&root, &outside);
    host.set_surface(window, Surface::Workspace);
    let step = |rt: &mut Runtime<WindowShell>| {
        for _ in 0..2 {
            host.flush_background();
            rt.invalidate();
            rt.frame(1.0 / 60.0);
            rt.settle_all();
        }
        host.poll_background();
    };
    step(&mut rt);
    let used = host.runtime_diagnostics().frame().blocking_io();
    let page = WebSurfaceHandle(1);
    assert!(carrier.backend().surface(page).is_none(), "a start opens no web view");

    host.workspace_action(window, WorkspaceAction::OpenFile { path: "report.html".to_owned() }).unwrap();
    step(&mut rt);
    let shown = carrier.backend().surface(page).expect("web.surface: nobody opened the view of the page");
    assert_eq!(shown.document.unwrap().body.as_deref(), Some(PAGE.as_bytes()));
    let key = Some(feature_workspace::PREVIEW_SURFACE_KEY);
    let region = rt.elements().into_iter().find(|info| info.key.as_deref() == key).unwrap();
    let [x, y, width, height] = region.rect.map(f32::round);
    let bounds = SurfaceBounds { x: x as i32, y: y as i32, width: width as u32, height: height as u32 };
    let placed = Some(SurfacePlacement::Attached { bounds, focused: false });
    assert_eq!(carrier.placement(page), placed);

    host.set_surface(window, Surface::Settings);
    step(&mut rt);
    assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached), "it covers no other page");
    host.set_surface(window, Surface::Workspace);
    step(&mut rt);
    assert_eq!(carrier.placement(page), placed);
    // The system draws it above everything of the window, so the search would lie under it.
    host.run_command(window, codepuppy_ui::Command::ChatSearch).unwrap();
    step(&mut rt);
    assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached), "it covers no search");
    support::key(&mut rt, Key::Escape, Mods::NONE);
    step(&mut rt);
    assert_eq!(carrier.placement(page), placed);
    // The question before a clear stays where a shortcut leads to another page.
    host.set_surface(window, Surface::Settings);
    step(&mut rt);
    host.run_command(window, codepuppy_ui::Command::ClearData).unwrap();
    step(&mut rt);
    press(&mut rt, "app/clear-dialog:data");
    support::key(&mut rt, Key::Command('1'), Mods::CMD);
    step(&mut rt);
    let is_asked = |rt: &Runtime<WindowShell>| element(rt, "app/clear-dialog:confirm").is_some();
    assert!(is_asked(&rt) && host.window(window).unwrap().surface == Surface::Conversation);
    assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached), "it covers no question");
    support::key(&mut rt, Key::Escape, Mods::NONE);
    step(&mut rt);
    assert_eq!((is_asked(&rt), carrier.placement(page)), (false, placed));
    host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
    step(&mut rt);
    assert!(carrier.backend().surface(page).is_none(), "closed with its folder");
    assert_eq!(host.runtime_diagnostics().frame().blocking_io(), used, "nothing of it is the UI thread's");
}

/// T18: the pages of the website are drawn in the one window there is for them, where the layout has their
/// place. The window that asked for one may close; the page goes with its own window.
#[test]
fn the_wallet_is_drawn_in_the_window_it_has_and_closes_with_that() {
    let root = TempRoot::new("g6-wallet-page", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, mut rt) = restored_host(&root, &outside);
    has_an_account(&outside);
    sign_in(&host, &outside, window, SUBJECT);
    poll_until(&host, "what a sign-in reads", |host| host.pending_background_jobs() == 0);
    fn step<S>(host: &DesktopHost, rt: &mut Runtime<S>) {
        for _ in 0..2 {
            host.flush_background();
            rt.invalidate();
            rt.frame(1.0 / 60.0);
            rt.settle_all();
        }
    }
    let open = |rt: &mut Runtime<WindowShell>| {
        let cookie = ("Set-Cookie".to_owned(), "alpha_session=ticket; Path=/; HttpOnly".to_owned());
        let expires_at = outside.clock.now_utc().epoch_millis() + 600_000;
        let body = json!({ "expiresAt": expires_at }).to_string().into_bytes();
        outside.http.answer_with(HttpResponse { status: 200, headers: vec![cookie], body });
        press(rt, "account/top-up");
        poll_until(&host, "the wallet", |host| host.pending_background_jobs() == 0);
        step(&host, rt);
    };

    step(&host, &mut rt);
    let used = host.runtime_diagnostics().frame().blocking_io();
    let first = WebSurfaceHandle(1);
    open(&mut rt);
    assert!(carrier.backend().surface(first).is_some());
    let mut wallet = host.open_wallet().unwrap().headless(codepuppy_ui::host::Env::new(false, 2.0));
    wallet.frame(0.0);
    step(&host, &mut wallet);
    let [x, y, width, height] =
        element(&wallet, feature_account::wallet::WALLET_VIEW_KEY).unwrap().rect.map(f32::round);
    let bounds = SurfaceBounds { x: x as i32, y: y as i32, width: width as u32, height: height as u32 };
    assert_eq!((bounds.width as f32, bounds.height as f32), codepuppy_desktop::WALLET_SIZE);
    let placed = Some(SurfacePlacement::Attached { bounds, focused: false });
    assert_eq!(carrier.placement(first), placed);

    host.set_surface(window, Surface::Settings);
    step(&host, &mut rt);
    step(&host, &mut wallet);
    assert_eq!(carrier.placement(first), placed, "what another window shows is nothing to it");
    host.set_surface(window, Surface::Account);
    step(&host, &mut rt);
    open(&mut rt);
    assert!(carrier.backend().surface(WebSurfaceHandle(2)).is_none(), "the next page comes in the same place");

    host.close_wallet_window(wallet.state.window());
    assert!(carrier.backend().surface(first).is_none() && host.open_wallet().is_none());
    step(&host, &mut rt);
    let second = WebSurfaceHandle(2);
    open(&mut rt);
    host.close_window(window);
    assert!(carrier.backend().surface(second).is_some(), "the window that asked is not needed for it");
    assert_eq!(host.runtime_diagnostics().frame().blocking_io(), used, "nothing of it is the UI thread's");
}

/// The website answers when it does. A window that was closed by then gets no page, and one that was opened
/// since gets its own.
#[test]
fn a_wallet_that_comes_after_its_window_closed_is_not_opened_and_takes_none_away() {
    let root = TempRoot::new("g6-wallet-late", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, mut rt) = restored_host(&root, &outside);
    has_an_account(&outside);
    sign_in(&host, &outside, window, SUBJECT);
    let answers = |ticket: &str| {
        let cookie = ("Set-Cookie".to_owned(), format!("alpha_session={ticket}; Path=/; HttpOnly"));
        let expires_at = outside.clock.now_utc().epoch_millis() + 600_000;
        let body = json!({ "expiresAt": expires_at }).to_string().into_bytes();
        outside.http.answer_with(HttpResponse { status: 200, headers: vec![cookie], body });
    };
    let surfaces = || -> Vec<u64> {
        (1..9).filter(|handle| carrier.backend().surface(WebSurfaceHandle(*handle)).is_some()).collect()
    };
    let rest = |rt: &mut Runtime<WindowShell>| {
        poll_until(&host, "the answer", |host| host.pending_background_jobs() == 0);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
    };

    // The window is there at once, and closed before the answer.
    rest(&mut rt);
    answers("late");
    let website = outside.http.hold();
    press_only(&mut rt, "account/top-up");
    website.wait_entered(1);
    let first = host.open_wallet().unwrap().window();
    host.close_wallet_window(first);
    website.open();
    rest(&mut rt);
    assert_eq!(surfaces(), [] as [u64; 0], "a view nobody can close");
    assert!(host.open_wallet().is_none());

    // The next one gets its page, and keeps it whatever closes: nobody has the window of before any more.
    answers("kept");
    press(&mut rt, "account/top-up");
    rest(&mut rt);
    let shown = surfaces();
    let second = host.open_wallet().unwrap().window();
    assert!(shown.len() == 1 && second != first);
    host.close_wallet_window(first);
    assert_eq!((surfaces(), host.open_wallet().map(|shell| shell.window())), (shown, Some(second)));
    host.close_wallet_window(second);
    assert_eq!(surfaces(), [] as [u64; 0]);
    assert_eq!(website.overstayed(), 0);
}

/// The directories below `Partitions/` of `root`.
fn wallet_storages(root: &TempRoot) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(root.path.join("Partitions")).into_iter().flatten();
    entries.map(|entry| entry.unwrap().path()).collect()
}

/// Opens the wallet of the account that is signed in; the directory its session is kept in.
fn open_wallet_view(host: &DesktopHost, carrier: &ProductionCarrier) -> PathBuf {
    let epoch = host.account_service().unwrap().snapshot().epoch;
    let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, epoch).unwrap();
    carrier.backend().surface(wallet).unwrap().storage.unwrap()
}

fn allow(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// What the wallet's web view leaves in `storage` while its account is signed in to it.
fn sign_wallet_in(storage: &Path) -> PathBuf {
    std::fs::create_dir(storage.join("Cookies")).unwrap();
    let session = storage.join("Cookies/session");
    std::fs::write(&session, "the session of an account").unwrap();
    session
}

/// A Production host of `root` with a window and everything the start restores.
fn restored_host(
    root: &TempRoot,
    outside: &Outside,
) -> (DesktopHost, Arc<ProductionCarrier>, WindowId, Runtime<WindowShell>) {
    let ports = production_ports_of(root, outside);
    let carrier = Arc::clone(&ports.web_surfaces);
    // The sealer keeps a sign-in for the next run.
    let composition = fixtures::sealed_composition(root);
    let host = composition.desktop_host(outside.config(), HostEnvironment::production(ports).unwrap());
    let (window, rt) = open_drawn(&host, Surface::Account);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    (host, carrier, window, rt)
}

/// The account service says what somebody has, so that the page offers to pay more in.
fn has_an_account(outside: &Outside) {
    const SUMMARY: &str = include_str!(
        "../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-account/fixtures/consumers/alpha-code/account-summary.json"
    );
    let sample: Value = serde_json::from_str(SUMMARY).unwrap();
    outside.http.always("/v1/account/summary", &sample["value"]);
}

/// AC-08, RT-13, R5: signing out ends the wallet session in the frame that says so without using the
/// disk there. The account lane removes the session's directory afterwards.
#[test]
fn signing_out_uses_no_disk_on_the_ui_thread_and_the_wallet_session_is_removed_behind_it() {
    let root = TempRoot::new("g6-wallet", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, _rt) = restored_host(&root, &outside);
    sign_in(&host, &outside, window, SUBJECT);
    let signed_in = host.account_service().unwrap().snapshot().epoch;
    let session = sign_wallet_in(&open_wallet_view(&host, &carrier));

    let used = host.runtime_diagnostics().frame().blocking_io();
    assert!(used > 0, "the watch sees this thread use the disk for the wallet it opens");
    sign_out(&host, window);
    let stale = carrier.open_surface(&SurfaceSpec::WalletSession, signed_in);
    assert_eq!(stale, Err(WebSurfaceError::StaleAccountEpoch), "it ended before it is wiped");
    // The session's own file goes before the directories around it: only the word of the wipe says that
    // nothing is left.
    poll_until(&host, "word of the wipe", |host| !host.epoch_log().last().unwrap().wiped.wiped.is_empty());
    assert_eq!(host.runtime_diagnostics().frame().blocking_io(), used, "the wipe is not the UI thread's");
    assert!(!session.exists());
    assert_eq!(wallet_storages(&root), [] as [PathBuf; 0]);
    let wiped = host.epoch_log().last().unwrap().wiped.clone();
    assert_eq!((wiped.closed.len(), wiped.wiped.len(), wiped.failures), (1, 1, Vec::new()));
}

/// The application may end in the same moment: it does not leave the session on the disk.
#[test]
fn quitting_right_after_the_sign_out_leaves_no_wallet_session_on_the_disk() {
    let root = TempRoot::new("g6-wallet-quit", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, _rt) = restored_host(&root, &outside);
    sign_in(&host, &outside, window, SUBJECT);
    let session = sign_wallet_in(&open_wallet_view(&host, &carrier));
    let epoch = host.account_snapshot().unwrap().epoch;
    let used = host.runtime_diagnostics().frame().blocking_io();
    host.account_action(window, AccountAction::SignOut { epoch }).unwrap();
    let report = host.shutdown(Duration::from_secs(10));
    assert_eq!(report.unconfirmed_work, 0);
    assert!(!session.exists());
    assert_eq!(wallet_storages(&root), [] as [PathBuf; 0]);
    assert_eq!(host.runtime_diagnostics().frame().blocking_io(), used, "the wipe is not the UI thread's");
}

/// A wipe the disk refuses is tried again at the next account change and at the end of the host, and
/// one that never succeeds is reported as unfinished. The thread that draws hears of a change; another
/// one wipes.
#[test]
fn a_wipe_the_disk_refuses_is_tried_again_and_never_on_the_ui_thread() {
    struct StubbornDisk {
        refusals: Mutex<u32>,
        ended_on: Mutex<Vec<ThreadId>>,
        wiped_on: Mutex<Vec<ThreadId>>,
    }
    impl AccountEpochSink for StubbornDisk {
        fn account_epoch_changed(&self, _: AccountEpoch, _: WalletOwner) -> EpochWipeReport {
            self.ended_on.lock().unwrap().push(std::thread::current().id());
            EpochWipeReport::default()
        }
        fn wipe_ended_epochs(&self) -> EpochWipeReport {
            self.wiped_on.lock().unwrap().push(std::thread::current().id());
            let mut refusals = self.refusals.lock().unwrap();
            let failures = if *refusals > 0 { vec![BackendOperation::WipePartition] } else { Vec::new() };
            *refusals = refusals.saturating_sub(1);
            EpochWipeReport { failures, ..EpochWipeReport::default() }
        }
    }

    // The start wipes once, the sign-in and the sign-out once each, and the end only what is left.
    for (refusals, wipes, unfinished) in [(0, 3, 0), (2, 3, 0), (3, 4, 0), (u32::MAX, 4, 1)] {
        let root = TempRoot::new("g6-stubborn", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let mut environment = HostEnvironment::production(production_ports_of(&root, &outside)).unwrap();
        let disk =
            StubbornDisk { refusals: Mutex::new(refusals), ended_on: Mutex::default(), wiped_on: Mutex::default() };
        let disk = Arc::new(disk);
        environment.web_surfaces = Some(disk.clone());
        let host = fixtures::sealed_composition(&root).desktop_host(outside.config(), environment);
        let (window, _rt) = open_drawn(&host, Surface::Account);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        sign_in(&host, &outside, window, SUBJECT);
        sign_out(&host, window);
        poll_until(&host, "the wipes", |host| host.pending_background_jobs() == 0);
        let report = host.shutdown(Duration::from_secs(10));
        assert_eq!(report.unconfirmed_work, unfinished, "{refusals} refusals");
        let (ui, wiped_on) = (std::thread::current().id(), disk.wiped_on.lock().unwrap());
        assert_eq!(wiped_on.len(), wipes, "{refusals} refusals");
        assert!(wiped_on.iter().all(|thread| *thread != ui), "a wipe on the UI thread");
        assert_eq!(*disk.ended_on.lock().unwrap(), [ui, ui], "a sign-in and a sign-out");
    }
}

/// AC-13: what the disk did not give up at the sign-out is removed while the application stays open, without
/// another sign-in, and what is still there at its end by the next start. It is not asked for ever.
#[test]
fn a_wallet_session_that_stayed_goes_while_the_application_runs_or_with_the_next_start() {
    let root = TempRoot::new("g6-wallet-stays", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, rt) = restored_host(&root, &outside);
    let wipes = |host: &DesktopHost| host.epoch_log().last().unwrap().wiped.clone();
    let signs_out_and_stays = |storage: &Path| {
        let session = sign_wallet_in(storage);
        allow(session.parent().unwrap(), 0o500);
        sign_out(&host, window);
        poll_until(&host, "word of the wipe", |host| !wipes(host).failures.is_empty());
        assert!(session.exists());
        session
    };
    sign_in(&host, &outside, window, SUBJECT);
    let session = signs_out_and_stays(&open_wallet_view(&host, &carrier));
    // The sign-out writes down once whose the unsent messages are.
    poll_until(&host, "the rest of the sign-out", |host| host.pending_background_jobs() == 0);
    // Not at every frame.
    for _ in 0..50 {
        host.run_due_work();
    }
    assert_eq!((wipes(&host).failures.len(), host.pending_background_jobs()), (1, 0));
    // The user leaves the computer: nothing but the time goes on.
    allow(session.parent().unwrap(), 0o700);
    outside.clock.advance_millis(60_000);
    poll_until(&host, "the next try", |host| {
        host.run_due_work();
        !wipes(host).wiped.is_empty()
    });
    assert!(!session.exists());
    assert_eq!(wallet_storages(&root), [] as [PathBuf; 0]);

    // One that never goes is asked for a few times, and once more at the end.
    sign_in(&host, &outside, window, SUBJECT);
    let session = signs_out_and_stays(&open_wallet_view(&host, &carrier));
    for _ in 0..200 {
        outside.clock.advance_millis(3_600_000);
        host.run_due_work();
        poll_until(&host, "the wipe", |host| host.pending_background_jobs() == 0);
    }
    let tries = wipes(&host).failures.len();
    assert!((2..=10).contains(&tries), "{tries} tries");
    assert_eq!(host.shutdown(Duration::from_secs(10)).unconfirmed_work, 1);
    drop((rt, host, carrier));
    allow(session.parent().unwrap(), 0o700);
    let (_host, _carrier, _, _rt) = restored_host(&root, &outside);
    assert!(!session.exists(), "the next start removes it");
    assert_eq!(wallet_storages(&root), [] as [PathBuf; 0]);
}

/// AC-13: the epoch starts over with every run. Account A leaves a wallet session and is not restored;
/// account B signs in to the next run under the same epoch number.
#[test]
fn an_account_never_opens_the_wallet_session_another_account_left_under_its_epoch() {
    let root = TempRoot::new("g6-wallet-leftover", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, rt) = restored_host(&root, &outside);
    sign_in(&host, &outside, window, "acct_a");
    let epoch = host.account_snapshot().unwrap().epoch;
    let session = sign_wallet_in(&open_wallet_view(&host, &carrier));
    drop((rt, host, carrier));
    assert!(session.exists(), "nobody signed out");
    // The run ended before the sign-in was stored.
    std::fs::remove_file(root.path.join("credentials/auth.json")).unwrap();

    let (host, carrier, window, _rt) = restored_host(&root, &outside);
    assert_eq!(account_of(&host), None, "nobody is restored");
    sign_in(&host, &outside, window, "acct_b");
    assert_eq!(host.account_snapshot().unwrap().epoch, epoch, "both have the same epoch number");
    let storage = open_wallet_view(&host, &carrier);
    assert_eq!(std::fs::read_dir(&storage).unwrap().count(), 0, "the wallet of B starts with nothing");
    assert!(!session.exists(), "what A left is gone");
    assert_eq!(wallet_storages(&root), [storage]);
}

/// The account whose stored sign-in is restored goes on with the wallet session it left.
#[test]
fn a_restored_account_goes_on_with_its_own_wallet_session() {
    let root = TempRoot::new("g6-wallet-restored", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let (host, carrier, window, rt) = restored_host(&root, &outside);
    sign_in(&host, &outside, window, SUBJECT);
    let session = sign_wallet_in(&open_wallet_view(&host, &carrier));
    host.shutdown(Duration::from_secs(10));
    drop((rt, host, carrier));

    let (host, carrier, _, _rt) = restored_host(&root, &outside);
    assert_eq!(account_of(&host).as_deref(), Some(SUBJECT));
    assert_eq!(open_wallet_view(&host, &carrier), session.parent().unwrap().parent().unwrap());
    assert!(session.exists());
}

// ── the profiles ────────────────────────────────────────────────────────────────────────────

/// Whoever has one data root writes no other: neither a host nor what starts its engines can be made there.
#[test]
fn a_host_is_made_only_on_the_data_root_its_process_has() {
    let (own, other) = (TempRoot::new("g6-own", BuildChannel::Dev), TempRoot::new("g6-other", BuildChannel::Dev));
    let outside = Outside::new(CountingEngine::managed());
    let instance = own.claim();
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let engine = ManagedEngineActivator::bundled(&other.layout(), &roots, |_| None, instance.ownership());
    assert_eq!(engine.err(), Some(CompositionError::OtherDataRoot));
    let seams = outside.seams();
    let host = compose_for_profile(CompositionProfile::Production, &other.layout(), &roots, seams, instance);
    assert_eq!(host.err(), Some(CompositionError::OtherDataRoot));
}

#[test]
fn no_profile_starts_anything_but_the_engine_by_starting() {
    let profiles = [
        CompositionProfile::Production,
        CompositionProfile::Offline,
        CompositionProfile::Development,
        CompositionProfile::Test,
    ];
    for profile in profiles {
        let root = TempRoot::new("g6-profile", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let composed = outside.compose(&root, profile).unwrap();
        assert_eq!(composed.profile, profile);
        let host = composed.desktop_host(outside.config());
        let idle = |when: &str, engine: &[RuntimeState]| {
            // The engine and its models, plug-ins, connectors, Docker, Office, media and computer
            // use, terminals and pages are each a category of their own.
            for kind in ResourceKind::ALL {
                let there = if kind == ResourceKind::Engine { engine } else { &[] };
                assert_eq!(host.resource_states(kind), there, "{profile:?}: {kind:?} {when}");
            }
            assert_eq!(outside.engine.start_count(), engine.len(), "{profile:?} {when}");
            assert!(outside.engine.prompts.submitted().is_empty(), "{profile:?} {when}: no model is asked");
            assert_eq!(outside.http.sent(), [], "{profile:?} {when}");
            assert!(outside.browser.opened().is_empty() && outside.keys.asked() == 0, "{profile:?} {when}");
        };
        idle("before a window", &[]);
        let shell = host.open_window(Surface::Conversation);
        idle("with a window", &[]);
        let _rt = runtime(shell, false);
        assert!(host.runtime_diagnostics().phase() <= StartupPhase::L2, "{profile:?}");
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        // The engine is warmed up, which signs nobody in, reads no key and asks nobody outside. The profile of
        // the tests has everything before its first frame, and warms nothing up.
        let warm: &[RuntimeState] = if profile == CompositionProfile::Test { &[] } else { &[RuntimeState::Ready] };
        idle("after its first frame", warm);
        assert_eq!(host.runtime_diagnostics().unintended_activations(), 0);
        // What it does send is a question anybody may ask.
        assert!(outside.http.public.lock().unwrap().iter().all(|sent| !sent.bearer), "{profile:?}");
    }
}

#[test]
fn a_missing_account_or_network_is_said_by_name_and_passes() {
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let run = Run::new(Setup::default());
    // Nobody is signed in: the cloud is refused for want of a credential, not for want of a cloud.
    let refused = run.host.cloud_dispatch(&call);
    let unauthorized = match &refused {
        Ok(DispatchOutcome::Refused { failure, .. }) => *failure == CloudFailure::Unauthorized,
        Err(HostError::Cloud(codepuppy_cloud::DomainError::Refused(failure))) => *failure == CloudFailure::Unauthorized,
        _ => false,
    };
    assert!(unauthorized, "{refused:?}");
    assert_eq!(run.outside.http.sent(), [], "nothing left without a credential");

    // The network is down while the user signs in.
    let press = || run.host.account_action(run.window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    press();
    run.host.flush_background();
    run.host.ingest_deep_link(&callback_link(&run.outside, "code-down")).unwrap();
    run.host.flush_background();
    assert_eq!(run.host.job_error(run.window), Some(HostError::Gateway(GatewayError::Unreachable)));
    assert_eq!(account_of(&run.host), None);

    // It is back: the same host signs in and reaches the cloud.
    assert_eq!(automation_cloud(&run), Ok(()));

    // Without a network at all the browser cannot open, and everything local still works.
    let root = TempRoot::new("g6-offline", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.compose(&root, CompositionProfile::Offline).unwrap().desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Account);
    host.account_action(window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    host.flush_background();
    assert_eq!(host.job_error(window), Some(HostError::Gateway(GatewayError::BrowserFailed)));
    host.settings_action(window, SettingsAction::SetFontSize(17)).unwrap();
    host.flush_settings();
    assert_eq!(host.job_error(window), Some(HostError::Gateway(GatewayError::BrowserFailed)), "only that failed");
    let saved = std::fs::read(root.compose().layout.path(LayoutKey::Settings)).unwrap();
    assert!(String::from_utf8_lossy(&saved).contains("17"));
}

// ── the engine as a process ─────────────────────────────────────────────────────────────────

/// The Node on `PATH`.
fn node() -> ManagedNodeRuntime {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let node = std::env::split_paths(&path).map(|folder| folder.join("node")).find(|file| file.is_file());
    ManagedNodeRuntime::Node(node.expect("the live tests need `node` on PATH"))
}

/// How many processes of this machine run `entry`.
fn processes_of(entry: &Path) -> usize {
    let entry = entry.to_str().unwrap();
    support::command_lines().iter().map(|line| line.matches(entry).count()).sum()
}

/// The live proof behind the wiring: Production on the activator the application uses, whose
/// installation is the server that speaks the engine's protocol (`protocol-engine.mjs`).
#[test]
fn a_prompt_starts_the_real_engine_process_once_and_the_end_of_the_host_ends_it() {
    let root = TempRoot::new("g6-live", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let entry = folder.join("engine.mjs");
    let install = EngineInstall {
        runtime: node(),
        entry: entry.clone(),
        // This server enters no fence; that the module is there is all a start looks for.
        fence_addon: entry.clone(),
        ext_plugin: None,
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());

    let engine = |host: &DesktopHost| host.resource_states(ResourceKind::Engine);
    let nothing_runs = |phase: StartupPhase, states: &[RuntimeState]| {
        assert_eq!(host.runtime_diagnostics().phase(), phase);
        assert_eq!(engine(&host), states, "{phase:?}");
        assert!(activator.process(EnginePurpose::Interactive).is_none(), "{phase:?}");
        assert_eq!(processes_of(&entry), 0, "{phase:?}");
    };
    nothing_runs(StartupPhase::L0, &[]);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    nothing_runs(StartupPhase::L1, &[]);
    // The engine that is warmed up after the restore finds no installation, which no window is told.
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    nothing_runs(StartupPhase::L3, &[RuntimeState::Degraded]);
    assert_eq!(engine_asked_for(&host), [ActivationReason::Prewarm]);
    assert_eq!(host.job_error(window), None);

    // The installation is not there yet: nothing is sent, nothing runs and nothing is final.
    save_own_key(&host, "sk-own");
    let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
    host.models_action(window, ModelsAction::Select(model)).unwrap();
    press_send(&host, window, "hello engine");
    host.flush_background();
    assert_eq!(host.draft(window), "hello engine");
    assert_eq!(processes_of(&entry), 0);
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture), &entry).unwrap();

    host.models_action(window, ModelsAction::Send).unwrap();
    host.flush_background();
    assert_eq!(host.draft(window), "", "{:?}", host.job_error(window));
    assert_eq!(host.runtime_diagnostics().phase(), StartupPhase::L3);
    assert_eq!(host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    assert_eq!(processes_of(&entry), 1);
    let reached = |milestone| host.timeline().elapsed_nanos(milestone).is_some();
    poll_until(&host, "the engine on the start's timeline", |_| reached(StartupMilestone::EngineHttpReady));
    assert!(!reached(StartupMilestone::ExtensionActivated), "this installation has no extension");

    // What the engine says about it: one stream, one prompt, and only for who has its password.
    let process = activator.process(EnginePurpose::Interactive).unwrap();
    let connection = process.connection().unwrap().clone();
    assert_eq!(connection.phase(), ConnectionPhase::Open);
    assert_eq!(connection.handshake().unwrap().version, "2.2.5");
    let endpoint = EngineEndpoint::parse(&connection.identity().key.endpoint).unwrap();
    let stranger = EngineHttpClient::new(endpoint, None, ClientTimeouts::DEFAULT);
    assert_eq!(stranger.handshake(), Err(HandshakeError::Unauthorized));
    let admitted = host.session_snapshot().admitted;
    let (session, messages) = admitted.first_key_value().expect("no prompt was admitted");
    assert_eq!((admitted.len(), messages.len()), (1, 1), "{admitted:?}");
    let history = connection.fetch_history_snapshot(session).unwrap();
    let received = history.messages.iter().filter(|message| message.id == messages[0]).count();
    assert_eq!(received, 1, "the engine holds the prompt once, under the id it was sent with");
    let output = process.output();
    let served = |line: &str| output.iter().filter(|known| **known == format!("served {line}")).count();
    assert_eq!(served(&format!("POST /api/session/{}/prompt", session.as_str())), 1, "{output:?}");
    assert_eq!(served("GET /api/event"), 1, "{output:?}");
    assert!(served("GET /api/info") >= 1, "{output:?}");
    // This installation pins none of the large parts, and the page says so.
    host.look_at_runtimes().unwrap();
    host.flush_background();
    let parts: Vec<_> = host.runtimes().into_iter().map(|part| (part.id, part.state)).collect();
    assert_eq!(parts, RuntimeId::ALL.map(|id| (id, runtimes::RuntimeState::Unsupported)));
    let diagnostics = host.runtime_diagnostics();
    assert_eq!(diagnostics.unintended_activations(), 0);
    assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));

    let report = host.shutdown(Duration::from_secs(20));
    assert_eq!((report.stopped, report.owned_children_remaining), (1, 0));
    assert!(activator.process(EnginePurpose::Interactive).is_none());
    assert_eq!(processes_of(&entry), 0);
    // The server started a process of its own, which must not outlive it either.
    let group = format!("-{}", process.pid());
    let left = Command::new("/bin/kill").args(["-0", "--", &group]).output().unwrap();
    assert!(!left.status.success(), "a process of the engine's group is left");
}

/// An engine changes the database of the chats as it starts on that of an older one. The chats are copied
/// before, and without a copy it does not start and nothing is lost of what the user wrote.
#[test]
fn the_chats_are_copied_before_an_engine_changes_them() {
    let root = TempRoot::new("g6-chats", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let entry = folder.join("engine.mjs");
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture), &entry).unwrap();
    let known = r#"{"ids":["20260101_first","20261224_second"]}"#;
    std::fs::write(folder.join("migrations.json"), known).unwrap();
    let install = EngineInstall {
        runtime: node(),
        entry: entry.clone(),
        fence_addon: entry.clone(),
        ext_plugin: None,
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let instance = root.claim();
    let chats = root.path.join("opencode/data/opencode");
    std::fs::create_dir_all(&chats).unwrap();
    let sql = |database: &Path, sql: &str| {
        let run = Command::new("/usr/bin/sqlite3").arg(database).arg(sql).output().unwrap();
        assert!(run.status.success(), "{run:?}");
        String::from_utf8(run.stdout).unwrap().trim().to_owned()
    };
    let older = "CREATE TABLE migration (id TEXT PRIMARY KEY); INSERT INTO migration VALUES ('20260101_first');
        CREATE TABLE session (id TEXT); INSERT INTO session VALUES ('ses_kept');";
    sql(&chats.join("opencode.db"), older);
    // Nothing can be put where the copies go.
    let backups = root.path.join("state/backups");
    std::fs::remove_dir_all(&backups).ok();
    std::fs::create_dir_all(backups.parent().unwrap()).unwrap();
    std::fs::write(&backups, "in the way").unwrap();

    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    save_own_key(&host, "sk-own");
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "hello engine");
    host.flush_background();
    assert_eq!((host.draft(window).as_str(), processes_of(&entry)), ("hello engine", 0));
    let says = codepuppy_ui::Message::ConversationChatsNotCopied.key();
    let page = format!("{:?}", host.page(window));
    assert!(page.contains(&format!("{says:?}")), "the window does not say why: {page}");

    std::fs::remove_file(&backups).unwrap();
    // Another program has the database for a moment, so nobody can tell whether it is an older one.
    let mut other = Command::new("/usr/bin/sqlite3");
    let mut other = other.arg(chats.join("opencode.db")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    other.stdin.as_mut().unwrap().write_all(b"BEGIN EXCLUSIVE; SELECT 'it has it';\n").unwrap();
    let mut says = [0; 9];
    other.stdout.as_mut().unwrap().read_exact(&mut says).unwrap();
    let lets_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        other.kill().and_then(|()| other.wait()).unwrap();
    });
    host.models_action(window, ModelsAction::Send).unwrap();
    host.flush_background();
    lets_go.join().unwrap();
    assert_eq!((host.draft(window).as_str(), processes_of(&entry)), ("", 1), "{:?}", host.job_error(window));
    let copies = std::fs::read_dir(&backups).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!(sql(&copies[0], "SELECT id FROM session"), "ses_kept");
    host.shutdown(Duration::from_secs(20));
}

/// The server that speaks the engine's protocol, where it asks its host `questions` before it says
/// that it is ready, and prints every answer.
fn asking_engine(questions: &Value) -> String {
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
    let ready = r#"port.postMessage({ type: "ready", prewarmOutcome: "ready", prewarmMs: 1 })"#;
    assert_eq!(script.matches(ready).count(), 1);
    // What it hears while an answer is on its way is no answer.
    let hears = "const round = waiting[0]";
    assert_eq!(script.matches(hears).count(), 1);
    let script = script.replace(hears, &format!(r#"if (message.type?.endsWith(".progress")) return; {hears}"#));
    let asks = format!(
        r#"const asked = {questions}
        for (const message of asked) if ("sidecarGeneration" in message) {{
          const [named, own] = [message.sidecarGeneration, started.bootstrap.sidecarGeneration]
          message.sidecarGeneration = typeof named === "number" ? Number(own) : String(own)
        }}
        const answered = asked.filter((message) => !message.type.endsWith(".cancel"))
        const answers = Promise.withResolvers()
        waiting.push({{ left: answered.length, received: [], answers }})
        asked.forEach((message) => port.postMessage(message))
        answers.promise.then(({{ received }}) => {{
          // A line of the log is not longer than what the catalog has.
          received.forEach((reply) => console.log("told", JSON.stringify(reply, (key, value) => key === "rows" ? value.slice(0, 1) : value)))
          {ready}
        }})"#
    );
    script.replace(ready, &asks)
}

/// A real engine process asks its host while it starts, when the host's own thread waits for that very
/// engine. Every answer comes from what the host really holds: the ledger, the fence, the account, the
/// cloud and the files on disk. The host learns from the end of the process what broke it.
#[test]
fn a_starting_engine_is_answered_from_what_production_holds() {
    let runtime = node();
    let root = TempRoot::new("g6-asks", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let workspace = folder.join("home").join("code-puppy");
    let inside = workspace.join("out.txt");
    // Outside the project and the temporary folders: one this user may write, and one the system keeps from them.
    let [elsewhere, of_the_system] = ["/Users/Shared/out.txt", "/usr/share/out.txt"].map(Path::new);
    let (guard, runtime_digest) = (host_code("guard"), Sha256Digest::hash_bytes(b"guard runtime"));
    let of = |kind: &str, id: u32, mut body: Value| {
        body["type"] = json!(kind);
        body["id"] = json!(id);
        body
    };
    // The engine puts its own generation there.
    let ensure = |id: u32, file: &str| {
        of("codepuppy.pinned-file.ensure", id, json!({ "fileId": file, "sidecarGeneration": "" }))
    };
    let launch = |id: u32, operation: &str| {
        let identity = json!({ "directory": folder, "server": "nobody", "attempt": "attempt-1" });
        let request = match operation {
            "resolve-assets" => json!({ "operation": operation }),
            _ => json!({ "operation": operation, "identity": identity }),
        };
        of("codepuppy.connector-launch.request", id, json!({ "request": request, "sidecarGeneration": "" }))
    };
    let questions = json!([
        of("write-probe", 2, json!({ "directory": workspace, "targetPath": inside })),
        of("codepuppy.write-scope.request", 3, json!({ "access": "write", "targets": [
            { "absolute": inside, "directory": workspace },
            { "absolute": elsewhere, "directory": elsewhere.parent() },
            { "absolute": of_the_system, "directory": of_the_system.parent() },
        ] })),
        of("codepuppy.hub.view.request", 4, json!({ "directory": folder })),
        of("codepuppy.hub.status.request", 5, json!({ "directory": folder })),
        of("codepuppy.hub.install-subject.request", 6, json!({ "ref": "catalog:nothing-like-it", "directory": folder })),
        of("codepuppy.cloud.access.get", 7, json!({})),
        of("codepuppy.cloud.call", 8, json!({ "tool": "cloud_web_search", "input": { "query": "q" }, "call": {
            "directory": folder, "sessionID": "ses_1", "agent": "build", "callID": "call_1", "messageID": "msg_1",
        } })),
        of("codepuppy.package.source", 9, json!({ "operation": "sync", "directory": folder, "sources": [] })),
        ensure(10, "model/any/kept"),
        ensure(11, "model/any/changed"),
        ensure(12, "model/any/absent"),
        ensure(13, "model/any/unheard-of"),
        of("codepuppy.package-manager.request", 14, json!({ "request": { "op": "authorize", "input": {
            "shellID": "sh_1", "sessionID": "ses_1", "messageID": "msg_1", "callID": "call_1", "command": "npm i -g x",
            "cwd": folder, "shell": "/bin/bash", "fenced": true, "approvedCommands": [], "plan": [],
        } } })),
        launch(15, "resolve-assets"),
        launch(16, "runtime-dependencies"),
        launch(17, "begin-egress"),
        {
            "type": "host-code.begin", "requestId": "begin-1", "packageId": guard["id"], "scopeKey": "",
            "entryId": PLUGIN_ENTRY, "directory": folder,
            "digest": { "kind": "pinned", "runtimeDigest": prefixed(&runtime_digest) },
        },
    ]);
    let entry = folder.join("engine.mjs");
    std::fs::write(&entry, asking_engine(&questions)).unwrap();
    std::fs::create_dir_all(folder.join("ext")).unwrap();
    std::fs::write(folder.join("ext/server.js"), "").unwrap();

    // What the installation pins, and what of it was delivered.
    let pinned = |name: &str| {
        json!({
            "id": format!("model/any/{name}"), "family": "model", "target": "any", "version": "1",
            "originUrl": format!("https://files.example.test/releases/{name}%20file.bin"),
            "sha256": Sha256Digest::hash_bytes(b"model").to_hex(), "bytes": 5,
            "provenanceUrl": "https://files.example.test/releases",
        })
    };
    let manifest = json!({ "schemaVersion": 1, "files": [pinned("kept"), pinned("changed"), pinned("absent")] });
    std::fs::write(folder.join("pinned-files.json"), manifest.to_string()).unwrap();
    for (name, bytes) in [("kept", "model"), ("changed", "MODEL")] {
        let kept = root.compose().layout.path(LayoutKey::PinnedFiles).join("model/any").join(name);
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join(format!("{name} file.bin")), bytes).unwrap();
    }

    let install_of = EngineInstall {
        runtime,
        entry: entry.clone(),
        fence_addon: entry.clone(),
        ext_plugin: Some(folder.join("ext")),
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install: install_of,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    host.install_package(&install(&guard, false, true)).unwrap();
    // The runtime of that package, where the published snapshot has the engine load it from.
    let published = std::fs::read(root.compose().runtime_snapshot.path()).unwrap();
    let published: Value = serde_json::from_slice(&published).unwrap();
    let load_target = Path::new(published["packages"][0]["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
    std::fs::create_dir_all(load_target).unwrap();
    std::fs::write(load_target.join("server.mjs"), "export default async () => ({})").unwrap();
    sign_in(&host, &outside, window, SUBJECT);
    // By its address: the questions are answered side by side, and the one about the extensions reads the catalog again.
    outside.http.always("/v1/tools/web_search", &json!({ "results": [{ "title": "found" }] }));

    save_own_key(&host, "sk-own");
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "hello engine");
    // Nothing is polled: the thread of the host only waits for the engine it started.
    host.flush_background();
    assert_eq!(host.draft(window), "", "{:?}", host.job_error(window));

    let process = activator.process(EnginePurpose::Interactive).unwrap();
    let output = process.output();
    let told: Vec<Value> = output
        .iter()
        .filter_map(|line| line.strip_prefix("told "))
        .map(|reply| serde_json::from_str(reply).unwrap_or_else(|error| panic!("{error}: {reply}")))
        .collect();
    assert_eq!(told.len(), questions.as_array().unwrap().len(), "{output:?}");
    let answer = |id: u32| told.iter().find(|reply| reply["id"] == id).unwrap_or_else(|| panic!("{id}: {told:?}"));
    // Only macOS has a fence an answer could be read from.
    let fenced = cfg!(target_os = "macos");
    assert_eq!(answer(2)["outcome"], if fenced { "writable" } else { "unknown" });
    let outcomes: Vec<&Value> =
        answer(3)["result"]["targets"].as_array().unwrap().iter().map(|to| &to["outcome"]).collect();
    // Nobody is asked for a folder their word cannot open, and the answer says that this is why.
    assert_eq!(outcomes, if fenced { ["writable", "needs-approval", "no-right"] } else { ["no-fence"; 3] });
    assert_eq!(answer(4)["view"]["rows"][0]["id"], guard["id"], "{}", answer(4));
    assert_eq!(answer(5)["items"][0]["packageId"], guard["id"], "{}", answer(5));
    assert_eq!(answer(6)["code"], "unknown_entry", "{}", answer(6));
    assert_eq!(answer(7)["state"], "ready");
    assert_eq!(answer(8)["output"], json!({ "results": [{ "title": "found" }] }), "{}", answer(8));
    assert_eq!(answer(9)["message"], "this host keeps no native file bindings");
    let kept = std::fs::canonicalize(root.compose().layout.path(LayoutKey::PinnedFiles)).unwrap();
    let kept = kept.join("model/any/kept/kept file.bin");
    let delivered = json!({ "result": { "ok": true, "path": kept, "via": "cache" } });
    assert_eq!(answer(10)["delivery"], delivered, "{}", answer(10));
    // Nothing fetches any here, and what was changed on disk is never handed out.
    for (id, error) in [(11, "network"), (12, "network"), (13, "unknown-file")] {
        assert_eq!(answer(id)["delivery"]["result"], json!({ "ok": false, "error": error }), "{}", answer(id));
    }
    assert_eq!(answer(15)["ok"], json!(false), "this installation carries no launchers: {}", answer(15));
    let none = json!({ "runtimeDep": [], "executables": {}, "missing": [] });
    assert_eq!(answer(16)["value"], none, "{}", answer(16));
    let free = json!({ "proxyEnvironment": {} });
    assert_eq!(answer(17)["value"], free, "nothing serves a proxy here: {}", answer(17));
    let unserved = json!({ "type": "codepuppy.package-manager.reply", "id": 14,
        "result": { "ok": false, "error": "unavailable" } });
    assert_eq!(answer(14), &unserved, "the engine runs the command in its fence at once");
    let begun = told.iter().find(|reply| reply["type"] == "host-code.begin.reply").unwrap();
    assert_eq!((&begun["requestId"], &begun["result"]["ok"]), (&json!("begin-1"), &json!(true)), "{begun}");
    let search = outside.http.sent().into_iter().find(|asked| asked.url.ends_with("/v1/tools/web_search")).unwrap();
    assert!(search.bearer, "the search left with the account's credential: {search:?}");

    let reached = |milestone| host.timeline().elapsed_nanos(milestone);
    poll_until(&host, "the start on the timeline", |_| reached(StartupMilestone::ExtensionActivated).is_some());
    assert!(reached(StartupMilestone::EngineHttpReady) <= reached(StartupMilestone::ExtensionActivated));

    // The engine dies with that package half loaded: it is not loaded again before the user says so.
    let key = (pid("acme:guard"), InstallScope::Global);
    assert!(!matches!(host.package_state(&key.0, &key.1), Some(PackageRuntimeState::Quarantined(_))));
    let killed = Command::new("/bin/kill").args(["-9", &process.pid().to_string()]).status().unwrap();
    assert!(killed.success());
    poll_until(&host, "the quarantine", |host| {
        matches!(host.package_state(&key.0, &key.1), Some(PackageRuntimeState::Quarantined(_)))
    });
    let report = host.shutdown(Duration::from_secs(20));
    assert_eq!(report.owned_children_remaining, 0);
    assert_eq!(processes_of(&entry), 0);
}

const POSTER: &str = "<canvas width=320 height=200></canvas><img src=logo.png><img src=gone.png>";
const POSTER_COLOUR: [u8; 4] = [30, 80, 220, 255];
/// A page that never gets ready.
const ENDLESS: &str = "<script>for(;;){}</script>";

/// Draws pages where there is no view: [`POSTER`] in its colour and with what it finds beside it, and [`ENDLESS`] never.
struct Painter;

struct Painted(SealedPage);

impl PagePort for Painter {
    fn version(&self) -> String {
        String::from("played")
    }

    fn open_unseen<'a>(&'a self, page: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble> {
        Ok(Box::new(Painted(page)))
    }
}

impl UnseenPage for Painted {
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble> {
        let SealedPage { html, beside, within, stop, .. } = &self.0;
        if **html == *ENDLESS.as_bytes() {
            let end = Instant::now() + *within;
            while !stop.is_cancelled() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(2));
            }
            return Err(PageTrouble::Over);
        }
        assert_eq!(**html, *POSTER.as_bytes());
        assert_eq!(beside.file("logo.png"), Some(("image/png", b"a logo".to_vec())));
        assert_eq!(beside.file("gone.png"), None);
        Ok(PageMeasure { width: 1440.0, height: 900.0, canvas: [Some(320.0), Some(200.0)], undrawn: 1 })
    }

    fn canvas(&mut self, PageSize { width, height }: PageSize) -> Result<Picture, PageTrouble> {
        let rgba = POSTER_COLOUR.repeat((width * height) as usize);
        Ok(Picture { width, height, rgba: rgba.into() })
    }

    fn piece(&mut self, _: u32, _: PageSize) -> Result<Picture, PageTrouble> {
        Err(PageTrouble::Lost(String::from("nobody looks at a page here")))
    }

    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble> {
        Ok(vec![String::from("https:")])
    }
}

/// The engine asks over its pipe for a page of HTML the assistant wrote. It is a picture in the project then, and the
/// receipt says how it was made and what is missing in it. A page the engine takes back ends at once: the start of this
/// one waits for every answer.
#[test]
fn a_page_of_html_an_engine_asks_for_is_a_picture_in_the_project() {
    let runtime = node();
    let root = TempRoot::new("g6-pages", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let workspace = folder.join("home").join("code-puppy");
    let asks = |id: u32, kind: &str, name: &str, html: &str| {
        let page = workspace.join(name);
        let mut request = json!({ "kind": kind, "path": page });
        if kind == "design" {
            request["outputPath"] = json!(page.with_extension("png"));
        }
        let input = json!({
            "caller": { "location": { "directory": workspace }, "sessionID": "ses_1" },
            "checkId": format!("chk_{id}"), "revision": 0, "request": request,
            "sourceSha256": Sha256Digest::hash_bytes(html.as_bytes()).to_hex(),
        });
        json!({
            "type": "codepuppy.document.host.request", "id": id, "sidecarGeneration": 0,
            "request": { "operation": "chromiumRender", "input": input },
        })
    };
    let questions = json!([
        asks(20, "html", "endless.html", ENDLESS),
        asks(21, "design", "poster.html", POSTER),
        { "type": "codepuppy.document.host.cancel", "id": 20, "sidecarGeneration": 0 },
    ]);

    // An installation that makes documents, as far as it is looked at before one is made.
    let app = folder.join("app");
    let entry = app.join("engine/engine.mjs");
    let pinned = std::fs::read_to_string(repo().join("packages/ext/resources/pinned-files.json")).unwrap();
    let launchers = json!({ "schemaVersion": 1, "platform": "darwin-arm64", "pinSet": "0".repeat(64), "files": {} });
    for (path, content) in [
        (workspace.join("endless.html"), ENDLESS.to_owned()),
        (workspace.join("poster.html"), POSTER.to_owned()),
        (workspace.join("logo.png"), String::from("a logo")),
        (entry.clone(), asking_engine(&questions)),
        (entry.with_file_name("ext").join("server.js"), String::new()),
        (entry.with_file_name("pinned-files.json"), pinned),
        (app.join("connector-launchers/runtime.json"), launchers.to_string()),
        (app.join("office-mcp/tools.json"), json!({ "formats": {} }).to_string()),
        (app.join("office-runtime/bin/python3"), String::new()),
        (app.join("document-assets/assets.json"), String::from("{}")),
        (app.join("document-runtime/recalculate.xba"), String::new()),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let config = ManagedEngineConfig {
        install: EngineInstall {
            runtime,
            entry: entry.clone(),
            fence_addon: entry.clone(),
            ext_plugin: Some(entry.with_file_name("ext")),
            office_manifest: app.join("office-mcp/tools.json"),
        },
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    // Before the views of the host, which no thread draws here.
    activator.draw_pages_with(Arc::new(Painter));
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    sign_in(&host, &outside, window, SUBJECT);
    save_own_key(&host, "sk-own");
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "hello engine");
    host.flush_background();
    assert_eq!(host.draft(window), "", "{:?}", host.job_error(window));

    let output = activator.process(EnginePurpose::Interactive).unwrap().output();
    let told = output.iter().filter_map(|line| line.strip_prefix("told "));
    let told: Vec<Value> = told.map(|reply| serde_json::from_str(reply).unwrap()).collect();
    let answer = |id: u32| told.iter().find(|reply| reply["id"] == id).unwrap_or_else(|| panic!("{id}: {output:?}"));
    assert_eq!(answer(20)["value"]["code"], "timeout", "{}", answer(20));
    assert_eq!(answer(21)["value"]["status"], "rendered", "{}", answer(21));
    let receipt = &answer(21)["value"]["receipt"];
    let png = std::fs::read(workspace.join("poster.png")).unwrap();
    let digest = Sha256Digest::hash_bytes(&png);
    assert_eq!(receipt["artifactPath"], json!(workspace.join("poster.png")), "{receipt}");
    assert_eq!((&receipt["artifactSha256"], &receipt["rendererVersion"]), (&json!(digest.to_hex()), &json!("played")));
    let missing =
        ["1 image decode(s) failed", "local reference unavailable: gone.png", "external reference blocked: https:"];
    assert_eq!(receipt["diagnostics"], json!(missing));
    let (request, cancel) = (PreviewRequestId::new(1), CancellationToken::default());
    let picture = decode_picture(&PictureJob { window, request, source_digest: digest, cancel }, &png).unwrap();
    assert_eq!((picture.width, picture.height, &picture.rgba[..4]), (320, 200, &POSTER_COLOUR[..]));
    // Its page is kept with the receipt, where the check of the document looks for both.
    let kept = Path::new(receipt["pages"][0]["path"].as_str().unwrap());
    assert!(kept.starts_with(workspace.join(".document-output/chk_21/0")), "{kept:?}");
    assert_eq!(std::fs::read(kept).unwrap(), png);
    let written: Value = serde_json::from_slice(&std::fs::read(kept.with_file_name("receipt.json")).unwrap()).unwrap();
    assert_eq!(&written, receipt);
    assert_eq!(host.shutdown(Duration::from_secs(20)).owned_children_remaining, 0);
}

/// The pages an engine asks for are drawn in the views of the host that has it.
#[test]
fn a_host_hands_its_engines_the_views_their_pages_are_drawn_in() {
    let (root, outside) = (TempRoot::new("g6-views", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let (roots, seams) = (EngineStorageRoots::IsolatedUnderDataRoot, outside.seams());
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    assert!(outside.engine.page_drawer.get().is_some());
    drop(composed);
}

/// Code of a plugin that does not return, in a real engine process: nothing in there hears that it is to stop, and the
/// whole process stands still. The host ends it, holds the plugin back it was loading, and the next prompt runs in
/// another engine.
#[test]
fn an_engine_process_that_hangs_in_the_code_of_a_plugin_is_ended_and_the_chat_goes_on_in_another() {
    let (root, outside) = (TempRoot::new("g6-hangs", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let (guard, runtime_digest) = (host_code("guard"), Sha256Digest::hash_bytes(b"guard runtime"));
    // It gives a sign of life every tenth of a second and loads the plugin once the folder is there to say so.
    let begin = json!({
        "type": "host-code.begin", "requestId": "begin-1", "packageId": guard["id"], "scopeKey": "",
        "entryId": PLUGIN_ENTRY, "directory": folder,
        "digest": { "kind": "pinned", "runtimeDigest": prefixed(&runtime_digest) },
    });
    let (entry, go, hangs) = (folder.join("engine.mjs"), folder.join("go"), folder.join("hangs"));
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
    let beat = r#"port.postMessage({ type: "engine.heartbeat", refusals: [] })"#;
    assert_eq!(script.matches(beat).count(), 1);
    let loads = format!(
        r#"{beat}
        const {{ existsSync, unlinkSync, writeFileSync }} = await import("node:fs")
        setInterval(() => {beat}, 100)
        setInterval(() => {{
          if (!existsSync({go:?})) return
          unlinkSync({go:?})
          waiting.push({{ left: 1, received: [], answers: {{ resolve: ({{ received }}) => {{
            if (!received[0].result.ok) return
            writeFileSync({hangs:?}, "")
            // It ends by itself when nobody is left to end it, as after a test run that was ended from outside.
            for (const until = Date.now() + 120_000; Date.now() < until;);
            process.exit(1)
          }} }} }})
          port.postMessage({begin})
        }}, 5)"#
    );
    let script = script.replace(beat, &loads);
    let opening = "return server.listen(message.port, message.hostname, () => {";
    assert_eq!(script.matches(opening).count(), 1);
    std::fs::write(&entry, script.replace(opening, &opening.replace("() =>", "async () =>"))).unwrap();
    let install_of = EngineInstall {
        runtime: node(),
        entry: entry.clone(),
        fence_addon: entry.clone(),
        ext_plugin: None,
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install: install_of,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    host.install_package(&install(&guard, false, true)).unwrap();
    let published = std::fs::read(root.compose().runtime_snapshot.path()).unwrap();
    let published: Value = serde_json::from_slice(&published).unwrap();
    let load_target = Path::new(published["packages"][0]["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
    std::fs::create_dir_all(load_target).unwrap();
    std::fs::write(load_target.join("server.mjs"), "export default async () => ({})").unwrap();
    save_own_key(&host, "sk-own");
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    press_send(&host, window, "hello engine");
    host.flush_background();
    assert_eq!(host.draft(window), "", "{:?}", host.job_error(window));
    let engine = activator.process(EnginePurpose::Interactive).unwrap();

    // The time of the host is the test's: a sign of life of the process may come at any look.
    let looks = |times: u32| {
        for _ in 0..times {
            outside.clock.advance_millis(5_000);
            host.poll_background();
        }
    };
    for _ in 0..20 {
        let before = engine.heartbeats();
        poll_until(&host, "a sign of life", |_| engine.heartbeats() > before);
        looks(1);
    }
    assert_eq!((engine.state(), processes_of(&entry)), (RuntimeState::Ready, 1), "an engine that lives is left alone");
    std::fs::write(&go, "").unwrap();
    poll_until(&host, "the plugin that does not return", |_| hangs.exists());
    let silent = engine.heartbeats();
    looks(5);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!((engine.heartbeats(), processes_of(&entry)), (silent, 1));
    looks(2);
    poll_until(&host, "the end of the process", |_| processes_of(&entry) == 0);
    let guard = pid("acme:guard");
    poll_until(&host, "the plugin that is held back", |host| {
        matches!(host.package_state(&guard, &InstallScope::Global), Some(PackageRuntimeState::Quarantined(_)))
    });

    press_send(&host, window, "go on");
    host.flush_background();
    assert_eq!((host.draft(window).as_str(), processes_of(&entry)), ("", 1), "{:?}", host.job_error(window));
    let next = activator.process(EnginePurpose::Interactive).unwrap();
    assert_ne!(next.pid(), engine.pid());
    std::fs::write(&go, "").unwrap();
    poll_until(&host, "the answer to the load", |_| !go.exists());
    let before = next.heartbeats();
    poll_until(&host, "the engine that goes on", |_| next.heartbeats() > before + 3);
    assert_eq!(host.shutdown(Duration::from_secs(20)).owned_children_remaining, 0);
    assert_eq!(processes_of(&entry), 0);
}

/// The server that speaks the engine's protocol, where the turn of a prompt "take your time" ends once
/// the file `go` is there. It prints the last letters of every key it is started with or handed later.
fn patient_engine(go: &Path) -> String {
    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let mut script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
    let go = go.to_str().unwrap();
    for (from, to) in [
        (
            "import * as http from \"node:http\"\n",
            "import * as http from \"node:http\"\nimport { existsSync } from \"node:fs\"\n",
        ),
        ("map((entry) => entry.value))", "map((entry) => entry.value.slice(-5)))"),
        (
            "  const answer = `msg_answer_${session.messages.length}`\n",
            &format!(
                r#"  if (item.payload.text === "take your time" && !existsSync({go:?})) {{
    publish("session.execution.started", {{ sessionID: session.id }}, session)
    const look = setInterval(() => {{
      if (!existsSync({go:?})) return
      clearInterval(look)
      finish(session)
    }}, 5)
    return
  }}
  finish(session)
}}

function finish(session) {{
  const answer = `msg_answer_${{session.messages.length}}`
"#
            ),
        ),
    ] {
        assert_eq!(script.matches(from).count(), 1, "{from}");
        script = script.replace(from, to);
    }
    script
}

/// A window changes the key its provider is called with and sends, while the turn of another window
/// runs. The running engine is handed the key at once, but what it already loaded keeps the earlier one:
/// the turn ends where it runs, and then the prompt goes to an engine that knows only the new key.
#[test]
fn a_key_changed_in_one_window_leaves_the_running_turn_of_another_alone() {
    let runtime = node();
    let (root, outside) = (TempRoot::new("g6-rotate", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    let (entry, go) = (folder.join("engine.mjs"), folder.join("go"));
    std::fs::write(&entry, patient_engine(&go)).unwrap();
    let install = EngineInstall {
        runtime,
        entry: entry.clone(),
        fence_addon: entry.clone(),
        ext_plugin: None,
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let ((first, _rt), (second, _other)) = (open_drawn(&host, Surface::Models), open_drawn(&host, Surface::Models));
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    let process = || activator.process(EnginePurpose::Interactive).unwrap();
    let keys = || -> Vec<String> {
        process()
            .output()
            .iter()
            .filter_map(|line| line.strip_prefix("keys"))
            .map(|keys| keys.trim().to_owned())
            .collect()
    };
    let turn = |host: &DesktopHost, window: WindowId| {
        let session = host.draft_key(window).and_then(|key| key.session)?;
        let snapshot = host.session_snapshot();
        let timeline = snapshot.timeline(&session)?;
        Some((timeline.generation()?, timeline.status().clone()))
    };

    save_own_key(&host, "sk-one-first");
    for window in [first, second] {
        let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        host.models_action(window, ModelsAction::Select(model)).unwrap();
    }
    press_send(&host, first, "take your time");
    let running = |host: &DesktopHost| turn(host, first).filter(|(_, status)| *status != ExecutionStatus::Idle);
    poll_until(&host, "the turn", |host| running(host).is_some() && host.draft(first).is_empty());
    let (earlier, pid) = (running(&host).unwrap().0, process().pid());
    assert_eq!(keys(), ["first"]);

    save_own_key(&host, "sk-two-later");
    press_send(&host, second, "hello engine");
    poll_until(&host, "the key in the running engine", |_| keys() == ["first", "later"]);
    for _ in 0..50 {
        host.poll_background();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!((running(&host).map(|(at, _)| at), process().pid()), (Some(earlier), pid), "the turn goes on");
    assert_eq!(on_its_way(&host, second), ["hello engine"], "nothing of it was sent yet");
    assert_eq!(processes_of(&entry), 1);

    std::fs::write(&go, "").unwrap();
    let ended = Some((earlier, ExecutionStatus::Idle));
    poll_until(&host, "the end of the first turn where it ran", |host| turn(host, first) == ended);
    poll_until(&host, "the turn of the second window", |host| {
        turn(host, second).is_some_and(|(at, status)| at > earlier && status == ExecutionStatus::Idle)
    });
    assert_eq!((host.draft(second).as_str(), keys()), ("", vec![String::from("later")]));
    assert_ne!(process().pid(), pid);
    assert_eq!(host.shutdown(Duration::from_secs(20)).owned_children_remaining, 0);
    assert_eq!(processes_of(&entry), 0);
}

/// A cloud dispatch an engine of the current account (after any already-started one) asks the host for.
fn dispatch_for(host: &DesktopHost, outside: &Outside) -> (AskingEngine, SidecarInbound) {
    let id = || String::from("id");
    let call = CloudCallContext {
        directory: id(),
        session_id: String::from("ses_1"),
        agent: id(),
        call_id: id(),
        message_id: id(),
    };
    let input = JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap();
    let account_epoch = host.account_snapshot().unwrap().epoch;
    let generation = EngineGeneration::new(outside.engine.starts.lock().unwrap().len() as u64 + 1);
    let engine = AskingEngine { generation, account_epoch, fence: None };
    (engine, SidecarInbound::CloudCall(CloudCallRequest { call, tool: CloudCallTool::CloudDispatch, input }))
}

/// The engine asked the cloud, which has not answered, and the user clears the data root. The answer
/// belongs to a run of before the clear: the clear waits for it and removes what it recorded, and one
/// that does not come in time stops the clear with everything still there.
#[test]
fn a_cloud_answer_an_engine_still_waits_for_never_writes_into_a_cleared_data_root() {
    let (root, outside) = (TempRoot::new("g6-late", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Settings);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    sign_in(&host, &outside, window, SUBJECT);
    // What the sign-in reads by itself is over.
    host.flush_background();
    let pending_runs = root.compose().cloud_state.path(CloudStateFile::PendingRuns);
    let recorded = || std::fs::read_to_string(&pending_runs).unwrap_or_default().contains("request");

    std::thread::scope(|scope| {
        let ask = |answers: SidecarAnswers, (engine, asked)| scope.spawn(move || answers.answer(&engine, &asked));
        let cloud = outside.http.hold();
        outside.http.answer(202, &json!({ "schema_version": 1, "job_id": "job_1", "status": "queued" }));
        let late = ask(host.sidecar_answers(), dispatch_for(&host, &outside));
        cloud.wait_entered(1);
        assert!(recorded(), "a dispatch is recorded before it leaves");

        // Whoever does not get the answer in time is told so, and nothing went.
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        poll_until(&host, "the end of its patience", |host| {
            !matches!(host.clear_phase(), ClearPhase::Quiescing { .. })
        });
        assert!(host.job_error(window).is_some() && recorded());
        assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());

        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            host.poll_background();
            assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { .. }), "{:?}", host.clear_phase());
            assert!(recorded(), "nothing goes while an answer may still be written");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Whoever asks now is not served: its engine ends with the clear.
        let (engine, asked) = dispatch_for(&host, &outside);
        assert!(host.sidecar_answers().answer(&engine, &asked).is_none());
        assert_eq!(cloud.entered(), 1, "and nothing left for it");

        cloud.open();
        assert!(matches!(late.join().unwrap(), Some(HostReply::CloudCall(_))));
        assert_eq!(cloud.overstayed(), 0);
        poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    });
    host.flush_background();
    assert!(!recorded(), "{:?}", std::fs::read_to_string(&pending_runs));
    assert_eq!(host.cloud_snapshot().map(|runs| runs.pending.len()), Some(0));

    // The host answers again, for the account that signs in next.
    let (engine, asked) = dispatch_for(&host, &outside);
    assert!(matches!(host.sidecar_answers().answer(&engine, &asked), Some(HostReply::CloudCall(_))));
}

/// A `codepuppy.cloud.call.cancel` frame sent by a managed engine over the real sidecar pipe reaches
/// `EngineDesk::receive` and stops the retry pause of that frame at 1 POST, keeping the already-sent
/// run in `PendingRuns` as `outcome-unknown`.
#[test]
fn a_cloud_call_cancel_frame_over_the_real_pipe_stops_waiting_at_one_post() {
    let runtime = node();
    let root = TempRoot::new("g6-cloud-cancel", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let folder = std::fs::canonicalize(&outside.folder.path).unwrap();
    // The engine takes its call back once this is there: the first attempt was sent.
    let is_sent = folder.join("is-sent");

    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
    let script = format!("import * as fs from 'node:fs'\n{script}");
    let ready = r#"port.postMessage({ type: "ready", prewarmOutcome: "ready", prewarmMs: 1 })"#;
    assert_eq!(script.matches(ready).count(), 1);
    let call_msg = json!({
        "type": "codepuppy.cloud.call",
        "id": 81,
        "tool": "cloud_dispatch",
        "input": { "kind": "code-review" },
        "call": {
            "directory": folder,
            "sessionID": "ses_cancel",
            "agent": "build",
            "callID": "call_cancel_81",
            "messageID": "msg_cancel_81",
        },
    });
    let asks = format!(
        r#"if (Object.keys(started.credentials ?? {{}}).length === 0) {{
          {ready}
        }} else {{
          const answers = Promise.withResolvers()
          waiting.push({{ left: 1, received: [], answers }})
          port.postMessage({call_msg})
          const watch = setInterval(() => {{
            if (fs.existsSync({})) {{
              clearInterval(watch)
              port.postMessage({{ type: "codepuppy.cloud.call.cancel", id: 81 }})
            }}
          }}, 1)
          answers.promise.then(({{ received }}) => {{
            clearInterval(watch)
            received.forEach((reply) => console.log("told", JSON.stringify(reply)))
            {ready}
          }})
        }}"#,
        json!(is_sent)
    );
    let entry = folder.join("cancel-engine.mjs");
    std::fs::write(&entry, script.replace(ready, &asks)).unwrap();
    std::fs::create_dir_all(folder.join("ext")).unwrap();
    std::fs::write(folder.join("ext/server.js"), "").unwrap();

    let install_of = EngineInstall {
        runtime,
        entry: entry.clone(),
        fence_addon: entry.clone(),
        ext_plugin: Some(folder.join("ext")),
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig {
        install: install_of,
        home: Some(folder.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let seams = HostSeams { engine: Some(activator.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    sign_in(&host, &outside, window, SUBJECT);
    save_own_key(&host, "sk-own");
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    host.flush_background();

    // Attempt 1 returns 500 so the domain enters the 250ms retry pause; without `EngineDesk::receive`
    // forwarding `CloudCallCancelled`, attempt 2 would fire and return 202 `job_unstopped`.
    outside.http.answer(500, &json!({}));
    outside.http.answer(202, &json!({ "schema_version": 1, "job_id": "job_unstopped", "status": "queued" }));
    let is_dispatch = |request: &SentRequest| request.url.ends_with("/v1/cloud/jobs");
    let http = Arc::clone(&outside.http);
    let tells = std::thread::spawn(move || {
        let limit = Instant::now() + Duration::from_secs(30);
        while !http.sent().iter().any(is_dispatch) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::fs::write(is_sent, "").unwrap();
    });
    press_send(&host, window, "hello engine");
    host.flush_background();
    tells.join().unwrap();
    assert_eq!(host.draft(window), "", "{:?}", host.job_error(window));

    let process = activator.process(EnginePurpose::Interactive).unwrap();
    let told: Vec<Value> = process
        .output()
        .iter()
        .filter_map(|line| line.strip_prefix("told "))
        .map(|reply| serde_json::from_str(reply).unwrap())
        .collect();
    assert_eq!(told.len(), 1, "{:?}", process.output());
    assert_eq!(told[0]["ok"], json!(false), "{}", told[0]);
    assert_eq!(told[0]["failure"]["certainty"], json!("outcome-unknown"), "{}", told[0]);
    let dispatches: Vec<_> = outside.http.sent().into_iter().filter(is_dispatch).collect();
    assert_eq!(dispatches.len(), 1, "real pipe cancel frame must stop waiting before attempt 2: {dispatches:?}");
    assert_eq!(host.cloud_snapshot().unwrap().pending.len(), 1);
    assert_eq!(host.shutdown(Duration::from_secs(20)).owned_children_remaining, 0);
}

/// A listener on this computer's loopback, one per proxy, that accepts and answers nobody.
#[derive(Default)]
struct LoopbackPorts(Mutex<Vec<(Arc<EgressProxyHost>, TcpListener)>>);

impl EgressListener for LoopbackPorts {
    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening> {
        assert_eq!(proxy.current_fence(), fence, "the proxy knows the engine before it serves it");
        let mut ports = self.0.lock().unwrap();
        if let Some((_, open)) = ports.iter().find(|(served, _)| Arc::ptr_eq(served, proxy)) {
            return Ok(open.local_addr().unwrap().port());
        }
        let open = TcpListener::bind("127.0.0.1:0").map_err(|_| NotListening)?;
        let port = open.local_addr().unwrap().port();
        ports.push((Arc::clone(proxy), open));
        Ok(port)
    }
}

/// The engine is told of exactly the proxy its fence lets it reach, and that one listens before the
/// engine is started. It is also told the name its data root really has, the only one the extension
/// takes.
#[test]
fn the_fence_and_the_engine_know_the_same_listening_proxy() {
    let (root, outside) = (TempRoot::new("g6-egress", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let app = root.path.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let file = |name: &str| {
        std::fs::write(app.join(name), "").unwrap();
        app.join(name)
    };
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(file("node")),
        entry: file("sidecar.js"),
        fence_addon: file("codepuppy_fence.node"),
        ext_plugin: None,
        office_manifest: file("tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(app.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let listener = Arc::new(LoopbackPorts::default());
    let seams =
        HostSeams { engine: Some(activator.clone()), egress_listener: Some(listener.clone()), ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    assert!(listener.0.lock().unwrap().is_empty(), "composing opens no port");

    // U-28: there is one engine and one proxy, whatever the engine is needed for.
    let primary = egress.proxy();
    let engine = composed.environment.engine.clone().unwrap();
    let _host = composed.desktop_host(outside.config());
    let run = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
    let keys = [EngineDemand::user("test"), run].map(|demand| engine.key(demand.purpose).unwrap());
    assert_eq!(keys[0], keys[1], "an automation run asks for an engine of its own");

    let start = |epoch, generation| EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: AccountEpoch::new(epoch),
        generation: EngineGeneration::new(generation),
        cancel: CancelFlag::default(),
    };
    let ways_out = |spec: &ManagedEngineSpec| -> Option<Vec<String>> {
        let lines = spec.seatbelt_profile.as_ref()?.lines().filter(|line| line.contains("allow network-outbound"));
        Some(lines.map(str::to_owned).collect())
    };
    let (mut ports, mut credentials) = (Vec::new(), Vec::new());
    // The engine and the one that takes its place.
    for generation in [2, 3] {
        let spec = activator.spec(&start(1, generation)).unwrap();
        let port = spec.bootstrap.egress_proxy_port.expect("the engine is told where its proxy is");
        TcpStream::connect(("127.0.0.1", port)).expect("the proxy accepts before the engine starts");
        // The temporary folder of macOS is reached through a link; the engine is told the folder it
        // leads to, in the spelling the platform uses for real paths.
        let (given, real) = (Path::new(&spec.bootstrap.paths.global_root), directory_identity(&root.path).unwrap());
        assert_eq!(directory_identity(given).unwrap(), real);
        assert_eq!(given, real.canonical);
        if host_target() == HostTarget::MacOs {
            let only = format!("(allow network-outbound (remote ip \"localhost:{port}\"))");
            assert_eq!(ways_out(&spec), Some(vec![only]), "the fence opens that port and no other");
        }
        assert_eq!(primary.current_fence().engine_generation, EngineGeneration::new(generation));
        ports.push(port);
        credentials.push(spec.egress_credential.expect("the engine is given what its proxy asks for"));
    }
    assert_eq!(ports[0], ports[1], "the next engine finds the same port");
    assert_ne!(credentials[0], credentials[1], "each engine has a credential of its own");

    // A start the account left behind takes nothing back.
    egress.account_changed(AccountEpoch::new(2));
    let late = activator.spec(&start(1, 5)).unwrap_err();
    assert_eq!(late.code.as_str(), "engine-start-superseded");
    assert_eq!(primary.current_fence().account_epoch, AccountEpoch::new(2));
}

/// Every destination is the server of the test: nothing leaves this computer.
struct ToTestServer {
    upstream: TcpListener,
    dialled: Mutex<Vec<String>>,
}

impl EgressDialer for ToTestServer {
    fn dial(&self, target: &EgressTarget, _: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
        self.dialled.lock().unwrap().push(target.authority());
        TcpStream::connect(self.upstream.local_addr().unwrap()).map_err(|_| DialFailure::Unreachable)
    }
}

/// Asks the proxy of `out` for `authority`.
fn connect(out: &WayOut, authority: &str) -> TcpStream {
    let mut client = TcpStream::connect(("127.0.0.1", out.port)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let bearer = out.credential.expose_secret();
    write!(client, "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n")
        .unwrap();
    client
}

/// The first line the proxy answers `client`, up to its status.
fn proxied(client: &mut TcpStream, dialer: &ToTestServer) -> String {
    let mut head = [0; 12];
    client.read_exact(&mut head).unwrap_or_else(|error| panic!("{error} after {:?}", dialer.dialled));
    String::from_utf8(head.to_vec()).unwrap()
}

/// Has `window` install the remote connector `name`, for `project` or for all of them. Returns its package and its
/// entry there.
fn install_connector(
    host: &DesktopHost,
    window: WindowId,
    (name, url): (&str, &str),
    project: Option<ProjectId>,
) -> (ItemRef, String) {
    let servers = json!({ "mcpServers": { name: { "type": "http", "url": url } } });
    let plugin = convert(&format!("/tmp/{name}.json"), LocalFile::Servers(servers)).unwrap();
    let definition = plugin.definition.clone();
    let text = |at: &str| definition.pointer(at).unwrap().as_str().unwrap().to_owned();
    let scope = project.map_or(InstallScope::Global, |project_id| InstallScope::Project { project_id });
    let item = ItemRef { id: PackageId::new(text("/id")).unwrap(), scope: scope.clone() };
    let is_done = |host: &DesktopHost| host.pending_background_jobs() == 0;
    host.import_plugin(window, plugin, scope).unwrap();
    poll_until(host, "the question whether to install it", is_done);
    host.customization_action(window, CustomizationAction::AllowConsent(item.clone())).unwrap();
    poll_until(host, "it is installed", is_done);
    assert_eq!(host.job_error(window), None);
    (item, text("/entries/0/id"))
}

/// The proxy of Production knows the engine it was opened for by the credential that engine was
/// started with, for as long as the account is the same. The engine reaches what the user or the
/// application set up without a question; everything else waits for a card.
#[test]
fn an_engine_leaves_through_production_with_its_own_credential_and_the_user_is_asked_about_the_rest() {
    let (root, outside) = (TempRoot::new("g6-way-out", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let dialer = Arc::new(ToTestServer { upstream, dialled: Mutex::default() });
    let (ids, policy) = (Arc::new(SequentialIdMint::default()), root.compose().policy);
    let desk = EgressDesk::new(policy, outside.clock.clone(), ids, dialer.clone(), [1; 16]);
    let process_endpoints = ProcessEndpointOverrides {
        platform: Some("https://platform.example.test".into()),
        ..ProcessEndpointOverrides::default()
    };
    let seams = HostSeams { egress_listener: Some(desk), process_endpoints, ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    let custom = json!({ "v": 1, "providers": [
        { "id": "relay", "name": "Relay", "compat": "openai", "baseURL": "https://relay.example.test:8443/v1",
          "models": ["m"] },
        { "id": "home", "name": "Home", "compat": "openai", "baseURL": "https://192.168.1.50:8443/v1",
          "models": ["m"] },
    ] });
    let write = |path: &Path, document: &Value| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, document.to_string()).unwrap();
    };
    let composition = composed.composition.clone();
    write(composition.custom_providers.path(), &custom);
    let host = composed.desktop_host(outside.config());
    let (window, mut rt) = open_drawn(&host, Surface::Conversation);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    install_connector(&host, window, ("notes", "https://notes.example.test/mcp"), None);
    install_connector(&host, window, ("own", "https://100.80.1.2/mcp"), None);
    host.open_chat_session(window, Some(SessionId::new("ses_net").unwrap())).unwrap();

    let generation = egress.proxy().current_fence().engine_generation;
    let way_out = |epoch: AccountEpoch| {
        let (purpose, cancel) = (EnginePurpose::Interactive, CancelFlag::default());
        egress.way_out(&EngineStart { purpose, account_epoch: epoch, generation, cancel }).unwrap().unwrap()
    };
    let status = |client: &mut TcpStream| proxied(client, &dialer);
    let engine = way_out(host.account_snapshot().unwrap().epoch);
    // Two of them are in the user's own network.
    let set_up = [
        "registry.npmjs.org:443",
        "platform.example.test:443",
        "relay.example.test:8443",
        "192.168.1.50:8443",
        "notes.example.test:443",
        "100.80.1.2:443",
    ];
    for authority in set_up {
        assert_eq!(status(&mut connect(&engine, authority)), "HTTP/1.1 200", "{authority}");
    }
    assert_eq!(*dialer.dialled.lock().unwrap(), set_up);
    host.poll_background();
    assert!(host.pending_approvals().is_empty(), "nobody was asked about what was set up");

    // The same hosts on another port were not set up, nor was anything else. In that network nobody is asked.
    assert_eq!(status(&mut connect(&engine, "192.168.1.50:443")), "HTTP/1.1 403");
    let mut held = connect(&engine, "relay.example.test:443");
    poll_until(&host, "the card of the held connection", |host| host.pending_approvals().len() == 1);
    assert_eq!(dialer.dialled.lock().unwrap().len(), set_up.len(), "nothing is dialled before the answer");
    refresh(&mut rt);
    host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce)).unwrap();
    assert_eq!(status(&mut held), "HTTP/1.1 200");

    let guessed = WayOut { credential: Redacted::new("0".repeat(64)), ..engine.clone() };
    assert_eq!(status(&mut connect(&guessed, set_up[0])), "HTTP/1.1 407");
    egress.account_changed(AccountEpoch::new(9));
    assert_eq!(status(&mut connect(&engine, set_up[0])), "HTTP/1.1 407", "its account is gone");
}

/// What a connector may reach every command may, so a connector opens a way only as long as it is on and somebody
/// works in its project. A connection from before is no way around that (scene `pooled`, net:AC-18); one to a site the
/// user allowed does not depend on any connector.
#[test]
fn a_connector_opens_the_way_to_its_service_only_while_it_is_on_and_its_project_is_open() {
    let (root, outside) = (TempRoot::new("g6-ways", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let dialer = Arc::new(ToTestServer { upstream, dialled: Mutex::default() });
    let (ids, policy) = (Arc::new(SequentialIdMint::default()), root.compose().policy);
    let desk = EgressDesk::new(policy, outside.clock.clone(), ids, dialer.clone(), [1; 16]);
    let seams = HostSeams { egress_listener: Some(desk), ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, mut rt) = open_drawn(&host, Surface::Conversation);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    host.open_chat_session(window, Some(SessionId::new("ses_net").unwrap())).unwrap();
    let out = egress.terminals_way_out().unwrap().unwrap();
    // All of them are in the user's own network, where nobody is asked: what is not known is refused.
    let reaches = |authority: &str| {
        host.poll_background();
        proxied(&mut connect(&out, authority), &dialer) == "HTTP/1.1 200"
    };
    // A command can keep its connection for as long as it likes and use it again.
    let keeps = |authority: &str| {
        let mut client = connect(&out, authority);
        assert_eq!(proxied(&mut client, &dialer), "HTTP/1.1 200");
        client
    };
    let ends_within = |client: &mut TcpStream, seconds: u64| {
        client.set_read_timeout(Some(Duration::from_secs(seconds))).unwrap();
        let ended = client.read_to_end(&mut Vec::new());
        ended.err().is_none_or(|error| error.kind() == std::io::ErrorKind::ConnectionReset)
    };
    let act = |action: CustomizationAction| {
        host.customization_action(window, action).unwrap();
        poll_until(&host, "it is done", |host| host.pending_background_jobs() == 0);
    };

    // The user allowed this one for a command, before there was a connector for the same service.
    let crm = "crm.example.test:443";
    let mut allowed = connect(&out, crm);
    poll_until(&host, "the card of the held connection", |host| host.pending_approvals().len() == 1);
    refresh(&mut rt);
    host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce)).unwrap();
    assert_eq!(proxied(&mut allowed, &dialer), "HTTP/1.1 200");
    let (of_crm, _) = install_connector(&host, window, ("crm", "https://crm.example.test/mcp"), None);

    let (item, part) = install_connector(&host, window, ("notes", "https://192.168.1.50:8443/mcp"), None);
    install_connector(&host, window, ("mail", "https://192.168.1.70:8443/mcp"), None);
    let (notes, mut mail) = ("192.168.1.50:8443", keeps("192.168.1.70:8443"));
    let mut kept = keeps(notes);
    act(CustomizationAction::ToggleEnabled { item: item.clone(), enabled: false });
    assert!(!reaches(notes), "its package is off");
    assert!(ends_within(&mut kept, 5), "nor over a connection from before");
    act(CustomizationAction::ToggleEnabled { item: item.clone(), enabled: true });
    let mut kept = keeps(notes);
    act(CustomizationAction::TogglePart { item: item.clone(), part: part.clone(), enabled: false });
    assert!(!reaches(notes) && ends_within(&mut kept, 5), "it is off by itself");
    act(CustomizationAction::TogglePart { item: item.clone(), part, enabled: true });
    let mut kept = keeps(notes);
    act(CustomizationAction::Uninstall(item));
    assert!(!reaches(notes) && ends_within(&mut kept, 5), "it is gone");
    assert!(!ends_within(&mut mail, 1), "the other one goes on");
    act(CustomizationAction::Uninstall(of_crm));
    assert!(!ends_within(&mut allowed, 1) && reaches(crm), "the user allowed the site itself");

    let (project, directory) = {
        let [open] = &host.workspaces_snapshot().open[..] else { panic!("one folder is open") };
        (open.project.clone(), host.chat(window).unwrap().directory)
    };
    install_connector(&host, window, ("shop", "https://192.168.1.60:8443/mcp"), Some(project.clone()));
    let shop = "192.168.1.60:8443";
    assert!(!reaches(shop), "nobody trusts its project yet");
    // Only what the page has looked at can be trusted.
    host.set_surface(window, Surface::Customization);
    host.poll_background();
    poll_until(&host, "the look at the project", |host| host.pending_background_jobs() == 0);
    act(CustomizationAction::GrantProjectTrust(project));
    let mut kept = keeps(shop);
    let elsewhere = TempRoot::new("g6-ways-other", BuildChannel::Dev);
    std::fs::create_dir_all(&elsewhere.path).unwrap();
    let opens = |path: &str| {
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path: path.to_owned() }).unwrap();
        poll_until(&host, "the folder", |host| {
            host.pending_background_jobs() == 0 && host.chat(window).is_some_and(|chat| chat.directory.as_str() == path)
        });
    };
    let other = std::fs::canonicalize(&elsewhere.path).unwrap();
    opens(other.to_str().unwrap());
    assert!(!reaches(shop) && ends_within(&mut kept, 5), "nobody works in its project any more");
    opens(directory.as_str());
    assert!(reaches(shop));
    assert!(host.pending_approvals().is_empty());
}

/// What the user allowed the engines and the terminals to reach is part of what a data clear takes. The
/// proxies outlive it: the next connection to the same place is held for a card of its own.
#[test]
fn a_destination_allowed_before_a_data_clear_is_asked_about_again_after_it() {
    const ALWAYS: &str = "docs.example.test:443";
    // Allowed for good, a site is allowed with every name below it: this is another one.
    const ONCE: &str = "files.elsewhere.test:443";
    let (root, outside) = (TempRoot::new("g6-sites", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let dialer = Arc::new(ToTestServer { upstream, dialled: Mutex::default() });
    let (ids, policy) = (Arc::new(SequentialIdMint::default()), root.compose().policy);
    let desk = EgressDesk::new(policy, outside.clock.clone(), ids, dialer.clone(), [1; 16]);
    let seams = HostSeams { egress_listener: Some(desk.clone()), ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, mut rt) = open_drawn(&host, Surface::Conversation);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);

    // How the engine of the current account and the terminals leave now. The conversation is opened
    // first: it is read from an engine, and an engine that starts has a way out of its own.
    let ways_out = || {
        host.open_chat_session(window, Some(SessionId::new("ses_net").unwrap())).unwrap();
        poll_until(&host, "the conversation", |host| host.pending_background_jobs() == 0);
        let generation = egress.proxy().current_fence().engine_generation;
        let account_epoch = host.account_snapshot().unwrap().epoch;
        let (purpose, cancel) = (EnginePurpose::Interactive, CancelFlag::default());
        let engine = egress.way_out(&EngineStart { purpose, account_epoch, generation, cancel }).unwrap().unwrap();
        (engine, egress.terminals_way_out().unwrap().unwrap())
    };
    // Connects, answers the one card that asks about it and returns what the proxy says then.
    let mut asked = |out: &WayOut, authority: &str, answer: ApprovalAnswer| {
        let mut held = connect(out, authority);
        poll_until(&host, "the card of the held connection", |host| {
            host.pending_approvals().iter().any(|card| card.title == authority)
        });
        refresh(&mut rt);
        host.conversation_action(window, ConversationAction::AnswerApproval(answer)).unwrap();
        proxied(&mut held, &dialer)
    };
    let (engine, terminal) = ways_out();
    assert_eq!(asked(&engine, ALWAYS, ApprovalAnswer::AllowAlways), "HTTP/1.1 200");
    assert_eq!(asked(&terminal, ONCE, ApprovalAnswer::AllowOnce), "HTTP/1.1 200");
    for (out, authority) in [(&engine, ALWAYS), (&terminal, ALWAYS), (&terminal, ONCE)] {
        assert_eq!(proxied(&mut connect(out, authority), &dialer), "HTTP/1.1 200", "{authority} is not asked twice");
    }
    let dialled = dialer.dialled.lock().unwrap().len();

    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    assert_eq!(desk.sites().unwrap(), []);
    for earlier in [&engine, &terminal] {
        assert_eq!(proxied(&mut connect(earlier, ALWAYS), &dialer), "HTTP/1.1 407", "it is known no more");
    }
    let (engine, terminal) = ways_out();
    assert_eq!(asked(&engine, ALWAYS, ApprovalAnswer::Deny), "HTTP/1.1 403");
    assert_eq!(asked(&terminal, ALWAYS, ApprovalAnswer::Deny), "HTTP/1.1 403");
    assert_eq!(asked(&terminal, ONCE, ApprovalAnswer::Deny), "HTTP/1.1 403");
    assert_eq!(dialer.dialled.lock().unwrap().len(), dialled, "nothing left on an answer of before the clear");
}

/// A data clear pressed in a window empties the data root and reads every domain again without the
/// thread that draws the windows ever touching the disk.
#[test]
fn a_pressed_data_clear_does_none_of_its_file_work_on_the_thread_that_draws() {
    let (root, outside) = (TempRoot::new("g6-clear", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let host = outside.start(&root);
    let (window, rt) = open_drawn(&host, Surface::Settings);
    let rt = RefCell::new(rt);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    sign_in(&host, &outside, window, SUBJECT);
    // A database, a document, and what the account brought along.
    let guard = host_code("guard");
    host.install_package(&install(&guard, false, true)).unwrap();
    host.settings_action(window, SettingsAction::SetFontSize(17)).unwrap();
    host.flush_background();
    let entries = || std::fs::read_dir(&root.path).map_or(0, Iterator::count);
    assert!(entries() > 2 && host.package_state(&pid("acme:guard"), &InstallScope::Global).is_some());
    let on_frame = || host.runtime_diagnostics().frame().blocking_io();
    let before = on_frame();

    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    poll_until(&host, "the clear", |host| {
        rt.borrow_mut().frame(0.0);
        matches!(host.clear_phase(), ClearPhase::Completed { .. })
    });
    poll_until(&host, "what the pages read again", |host| host.pending_background_jobs() == 0);
    assert_eq!(on_frame(), before, "the thread that draws did none of it");
    assert_eq!(entries(), 0);
    let taken = codepuppy_platform::claim_root(&root.path).unwrap();
    assert!(taken.is_none(), "another process may have the data root since it was cleared");
    assert_eq!(host.package_state(&pid("acme:guard"), &InstallScope::Global), None);
    assert!(host.settings_snapshot().ui.is_none_or(|ui| ui.value.appearance.font_size != 17));
    assert_eq!(account_of(&host), None);
}

/// The terminal of Production is a real shell in the folder it was opened in: it writes there, and it
/// leaves this computer through the policy proxy. Where the system can fence it, it does not write in
/// the data root and cannot read the credentials there. A data clear ends it and the next one opens.
#[test]
fn a_terminal_works_in_its_folder_behind_the_policy_proxy_and_opens_again_after_a_clear() {
    let (root, outside) = (TempRoot::new("g6-terminal", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let hangs_up = upstream.try_clone().unwrap();
    std::thread::spawn(move || while hangs_up.accept().is_ok() {});
    let dialer = Arc::new(ToTestServer { upstream, dialled: Mutex::default() });
    let (ids, policy) = (Arc::new(SequentialIdMint::default()), root.compose().policy);
    let desk = EgressDesk::new(policy, outside.clock.clone(), ids, dialer.clone(), [1; 16]);
    let seams = HostSeams { egress_listener: Some(desk), ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    let pty = composed.environment.pty.clone().expect("Production runs terminals");
    let layout = &composed.composition.layout;
    let secret = layout.path(LayoutKey::Credentials).join("kept.json");
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(&secret, "seen=secret.").unwrap();

    let run = |lease: u64, script: &str| -> String {
        let lease = ResourceLease {
            lease_id: LeaseId::new(lease),
            owner: LeaseOwner::Application,
            generation: LeaseGeneration::new(1),
        };
        let spec = PtySessionSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            working_dir: outside.folder.path.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            size: PtySize { columns: 200, rows: 24 },
        };
        let session = pty.open(&lease, &spec).unwrap();
        let (mut text, until) = (String::new(), Instant::now() + Duration::from_secs(20));
        while !text.contains("done=1.") {
            assert!(Instant::now() < until, "{text}");
            for chunk in pty.take_output(session).unwrap() {
                text.push_str(&String::from_utf8_lossy(&chunk.bytes));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        text
    };
    let stray = layout.root().join("stray");
    let text = run(
        1,
        &format!(
            "echo here > note; echo there > '{}'; cat '{}'; curl -sS -m 10 https://registry.npmjs.org/; echo done=1.; sleep 60",
            stray.display(),
            secret.display(),
        ),
    );
    assert_eq!(std::fs::read_to_string(outside.folder.path.join("note")).unwrap(), "here\n", "{text}");
    if cfg!(target_os = "macos") {
        assert!(!stray.exists() && !text.contains("seen=secret."), "{text}");
    }
    assert_eq!(*dialer.dialled.lock().unwrap(), ["registry.npmjs.org:443"], "{text}");

    assert_eq!(pty.shutdown(Instant::now() + Duration::from_secs(30)), 0);
    run(2, "echo done=1.");
    assert_eq!(pty.shutdown(Instant::now() + Duration::from_secs(30)), 0);
}

/// What the policy lets through goes on the way the user has set up: with the proxy of theirs, which looks the
/// names up, for the engine and what it starts as for a terminal. Only a process of its own can have the
/// variables of one, so the test starts itself again.
#[test]
fn an_engine_and_a_terminal_leave_through_the_proxy_of_the_user() {
    let name = "an_engine_and_a_terminal_leave_through_the_proxy_of_the_user";
    const INNER: &str = "CODEPUPPY_G6_BEHIND_A_PROXY";
    if std::env::var_os(INNER).is_none() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (tell, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let mut first = String::new();
                let mut head = BufReader::new(&client);
                head.read_line(&mut first).ok();
                while head.read_line(&mut String::new()).is_ok_and(|count| count > 2) {}
                tell.send(first.trim_end().to_owned()).ok();
                (&client).write_all(b"HTTP/1.1 200 OK\r\n\r\n").ok();
            }
        });
        let mut inner = std::process::Command::new(std::env::current_exe().unwrap());
        for variable in ["ALL_PROXY", "all_proxy", "https_proxy", "NO_PROXY", "no_proxy"] {
            inner.env_remove(variable);
        }
        let ran = inner.args(["--exact", name, "--nocapture"]).env(INNER, "1").env("HTTPS_PROXY", address).output();
        let ran = ran.unwrap();
        let said = [ran.stdout, ran.stderr].map(|said| String::from_utf8_lossy(&said).into_owned()).concat();
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
        let heard: Vec<String> = heard.try_iter().collect();
        assert_eq!(heard, ["CONNECT relay.invalid:443 HTTP/1.1"; 2], "the engine, then the terminal: {said}");
        return;
    }
    let (root, outside) = (TempRoot::new("g6-user-proxy", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    // Only the way out is that of this computer: its key store and its browser are not touched.
    let way_out = HostSeams::system(&root.layout(), CountingEngine::managed(), |_| None).unwrap().egress_listener;
    let seams = HostSeams { egress_listener: way_out, ..outside.seams() };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, root.claim()).unwrap();
    let relay = json!({ "v": 1, "providers": [
        { "id": "relay", "name": "Relay", "compat": "openai", "baseURL": "https://relay.invalid/v1", "models": ["m"] },
    ] });
    let set_up = composed.composition.custom_providers.path();
    std::fs::create_dir_all(set_up.parent().unwrap()).unwrap();
    std::fs::write(set_up, relay.to_string()).unwrap();
    let egress = composed.environment.egress.clone().unwrap();
    let fence = egress.proxy().current_fence();
    let start = EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: fence.account_epoch,
        generation: fence.engine_generation,
        cancel: CancelFlag::default(),
    };
    let mut engine = connect(&egress.way_out(&start).unwrap().unwrap(), "relay.invalid:443");
    let mut answer = [0; 12];
    engine.read_exact(&mut answer).unwrap();
    assert_eq!(String::from_utf8_lossy(&answer), "HTTP/1.1 200");

    let pty = composed.environment.pty.clone().unwrap();
    let lease = ResourceLease {
        lease_id: LeaseId::new(1),
        owner: LeaseOwner::Application,
        generation: LeaseGeneration::new(1),
    };
    let script = "curl -s -m 10 -w 'proxy said %{http_connect}.' https://relay.invalid/; sleep 60";
    let spec = PtySessionSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        working_dir: outside.folder.path.clone(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        size: PtySize { columns: 200, rows: 24 },
    };
    let session = pty.open(&lease, &spec).unwrap();
    let (mut text, until) = (String::new(), Instant::now() + Duration::from_secs(20));
    while !text.contains("proxy said 200.") {
        assert!(Instant::now() < until, "{text}");
        for chunk in pty.take_output(session).unwrap() {
            text.push_str(&String::from_utf8_lossy(&chunk.bytes));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(pty.shutdown(Instant::now() + Duration::from_secs(10)), 0);
}

/// Production asks the published catalog once after its start, whatever page is open. Where that reached nobody the
/// Customization Center asks again as it opens, and says why it has none when the user presses for it and not before. It
/// signs in to connectors on the engine.
#[test]
fn the_customization_center_asks_the_published_catalog_as_it_opens() {
    let (root, outside) = (TempRoot::new("g6-catalog", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, outside.seams(), root.claim())
            .unwrap();
    let services = composed.environment.customization.clone().expect("Production serves the Customization Center");
    assert!(services.authorizer.is_some() && services.launcher.is_some());
    let host = composed.desktop_host(outside.config());
    assert_eq!(host.pending_background_jobs(), 0, "nothing is asked before the first frame");
    let (window, _rt) = open_drawn(&host, Surface::Workspace);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    let web = HostEnvironment::registry().unwrap();
    let web = web.entry(EnvironmentTier::Prod).unwrap().direct.web.as_str().trim_end_matches('/').to_owned();
    let first = format!("{web}/catalog/v2/channels/trust.json");
    let asked = || outside.http.public.lock().unwrap().iter().filter(|sent| sent.url == first).count();
    poll_until(&host, "the look of the start", |host| asked() == 1 && host.pending_background_jobs() == 0);
    host.set_surface(window, Surface::Customization);
    poll_until(&host, "the page's own look", |host| asked() == 2 && host.pending_background_jobs() == 0);
    assert_eq!(host.job_error(window), None, "nobody pressed anything");

    host.customization_action(window, CustomizationAction::RefreshCatalog).unwrap();
    poll_until(&host, "the refresh", |host| host.pending_background_jobs() == 0);
    assert_eq!((asked(), outside.http.sent()), (3, vec![]));
    let failure = host.job_error(window);
    let unreachable = matches!(failure, Some(HostError::Customization(CustomizationError::Unreachable(_))));
    assert!(unreachable, "the network is down, and the page says it: {failure:?}");
}

/// An engine calls models as the account it is started for, and as no other: its platform route and
/// credential come together or not at all, and the user's own provider keys come under the names the
/// engine asks for them.
#[test]
fn an_engine_is_started_with_the_model_route_and_credentials_of_its_account() {
    let (root, outside) = (TempRoot::new("g6-models", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let app = root.path.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let file = |name: &str| {
        std::fs::write(app.join(name), "").unwrap();
        app.join(name)
    };
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(file("node")),
        entry: file("sidecar.js"),
        fence_addon: file("codepuppy_fence.node"),
        ext_plugin: None,
        office_manifest: file("tools.json"),
    };
    let config = ManagedEngineConfig {
        install,
        home: Some(app.join("home")),
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
    let process_endpoints =
        ProcessEndpointOverrides { platform: Some("http://127.0.0.1:9".into()), ..ProcessEndpointOverrides::default() };
    let seams = HostSeams { engine: Some(activator.clone()), process_endpoints, ..outside.seams() };
    let composed =
        compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
    let host = composed.desktop_host(outside.config());
    let (window, _rt) = open_drawn(&host, Surface::Settings);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);

    // What a start for `epoch` is given: the model route, and each credential by its file name.
    let generation = Cell::new(1);
    let start = |epoch: AccountEpoch| {
        generation.set(generation.get() + 1);
        activator.spec(&EngineStart {
            purpose: EnginePurpose::Interactive,
            account_epoch: epoch,
            generation: EngineGeneration::new(generation.get()),
            cancel: CancelFlag::default(),
        })
    };
    let given = |epoch: AccountEpoch| -> (Option<String>, BTreeMap<String, String>) {
        let spec = start(epoch).unwrap();
        let secrets = root.compose().layout.path(LayoutKey::Secrets).to_path_buf();
        let table = serde_json::to_value(&spec.credentials).unwrap();
        let named = |(path, entry): (&String, &Value)| {
            let name = Path::new(path).strip_prefix(&secrets).expect("the engine asks below the secrets folder");
            assert_eq!(entry["use"], json!({ "kind": "inline" }));
            (name.to_str().unwrap().to_owned(), entry["value"].as_str().unwrap().to_owned())
        };
        let table = table.as_object().unwrap().iter().map(named).collect();
        (spec.bootstrap.platform.model_proxy_base_url, table)
    };
    let epoch = || host.account_snapshot().unwrap().epoch;
    assert_eq!(given(epoch()), (None, BTreeMap::new()), "nobody is signed in: no route without a credential");

    let account = host.account_service().unwrap();
    let provider = |id: &str| ProviderId::new(id).unwrap();
    let key = |key: &str| Redacted::new(key.to_owned());
    host.edit_custom_providers(CustomProviderEdit::Add(endpoint("relay", "https://relay.example.com/v1"))).unwrap();
    account.apply(AccountCommand::SetByokKey { provider: provider("deepseek"), api_key: key("sk-direct") }).unwrap();
    let service = ServiceAt { provider: provider("relay"), address: "https://relay.example.com/v1".to_owned() };
    account.apply(AccountCommand::SetServiceKey { service, api_key: key("sk-relay") }).unwrap();
    // The key of a service goes by its address, too (`customProviderSecretName`).
    let relay = "custom-provider--relay@3aa5cfb6a8890ef63315e017a3b59973a210c04d810917426ca73dc4714b3618";
    let own = BTreeMap::from([
        ("DEEPSEEK_API_KEY".to_owned(), "sk-direct".to_owned()),
        (relay.to_owned(), "sk-relay".to_owned()),
    ]);
    assert_eq!(given(epoch()), (None, own.clone()));

    sign_in(&host, &outside, window, SUBJECT);
    let lease = account.credential_for(fixtures::MODEL_INVOKE).unwrap();
    let mut signed_in = own.clone();
    signed_in.insert("CODEPUPPY_API_KEY".to_owned(), lease.token.access_token.expose_secret().clone());
    let route = Some("http://127.0.0.1:9/v1".to_owned());
    assert_eq!(given(epoch()), (route, signed_in), "the token of `model.invoke`, on the endpoint in force");

    // The account is gone and the host has not heard of it: no engine starts for it any more.
    let left = epoch();
    account.sign_out();
    assert_eq!(start(left).unwrap_err().code.as_str(), "engine-account-changed");
    host.account_changed();
    assert_eq!(given(epoch()), (None, own), "the account took its credential along");
}

/// The account changes on a thread of its own while engines are started. What an engine is given is
/// one account's or nothing: never the token of one with the route or the keys of another.
#[test]
fn a_switch_of_accounts_never_mixes_what_an_engine_calls_models_with() {
    const SWITCHES: u64 = 60;
    let (root, outside) = (TempRoot::new("g6-switch", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
    let host = outside.start(&root);
    let (_window, _rt) = open_drawn(&host, Surface::Settings);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    let (account, link) = (host.account_service().unwrap(), outside.engine.account());
    let provider = ProviderId::new("deepseek").unwrap();

    // The account of epoch n has the platform n and the token n; the user then stores the key n.
    let sign_in = |epoch: AccountEpoch| {
        let next = epoch.next().get();
        let of = |service: &str| format!("https://{service}-{next}.test");
        let found = DiscoveredEndpoints::new(&of("web"), &of("platform"), &of("account"), &of("cloud"), None);
        let grant = fixtures::grant(&next.to_string(), Edition::Intl, found.ok());
        let epoch = account.complete_sign_in(epoch, grant).unwrap().snapshot.epoch;
        let api_key = Redacted::new(next.to_string());
        account.apply(AccountCommand::SetByokKey { provider: provider.clone(), api_key }).unwrap();
        epoch
    };
    let first = sign_in(account.snapshot().epoch);
    let mut whole = 0;
    std::thread::scope(|scope| {
        let switching = scope.spawn(|| (0..SWITCHES).fold(first, |epoch, _| sign_in(epoch)));
        while !switching.is_finished() {
            let epoch = account.snapshot().epoch;
            // The account moved on since: nothing is handed out.
            let Some(models) = link.model_access(epoch) else { continue };
            let platform = models.platform.expect("the account of this epoch is signed in");
            assert_eq!(platform.base_url.as_str(), format!("https://platform-{}.test/v1", epoch.get()));
            assert_eq!(*platform.credential.unwrap().expose_secret(), format!("{}-model.invoke", epoch.get()));
            let [(_, key)] = models.provider_keys.as_slice() else { panic!("one provider has a key") };
            // The key n is stored after the sign-in of account n and before the next one.
            let key: u64 = key.expose_secret().parse().unwrap();
            assert!(key == epoch.get() || key + 1 == epoch.get(), "key {key} was stored under a later account");
            whole += 1;
        }
        assert_eq!(switching.join().unwrap().get(), first.get() + SWITCHES);
    });
    assert!(whole > SWITCHES, "only {whole} reads were compared");
}

/// AC-07: the application itself, and a run without a window alike, finds a key the user has in the environment,
/// and the address of a service they pinned there. Only a process of its own can have variables, so the test
/// starts itself again.
#[test]
fn the_application_itself_finds_a_key_in_the_environment() {
    let name = "the_application_itself_finds_a_key_in_the_environment";
    const INNER: &str = "CODEPUPPY_G6_EXPORTED_KEY";
    if std::env::var_os(INNER).is_none() {
        let home = TempRoot::new("g6-exported-home", BuildChannel::Dev);
        std::fs::create_dir_all(&home.path).unwrap();
        let mut inner = Command::new(std::env::current_exe().unwrap());
        inner.args(["--exact", name, "--nocapture"]).env(INNER, "1").env("DEEPSEEK_API_KEY", "sk-exported-4321");
        inner.env("CODEPUPPY_ACCOUNT_URL", "https://exported.invalid");
        for variable in ["HOME", "CFFIXED_USER_HOME"] {
            inner.env(variable, &home.path);
        }
        let ran = inner.output().unwrap();
        let said = [ran.stdout, ran.stderr].map(|said| String::from_utf8_lossy(&said).into_owned()).concat();
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let root = TempRoot::new("g6-exported", BuildChannel::Dev);
    let host = production_host(None, root.claim()).unwrap();
    let account = host.account_service().unwrap();
    let deepseek = ProviderId::new("deepseek").unwrap();
    let mark = KeyMark { source: KeySource::Environment, end: String::from("4321") };
    assert_eq!(account.byok_status().marks.get(&deepseek), Some(&mark));
    let key = account.byok_key(&deepseek).map(|key| key.expose_secret().clone());
    assert_eq!(key.as_deref(), Some("sk-exported-4321"));
    let account = host.resolve_endpoints().unwrap().preferred.account;
    assert_eq!(account.as_str(), "https://exported.invalid");
}

#[test]
fn the_application_itself_starts_on_the_production_profile() {
    let root = TempRoot::new("g6-application", BuildChannel::Dev);
    // The real seams of this computer. Building the host reads no key and opens no connection, and
    // nothing is written before a window is drawn.
    let host = production_host(None, root.claim()).unwrap();
    assert_eq!(host.runtime_diagnostics().phase(), StartupPhase::L0);
    for kind in ResourceKind::ALL {
        assert_eq!(host.resource_states(kind), []);
    }
    let written = std::fs::read_dir(&root.path).unwrap().count();
    assert_eq!(written, 0, "building the host wrote into the data root");
}
