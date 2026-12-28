//! Scenario (C5, ADR-036#generation, ADR-059#runtime, ADR-060#boundaries, AC-01, AC-04..AC-09,
//! AC-12, AC-15, AC-18, RT-01, RT-07..RT-15): the foundation carries a whole journey in Production,
//! on parts nothing stands in for.
//!
//! Path A: two real windows, a preference pressed in one, the document on the disk, the other window
//! and the next start. Path B: a conversation with the engine of this repository, started by the
//! activator the application uses, over its own bootstrap, credentials, event stream and controls,
//! down to the model request that leaves it. Everything between a press in a window and that
//! request is the build's own. Path C: what is pressed on the settings page while that engine runs is
//! what its next request and the page of the conversation go by, and the tier picked next to the composer
//! what is asked about.
//!
//! What lies outside this computer is on it: the model is a server on a loopback port that costs
//! nothing and records each request, and the sign-in is answered by the test's HTTP seam. The
//! activator is wrapped in [`Observed`], which hands everything on, counts it, and can lose an
//! answer the engine already gave.
//!
//! Processes and sockets are looked up, and a connection is broken, by the means of macOS; the proof
//! of another system is its own.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::{Command as AccountCommand, ProcessEndpointOverrides, RenewalAction, RenewalOutcome};
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, RunRecord, ScheduleSpec};
use codepuppy_contracts::entities::{
    AccountId, ApprovalRequestId, ApprovalScope, AutomationId, CanonicalDirectory, EngineGeneration, EnginePurpose,
    MessageId, ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{ClockPort, TimestampedIdMint};
use codepuppy_contracts::primitives::{
    AmbiguousCause, EpochFence, MutationFailure, Redacted, RevisionToken, Sha256Digest,
};
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState, StartupPhase};
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery, PromptSubmissionSnapshot};
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_desktop::application::SidecarAnswers;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::composition::account_link::AccountLink;
use codepuppy_desktop::composition::egress::EngineEgress;
use codepuppy_desktop::composition::engine::{
    Aspect, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher, EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::runtime::{ResourceKind, RuntimeDiagnostics, ShutdownReport, StartFailure, StopReport};
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, HostSeams, Surface, UserFiles, WINDOW_SIZE, WindowShell, compose_for_profile,
};
use codepuppy_engine::sidecar_wire::UnattendedSession;
use codepuppy_engine::{
    ClientTimeouts, ConnectionPhase, EngineApproval, EngineConnectionHandle, EngineEndpoint, EngineHttpClient,
    EngineLiveNotification, EngineReadError, HandshakeError, ManagedLimits, ManagedNodeRuntime, UnattendedDelivery,
};
use codepuppy_models::KeptOffer;
use codepuppy_permissions::partitions::partition_of;
use codepuppy_permissions::rules::CapabilityRulesDocument;
use codepuppy_permissions::{ApprovalReplyPort, DomainError as PermissionsError};
use codepuppy_session::timeline::{ExecutionStatus, HistorySnapshot, MessageRole};
use codepuppy_session::{
    ControlFailure, EngineControl, EngineControlPort, PromptReconcilePort, PromptTransportPort, ReconcileOutcome,
};
use codepuppy_ui::approval_part_key;
use codepuppy_ui::host::{Ime, Key, KeyEvent, Mods, Runtime};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, TIER_BUTTON, TIERS};
use feature_settings::FeatureAction as SettingsAction;
use production::*;
use serde_json::{Value, json};
use sockets::*;
use support::*;

const SUBJECT: &str = "acct_user_1";
/// A catalog as the platform sends it.
const MODEL_CATALOG: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
);
/// Longer than the engine of this repository needs to start from its sources on a busy computer.
const PATIENCE: Duration = Duration::from_secs(60);

// ── the model ───────────────────────────────────────────────────────────────────────────────

/// One request the model received.
#[derive(Clone, Debug)]
struct ModelRequest {
    route: String,
    authorization: Option<String>,
    body: Value,
}

impl ModelRequest {
    fn texts(&self, role: &str) -> Vec<String> {
        let messages = self.body["messages"].as_array().cloned().unwrap_or_default();
        let text = |message: &Value| match &message["content"] {
            Value::String(text) => text.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()).collect(),
        };
        messages.iter().filter(|message| message["role"] == role).map(text).collect()
    }

    /// The engine names a new session with a request of its own beside the first turn
    /// (`packages/core/src/session/title.ts`).
    fn names_the_session(&self) -> bool {
        self.texts("user").last().is_some_and(|text| text.ends_with("Reply with only the title."))
    }
}

/// How the model answers one turn.
enum Answer {
    Whole(&'static str),
    /// What it thought first, then the text.
    Thought {
        reasoning: &'static str,
        text: &'static str,
    },
    /// It asks for this tool of the engine under the call id.
    Calls {
        id: &'static str,
        tool: &'static str,
        input: Value,
    },
    /// The first part at once, the rest when the test says so.
    Held {
        first: &'static str,
        rest: &'static str,
        turn: Arc<HeldTurn>,
    },
}

#[derive(Default)]
struct HeldTurn {
    released: AtomicBool,
    /// The engine closed the request before its answer was complete.
    hung_up: AtomicBool,
}

/// A model on a loopback port, speaking the OpenAI-compatible stream the platform's proxy speaks.
/// A turn nobody scripted an answer for is refused, so one too many cannot pass unseen.
struct Model {
    port: u16,
    requests: Arc<Mutex<Vec<ModelRequest>>>,
    answers: Arc<Mutex<VecDeque<Answer>>>,
}

impl Model {
    fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (requests, answers) = (Arc::<Mutex<Vec<ModelRequest>>>::default(), Arc::<Mutex<_>>::default());
        let (seen, scripted) = (Arc::clone(&requests), Arc::clone(&answers));
        // Ends with the test's process, like every connection to it.
        thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let (seen, scripted) = (Arc::clone(&seen), Arc::clone(&scripted));
                thread::spawn(move || {
                    // An engine that hung up needs no answer.
                    serve(connection, &seen, &scripted).ok();
                });
            }
        });
        Self { port, requests, answers }
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn answers_next(&self, answer: Answer) {
        self.answers.lock().unwrap().push_back(answer);
    }

    fn holds_next(&self, first: &'static str, rest: &'static str) -> Arc<HeldTurn> {
        let turn = Arc::new(HeldTurn::default());
        self.answers_next(Answer::Held { first, rest, turn: Arc::clone(&turn) });
        turn
    }

    fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// The requests that ran a turn, in order.
    fn turns(&self) -> Vec<ModelRequest> {
        self.requests().into_iter().filter(|request| !request.names_the_session()).collect()
    }
}

fn read_request(connection: &mut TcpStream) -> std::io::Result<ModelRequest> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 16 * 1024];
    let head = loop {
        let count = connection.read(&mut chunk)?;
        if count == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let text = String::from_utf8_lossy(&bytes[..head]).into_owned();
    let header = |name: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once(':'));
        lines.find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim().to_owned())
    };
    let length: usize = header("content-length").map_or(0, |length| length.parse().unwrap());
    let mut body = bytes.split_off(head);
    while body.len() < length {
        let count = connection.read(&mut chunk)?;
        if count == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        body.extend_from_slice(&chunk[..count]);
    }
    Ok(ModelRequest {
        route: text.lines().next().unwrap_or_default().trim_end_matches(" HTTP/1.1").to_owned(),
        authorization: header("authorization"),
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

fn serve(
    mut connection: TcpStream,
    seen: &Mutex<Vec<ModelRequest>>,
    scripted: &Mutex<VecDeque<Answer>>,
) -> std::io::Result<()> {
    let request = read_request(&mut connection)?;
    let title = request.names_the_session();
    let of_model = request.route == "POST /v1/chat/completions";
    seen.lock().unwrap().push(request);
    let answer = match (of_model, title) {
        (true, true) => Some(Answer::Whole("Foundation proof")),
        (true, false) => scripted.lock().unwrap().pop_front(),
        (false, _) => None,
    };
    let Some(answer) = answer else {
        return connection.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    };
    let chunk = |delta: Value, finish: Value| {
        let choice = json!({ "index": 0, "delta": delta, "finish_reason": finish });
        let usage = json!({ "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 });
        let chunk = json!({
            "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "fable",
            "choices": [choice], "usage": usage,
        });
        format!("data: {chunk}\n\n")
    };
    let says = |text: &str| chunk(json!({ "role": "assistant", "content": text }), Value::Null);
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    let ends = |reason: &str| chunk(json!({}), json!(reason)) + "data: [DONE]\n\n";
    let end = ends("stop");
    match answer {
        Answer::Whole(text) => connection.write_all((head.to_owned() + &says(text) + &end).as_bytes()),
        Answer::Thought { reasoning, text } => {
            let thinks = chunk(json!({ "role": "assistant", "reasoning_content": reasoning }), Value::Null);
            connection.write_all((head.to_owned() + &thinks + &says(text) + &end).as_bytes())
        }
        Answer::Calls { id, tool, input } => {
            let function = json!({ "name": tool, "arguments": input.to_string() });
            let call = json!({ "index": 0, "id": id, "type": "function", "function": function });
            let calls = chunk(json!({ "role": "assistant", "tool_calls": [call] }), Value::Null);
            connection.write_all((head.to_owned() + &calls + &ends("tool_calls")).as_bytes())
        }
        Answer::Held { first, rest, turn } => {
            connection.write_all((head.to_owned() + &says(first)).as_bytes())?;
            connection.set_read_timeout(Some(Duration::from_millis(5)))?;
            while !turn.released.load(Ordering::SeqCst) {
                let left = match connection.read(&mut [0; 64]) {
                    Ok(count) => count == 0,
                    Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
                };
                if left {
                    turn.hung_up.store(true, Ordering::SeqCst);
                    return Ok(());
                }
            }
            connection.write_all((says(rest) + &end).as_bytes())
        }
    }
}

// ── the engine ──────────────────────────────────────────────────────────────────────────────

/// What passed between the host and its engine, and what the test makes of it.
#[derive(Default)]
struct Traffic {
    starts: AtomicUsize,
    failed_starts: Mutex<Vec<StartFailure>>,
    /// Every prompt handed to the engine: one `POST /prompt` each.
    prompts: Mutex<Vec<MessageId>>,
    /// Every read-only look for a prompt by its id.
    probes: Mutex<Vec<(SessionId, MessageId)>>,
    controls: Mutex<Vec<EngineControl>>,
    /// Every answer to an approval the engine was given, and whether it allowed the call.
    approvals: Mutex<Vec<(ApprovalRequestId, bool)>>,
    histories: AtomicUsize,
    /// Every list of the runs nobody attends the engine was told.
    unattended: Mutex<Vec<Vec<UnattendedSession>>>,
    /// The sessions the engine said it waits for an answer in.
    asked_in: Mutex<Vec<SessionId>>,
    /// What the event stream said about itself.
    stream: Mutex<Vec<&'static str>>,
    /// What happened to a held answer and to the controls, in the order it happened.
    order: Mutex<Vec<&'static str>>,
    /// While set, the answer to a prompt waits here after the engine gave it.
    slow_answer: Mutex<Option<Arc<StepGate>>>,
    /// Answers about a prompt that are lost on their way back, after the engine gave them.
    lost_answers: AtomicUsize,
    /// While set, nothing of the event stream is delivered yet.
    late_events: AtomicBool,
    /// The agent each prompt named, which is how the engine is told the tier it runs in.
    agents: Mutex<Vec<Option<String>>>,
}

impl Traffic {
    fn loses_this_answer(&self) -> bool {
        self.lost_answers.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1)).is_ok()
    }

    fn happened(&self, what: &'static str) {
        self.order.lock().unwrap().push(what);
    }

    fn stream_said(&self, what: &str) -> usize {
        self.stream.lock().unwrap().iter().filter(|said| **said == what).count()
    }
}

/// The activator the application uses; its ports are handed on by [`ObservedPorts`].
struct Observed {
    activator: Arc<ManagedEngineActivator>,
    traffic: Arc<Traffic>,
}

struct ObservedPorts {
    ports: EngineRuntimePorts,
    traffic: Arc<Traffic>,
}

impl EngineActivatorPort for Observed {
    fn engine_owner(&self) -> ServerOwner {
        self.activator.engine_owner()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        self.traffic.starts.fetch_add(1, Ordering::SeqCst);
        let ports = self.activator.activate_engine(start).inspect_err(|failure| {
            self.traffic.failed_starts.lock().unwrap().push(failure.clone());
        })?;
        let observed = Arc::new(ObservedPorts { ports: ports.clone(), traffic: Arc::clone(&self.traffic) });
        Ok(EngineRuntimePorts {
            prompts: observed.clone(),
            control: observed.clone(),
            approvals: observed.clone(),
            live: observed,
            ..ports
        })
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        self.activator.deactivate_engine(instance, within_ms)
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        self.activator.disconnect_engine(instance);
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        self.activator.watch_losses(watcher);
    }

    fn report_to(&self, diagnostics: Arc<RuntimeDiagnostics>) {
        self.activator.report_to(diagnostics);
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        self.activator.leave_through(egress);
    }

    fn call_models_as(&self, account: Arc<AccountLink>) {
        self.activator.call_models_as(account);
    }

    fn answer_with(&self, answers: SidecarAnswers) {
        self.activator.answer_with(answers);
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        self.activator.is_behind(instance, aspect)
    }

    fn refresh_models(&self, instance: EngineInstanceId) {
        self.activator.refresh_models(instance);
    }
}

impl PromptTransportPort for ObservedPorts {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.traffic.prompts.lock().unwrap().push(submission.message_id.clone());
        self.traffic.agents.lock().unwrap().push(submission.agent.clone());
        let answer = self.ports.prompts.submit(submission);
        let gate = self.traffic.slow_answer.lock().unwrap().clone();
        if let Some(gate) = gate {
            self.traffic.happened("the answer to the prompt waits");
            gate.pass();
            self.traffic.happened("the answer to the prompt leaves");
        }
        if self.traffic.loses_this_answer() { ambiguous(AmbiguousCause::Transport) } else { answer }
    }
}

impl PromptReconcilePort for ObservedPorts {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.traffic.probes.lock().unwrap().push((session.clone(), message.clone()));
        let answer = self.ports.prompts.probe_admitted(session, message);
        if self.traffic.loses_this_answer() { ReconcileOutcome::StillUnknown } else { answer }
    }
}

impl EngineControlPort for ObservedPorts {
    fn control(&self, control: &EngineControl) -> Result<(), ControlFailure> {
        self.traffic.controls.lock().unwrap().push(control.clone());
        self.traffic.happened("the control arrives");
        let answer = self.ports.control.control(control);
        self.traffic.happened("the control is answered");
        answer
    }
}

impl ApprovalReplyPort for ObservedPorts {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.traffic.approvals.lock().unwrap().push((request.clone(), true));
        self.ports.approvals.reply_once(request, fence)
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.traffic.approvals.lock().unwrap().push((request.clone(), false));
        self.ports.approvals.reply_reject(request, fence)
    }
}

impl EngineLivePort for ObservedPorts {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        if self.traffic.late_events.load(Ordering::SeqCst) {
            return None;
        }
        let next = self.ports.live.next_notification()?;
        let said = match &next {
            EngineLiveNotification::Connected => Some("connected"),
            EngineLiveNotification::Disconnected { .. } => Some("disconnected"),
            EngineLiveNotification::GapDetected { .. } => Some("gap"),
            EngineLiveNotification::Closed { .. } => Some("closed"),
            _ => None,
        };
        self.traffic.stream.lock().unwrap().extend(said);
        if let EngineLiveNotification::ApprovalAsked(asked) = &next {
            self.traffic.asked_in.lock().unwrap().push(asked.session.clone());
        }
        Some(next)
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.traffic.histories.fetch_add(1, Ordering::SeqCst);
        self.ports.live.history(session)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.ports.live.pending_approvals(session)
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        self.ports.live.connection()
    }

    fn extension_active(&self) -> bool {
        self.ports.live.extension_active()
    }

    fn publish_unattended(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
        self.traffic.unattended.lock().unwrap().push(sessions.clone());
        self.ports.live.publish_unattended(sessions, limit)
    }
}

// ── the application ─────────────────────────────────────────────────────────────────────────

/// One data root with the engine of this repository installed, and what lies outside it.
struct Machine {
    root: TempRoot,
    outside: Outside,
    model: Model,
    traffic: Arc<Traffic>,
    /// The script the engine runs, of this test alone: its processes are found by it.
    entry: PathBuf,
}

impl Machine {
    fn new(name: &str) -> Self {
        let outside = Outside::new(CountingEngine::managed());
        let folder = outside.folder.path.canonicalize().unwrap();
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap();
        let place = |file: &str, content: String| {
            write(&folder.join("app").join(file), content.as_bytes());
            folder.join("app").join(file)
        };
        // `startEngine` behind the steps of `sidecar.ts`, and the extension, both from this checkout.
        let engine = sources.join("codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts");
        let entry = place("engine.ts", format!("import {}\n", json!(engine)));
        let ext = sources.join("packages/ext/src/plugin.ts");
        place("ext/server.js", format!("export {{ default }} from {}\n", json!(ext)));
        let root = TempRoot::new(name, BuildChannel::Dev);
        Self { root, outside, model: Model::start(), traffic: Arc::default(), entry }
    }

    fn app(&self) -> PathBuf {
        self.entry.parent().unwrap().to_path_buf()
    }

    /// The folder the user works in.
    fn project(&self) -> CanonicalDirectory {
        let project = self.app().parent().unwrap().join("project");
        std::fs::create_dir_all(&project).unwrap();
        CanonicalDirectory::new(project.to_str().unwrap()).unwrap()
    }

    /// The folder the user has for themselves, with their memories.
    fn user_folder(&self) -> PathBuf {
        self.app().parent().unwrap().join("code-puppy")
    }

    /// The project's memory, or the one for every project, as another program writes it.
    fn remember(&self, of_project: bool, state: &str, text: &str) -> PathBuf {
        let scope = if of_project { format!("project:{}", self.project().as_str()) } else { "user-private".into() };
        let id = format!("{}-{state}", if of_project { "project" } else { "own" });
        write_memory(&self.user_folder(), &id, "note", [&scope, state], text)
    }

    /// The Production host the application starts, on the activator it starts engines with. The
    /// environment of the process pins the platform to this computer.
    fn start(&self) -> (DesktopHost, Arc<ManagedEngineActivator>) {
        let platform = Some(self.model.origin());
        self.start_with(ProcessEndpointOverrides { platform, ..ProcessEndpointOverrides::default() })
    }

    fn start_with(&self, process_endpoints: ProcessEndpointOverrides) -> (DesktopHost, Arc<ManagedEngineActivator>) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let bun = std::env::split_paths(&path).map(|folder| folder.join("bun")).find(|file| file.is_file());
        let install = EngineInstall {
            runtime: ManagedNodeRuntime::Node(bun.expect("the engine of this repository needs `bun` on PATH")),
            entry: self.entry.clone(),
            // From its sources the engine enters no fence; that the module is there is all a start looks for.
            fence_addon: self.entry.clone(),
            ext_plugin: Some(self.app().join("ext")),
            office_manifest: self.app().join("office-tools.json"),
        };
        let limits = ManagedLimits { start: PATIENCE, ..ManagedLimits::DEFAULT };
        let config =
            ManagedEngineConfig { install, home: Some(self.app().join("home")), limits, memory_inject_disabled: false };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let instance = self.root.claim();
        let activator =
            Arc::new(ManagedEngineActivator::new(&self.root.layout(), &roots, config, instance.ownership()).unwrap());
        let observed = Observed { activator: Arc::clone(&activator), traffic: Arc::clone(&self.traffic) };
        let seams = HostSeams {
            system: SystemPorts::default(),
            engine: Some(Arc::new(observed)),
            // The ids the application mints; the engine takes them as they are.
            ids: Arc::new(TimestampedIdMint::new(fixtures::NOW_MS, 0xc5)),
            process_endpoints,
            user_files: UserFiles { system: None, default_folder: Some(self.user_folder()) },
            ..self.outside.seams()
        };
        let composed =
            compose_for_profile(CompositionProfile::Production, &self.root.layout(), &roots, seams, instance).unwrap();
        let mut config = self.outside.config();
        config.workspace = Some(self.project());
        (composed.desktop_host(config), activator)
    }

    /// What earlier runs left in the data root: the catalog the platform sent the user.
    fn ran_before(&self) {
        let composition = self.root.compose();
        let mut catalog = serde_json::from_str::<Value>(MODEL_CATALOG).unwrap()["value"].take();
        let mut model = catalog["data"][0].take();
        model["id"] = json!("fable");
        model["display"] = json!({ "name": "Fable", "brand": "test" });
        catalog["pricing_basis_model_id"] = json!("fable");
        catalog["data"] = json!([model]);
        let account = format!("acct:{}", Sha256Digest::hash_bytes(SUBJECT.as_bytes()).to_hex());
        let kept = KeptOffer::file(Some(&account), Some(catalog.to_string().as_bytes())).unwrap();
        write(composition.layout.path(LayoutKey::LiveModels), &kept);
    }

    /// How many processes of this machine run this engine.
    fn engine_processes(&self) -> usize {
        let entry = self.entry.to_str().unwrap();
        support::command_lines().iter().map(|line| line.matches(entry).count()).sum()
    }
}

/// The open windows of one host.
struct Desk {
    host: DesktopHost,
    traffic: Arc<Traffic>,
    windows: Vec<(WindowId, Runtime<WindowShell>)>,
}

impl Desk {
    fn new(host: DesktopHost, machine: &Machine) -> Self {
        Self { host, traffic: Arc::clone(&machine.traffic), windows: Vec::new() }
    }

    /// Opens a window as large as the application opens it and draws its first frame.
    fn open(&mut self, surface: Surface) -> usize {
        self.open_in(surface, WINDOW_SIZE)
    }

    fn open_in(&mut self, surface: Surface, size: (f32, f32)) -> usize {
        self.windows.push(open_drawn_in(&self.host, surface, size));
        self.windows.len() - 1
    }

    /// Ends the application, which is given `within` for all of it and takes no longer.
    fn end(&self, within: Duration) -> (ShutdownReport, Duration) {
        let begun = Instant::now();
        let report = self.host.shutdown(within);
        let took = begun.elapsed();
        assert!(took <= within, "the end took {took:?} of {within:?}: {report:?}");
        (report, took)
    }

    fn id(&self, window: usize) -> WindowId {
        self.windows[window].0
    }

    fn rt(&mut self, window: usize) -> &mut Runtime<WindowShell> {
        &mut self.windows[window].1
    }

    /// One turn of the application's loop: finished work is applied and a stale window redrawn.
    /// Nothing here waits.
    fn turn(&mut self) {
        self.host.poll_background();
        for (id, rt) in &mut self.windows {
            if self.host.is_stale(*id) {
                rt.invalidate();
            }
            rt.frame(1.0 / 60.0);
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let errors: Vec<_> = self.windows.iter().map(|(id, _)| self.host.job_error(*id)).collect();
            let starts = self.traffic.failed_starts.lock().unwrap().clone();
            assert!(starts.is_empty(), "{what} did not happen: the engine did not start: {starts:?}");
            assert!(Instant::now() < deadline, "{what} did not happen: {errors:?}, {:?}", self.rows(0));
            thread::sleep(Duration::from_millis(2));
            self.turn();
        }
    }

    /// Presses `key` as the user does, who scrolls to what the page shows further down. The press
    /// itself is all that runs; what it queued does not.
    fn press(&mut self, window: usize, key: &str) {
        if !Surface::ALL.into_iter().any(|surface| surface.tab_key() == key) {
            scroll_to(self.rt(window), key);
        }
        press_only(self.rt(window), key);
    }

    fn drawn(&self, window: usize, key: &str) -> bool {
        element(&self.windows[window].1, key).is_some()
    }

    /// Types into the composer of `window`: what the input method commits, then keys.
    fn compose(&mut self, window: usize, committed: &str, typed: &str) {
        self.press(window, COMPOSER);
        let rt = self.rt(window);
        rt.ime(Ime::Commit(committed.to_owned()));
        rt.key(KeyEvent { key: Key::Text(typed.to_owned()), mods: Mods::NONE });
        rt.frame(1.0 / 60.0);
    }

    /// Types `text` into the chat of `window` and sends it.
    fn send(&mut self, window: usize, text: &str) {
        self.compose(window, "", text);
        self.press(window, "conversation/send");
    }

    /// Sends `text` in the chat of `window`, which the model answers with `reply`.
    fn say(&mut self, machine: &Machine, window: usize, text: &str, reply: &'static str) {
        machine.model.answers_next(Answer::Whole(reply));
        self.send(window, text);
        self.replied(window, reply);
    }

    /// `reply` is shown in `window` and its turn is over.
    fn replied(&mut self, window: usize, reply: &str) {
        self.until(reply, |desk| desk.rows(window).iter().any(|row| row == reply) && desk.idle(window));
    }

    /// Presses `key` on the page `tab` of the settings and waits until that is saved.
    fn set(&mut self, window: usize, tab: &str, key: &str) {
        self.press(window, tab);
        self.press(window, key);
        self.until("the commit", |desk| desk.host.pending_settings_writes() == 0);
        self.turn();
    }

    /// Picks `tier` next to the composer of `window`. The next prompt goes out in it.
    fn choose_tier(&mut self, window: usize, tier: PermissionTier) {
        let choice = format!("{TIERS}#{}", PermissionTier::ALL.iter().position(|offered| *offered == tier).unwrap());
        self.press(window, TIER_BUTTON);
        self.turn();
        press_only(self.rt(window), &choice);
        self.turn();
        assert!(!self.drawn(window, &choice), "the selector closes with the choice");
    }

    /// Signs in, waits for the folder, picks the platform's model in `window` and turns it to its
    /// conversation. Nothing of this needs an engine where it is known which models one has.
    fn begin_chat(&mut self, machine: &Machine, window: usize) {
        sign_in(&self.host, &machine.outside, self.id(window), SUBJECT);
        self.until("the folder", |desk| desk.windows.iter().all(|(id, _)| desk.host.chat(*id).is_some()));
        assert_eq!(self.host.chat(self.id(window)).unwrap().directory, machine.project());
        self.turn();
        self.press(window, "models/picker");
        self.press(window, "models/picker-option-platform");
        let picked = model_key(ModelSource::Platform, PLATFORM, "fable");
        assert_eq!(self.host.window_models(self.id(window)).selected, Some(picked));
        self.press(window, Surface::Conversation.tab_key());
    }

    /// The engine ended the turn of the chat in `window`, and no work of the host is left.
    fn idle(&self, window: usize) -> bool {
        let session = self.host.chat(self.id(window)).and_then(|chat| chat.session);
        let snapshot = self.host.session_snapshot();
        let status = session.and_then(|session| snapshot.timeline(&session).map(|timeline| timeline.status().clone()));
        status == Some(ExecutionStatus::Idle) && self.host.pending_background_jobs() == 0
    }

    /// The texts of the conversation `window` shows, as drawn.
    fn rows(&self, window: usize) -> Vec<String> {
        // The answers are of one paragraph, which is one block.
        let row =
            |key: &str| key.starts_with("conversation/item-") && key.trim_end_matches(":block0").ends_with(":body");
        let elements = self.windows[window].1.elements().into_iter();
        let rows = elements.filter(|info| info.key.as_deref().is_some_and(row) && !info.exiting);
        let mut rows: Vec<_> = rows.filter_map(|info| Some((info.key, info.text.or(info.label)?))).collect();
        rows.dedup_by(|row, before| row.0 == before.0);
        rows.into_iter().map(|(_, text)| text).collect()
    }

    fn frame_waits(&self) -> (u64, u64) {
        let diagnostics = self.host.runtime_diagnostics();
        (diagnostics.frame().sync_network(), diagnostics.frame().blocking_io())
    }

    /// The first frame is drawn, what the data root holds was restored after it, and the engine that is warmed
    /// up then runs and said what it has to say. The traffic counts from here on.
    fn settle(&mut self) {
        self.until("the restore", |desk| desk.host.schedule_l2_restore() && desk.host.pending_background_jobs() == 0);
        self.until("the warm-up", |desk| {
            desk.traffic.stream_said("connected") == 1 && desk.host.pending_background_jobs() == 0
        });
        assert_eq!(self.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
        assert_eq!(self.traffic.starts.swap(0, Ordering::SeqCst), 1, "one engine is warmed up");
        self.traffic.stream.lock().unwrap().clear();
    }
}

/// Every file and folder below `root`, relative to it.
fn listing(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            found.push(path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/"));
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    found
}

// ── path A: settings ────────────────────────────────────────────────────────────────────────

/// What `window` says of the settings: the revision, the send preference and the font size.
fn shown_settings(desk: &Desk, window: usize) -> (RevisionToken, PromptDelivery, u32) {
    let presented = desk.host.presented(desk.id(window)).unwrap();
    (presented.settings.unwrap().revision, presented.followup, presented.font_size)
}

/// The preference controls as `window` draws them, on both tabs that were edited.
fn preference_pages(desk: &mut Desk, window: usize) -> Vec<Drawn> {
    let mut drawn = Vec::new();
    for tab in ["settings/tab-general", "settings/tab-appearance"] {
        desk.press(window, tab);
        drawn.extend(rendered(desk.rt(window)));
    }
    drawn
}

#[test]
fn a_preference_pressed_in_one_window_is_on_disk_in_every_window_and_in_the_next_start() {
    let machine = Machine::new("c5-settings");
    let (host, activator) = machine.start();
    let settings_file = machine.root.compose().layout.path(LayoutKey::Settings).to_path_buf();
    let mut desk = Desk::new(host, &machine);
    // An engine is warmed up once the start is over; nothing here asks for one.
    let quiet = |desk: &Desk| {
        assert_eq!(desk.frame_waits(), (0, 0));
        assert!(engine_asked_for(&desk.host).iter().all(|reason| *reason == ActivationReason::Prewarm));
    };

    // L0, L1: a first frame, and one of a second window. No file, network or engine is behind them.
    assert_eq!(desk.host.runtime_diagnostics().phase(), StartupPhase::L0);
    let settings = desk.open_in(Surface::Settings, (1280.0, 720.0));
    assert_eq!(desk.host.runtime_diagnostics().phase(), StartupPhase::L1);
    let chat = desk.open_in(Surface::Conversation, (1280.0, 720.0));
    quiet(&desk);
    assert_eq!((engine_asked_for(&desk.host), machine.engine_processes()), (Vec::new(), 0));
    desk.settle();
    let before = shown_settings(&desk, settings);
    assert_eq!((before.1, before.2), (PromptDelivery::Queue, 14));
    assert_eq!(shown_settings(&desk, chat), before);
    assert!(!settings_file.exists(), "looking at the settings writes nothing");

    // What is the chat window's own: its theme and what it typed.
    desk.rt(chat).key(KeyEvent { key: Key::Command('L'), mods: Mods::CMD | Mods::SHIFT });
    desk.compose(chat, "你好", " draft");
    let theme = desk.host.window(desk.id(chat)).unwrap().theme;
    assert!(theme.is_some());

    // The settings window: follow-up Queue → Steer, font size 14 → 17, by way of the smallest and the
    // largest one. A press waits for no file, and no size is one the window cannot leave again.
    desk.press(settings, "settings/followup#1");
    assert_eq!(out_of_view(&desk.windows[settings].1, &GENERAL_CONTROLS), Vec::<&str>::new());
    for size in [8, 72, 17] {
        scroll_to(desk.rt(settings), "settings/font-size");
        type_font_size(desk.rt(settings), size);
        quiet(&desk);
        desk.until("the commit", |desk| desk.host.pending_settings_writes() == 0);
        desk.turn();
        assert_eq!(shown_settings(&desk, settings).2, size);
    }
    scroll_to(desk.rt(settings), "settings/font-size:less");
    assert_eq!(out_of_view(&desk.windows[settings].1, &GENERAL_CONTROLS), Vec::<&str>::new());

    let mut expected = CodePuppySettings::default();
    expected.general.followup = PromptDelivery::Steer;
    expected.appearance.font_size = 17;
    let document: Value = serde_json::from_slice(&std::fs::read(&settings_file).unwrap()).unwrap();
    assert_eq!(document["ui"], serde_json::to_value(&expected).unwrap());
    assert_eq!(document["ui"]["general"]["followup"], "steer");
    assert_eq!(document["ui"]["appearance"]["fontSize"], 17);
    assert_eq!(std::fs::metadata(&settings_file).unwrap().permissions().mode() & 0o777, 0o600);
    let files = listing(&machine.root.path);
    let legacy: Vec<_> =
        files.iter().filter(|file| file.ends_with("default.dat") || file.starts_with("state/ui")).collect();
    assert!(legacy.is_empty(), "{legacy:?}");

    // Both windows are on the committed revision and draw it.
    let committed = desk.host.settings_snapshot().ui.unwrap().revision;
    assert_ne!(committed, before.0);
    for window in [settings, chat] {
        assert_eq!(shown_settings(&desk, window), (committed.clone(), PromptDelivery::Steer, 17), "window {window}");
        let presented = desk.host.presented(desk.id(window)).unwrap();
        assert_eq!(presented.theme.tokens.body_font_size, 17, "window {window}");
    }
    let says_saved = |drawn: &Drawn| drawn.text.as_deref() == Some("Saved");
    machine.outside.clock.advance_millis(2_000);
    desk.until("the end of what the rows say about their change", |desk| {
        !rendered(&desk.windows[settings].1).iter().any(says_saved)
    });
    let pages = preference_pages(&mut desk, settings);

    // What was a window's own still is.
    let (own, other) = (desk.host.window(desk.id(chat)).unwrap(), desk.host.window(desk.id(settings)).unwrap());
    assert_eq!((own.surface, own.theme), (Surface::Conversation, theme));
    assert_eq!((other.surface, other.theme), (Surface::Settings, None));
    assert_eq!(desk.host.draft(desk.id(chat)), "你好 draft");
    assert_eq!(desk.host.draft(desk.id(settings)), "");
    quiet(&desk);

    // The application quits; the next one finds the same data root.
    let (report, _) = desk.end(Duration::from_secs(10));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
    drop(desk);
    drop(activator);
    let (host, _activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let window = desk.open(Surface::Settings);
    desk.settle();
    assert_eq!(shown_settings(&desk, window), (committed.clone(), PromptDelivery::Steer, 17));
    assert_eq!(preference_pages(&mut desk, window), pages, "the controls are drawn as they were left");
    quiet(&desk);
    println!("path A: settings.json ui revision {:?} -> {committed:?}, no engine asked, frame waits 0", before.0);
}

// ── path B: a conversation ──────────────────────────────────────────────────────────────────

const TYPED: &str = "你好 foundation proof 🐶";
const UNTOUCHED: &str = "window 2 untouched";

#[test]
fn a_conversation_runs_on_the_engine_of_this_repository_from_the_press_to_the_model_and_back() {
    let machine = Machine::new("c5-conversation");
    machine.ran_before();
    let traffic = Arc::clone(&machine.traffic);
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let dormant = |desk: &Desk, phase: StartupPhase, states: &[RuntimeState]| {
        assert_eq!(desk.host.runtime_diagnostics().phase(), phase);
        assert_eq!(desk.host.resource_states(ResourceKind::Engine), states, "{phase:?}");
        assert!(activator.process(EnginePurpose::Interactive).is_none(), "{phase:?}");
        assert_eq!(machine.engine_processes(), 0, "{phase:?}");
    };

    // L0 to L2: two windows on a real folder. No engine runs.
    dormant(&desk, StartupPhase::L0, &[]);
    let first = desk.open(Surface::Models);
    dormant(&desk, StartupPhase::L1, &[]);
    let second = desk.open(Surface::Conversation);
    dormant(&desk, StartupPhase::L2, &[]);
    // The one that is warmed up afterwards is for nobody signed in and ends with the sign-in. The list of the
    // models asks the next one what the account has. That one ends as nobody uses it, and what it said stays:
    // a message is typed without another.
    desk.settle();
    desk.begin_chat(&machine, first);
    let (one, two) = (desk.id(first), desk.id(second));
    desk.until("the models of the account", |desk| {
        desk.traffic.stream_said("connected") == 1
            && desk.host.resource_states(ResourceKind::Engine) == [RuntimeState::Ready]
            && desk.host.pending_background_jobs() == 0
    });
    engine_idles_out(&desk.host, &machine.outside);
    assert_eq!(traffic.starts.swap(0, Ordering::SeqCst), 1);
    traffic.stream.lock().unwrap().clear();
    desk.compose(first, "你好", " foundation proof 🐶");
    assert_eq!(desk.host.draft(one), TYPED);
    dormant(&desk, StartupPhase::L3, &[RuntimeState::Dormant]);
    assert_eq!(engine_asked_for(&desk.host), [ActivationReason::Prewarm, ActivationReason::CapabilityDiscovery]);
    assert!(machine.model.requests().is_empty());

    // Send. The press is over while the engine still starts, and the other window takes a draft.
    machine.model.answers_next(Answer::Whole("foundation-reply-ok"));
    let pressed = Instant::now();
    desk.press(first, "conversation/send");
    let press = pressed.elapsed();
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Starting]);
    desk.compose(second, "window 2", " untouched");
    desk.turn();
    assert_eq!(text_of(&desk.windows[second].1, &format!("{COMPOSER}:text")).as_deref(), Some(UNTOUCHED));
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Starting], "nothing waited for it");
    assert_eq!(desk.host.draft(one), "", "a message leaves the composer at the press");
    assert_eq!(on_its_way(&desk.host, one), [TYPED]);
    assert_eq!(desk.frame_waits(), (0, 0));

    let idle = |desk: &Desk| desk.idle(first);
    desk.until("the reply", |desk| desk.rows(first).len() == 2 && idle(desk));
    let replied = pressed.elapsed();
    assert_eq!(desk.rows(first), [TYPED, "foundation-reply-ok"]);
    assert_eq!((desk.host.draft(one), desk.host.draft(two)), (String::new(), UNTOUCHED.to_owned()));
    assert!(desk.rows(second).is_empty(), "the other window is in a chat of its own");

    // One engine, this repository's, that only its owner may use, on one event stream.
    let process = activator.process(EnginePurpose::Interactive).unwrap();
    let connection = process.connection().unwrap().clone();
    let port = port_of(&process);
    assert_eq!((traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (1, 1), "{:?}", process.output());
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    assert_eq!(desk.host.runtime_diagnostics().phase(), StartupPhase::L3);
    assert_eq!(connection.phase(), ConnectionPhase::Open);
    let version = connection.handshake().unwrap().version;
    let endpoint = EngineEndpoint::parse(&connection.identity().key.endpoint).unwrap();
    let stranger = EngineHttpClient::new(endpoint, None, ClientTimeouts::DEFAULT);
    assert_eq!(stranger.handshake(), Err(HandshakeError::Unauthorized));
    assert_eq!((connections_to(port).len(), traffic.stream_said("connected")), (1, 1));
    let registered = desk.host.models_snapshot().engine;
    assert_eq!(registered.generation, connection.generation());
    let EngineModelFacts::Ready(models) = &registered.facts else { panic!("{registered:?}") };
    assert!(models.contains(&model_ref(PLATFORM, "fable")), "{models:?}");

    // The prompt was admitted once, under the id it was given before it left.
    let prompts = traffic.prompts.lock().unwrap().clone();
    let [sent] = prompts.as_slice() else { panic!("{prompts:?}") };
    let session = desk.host.chat(one).unwrap().session.expect("the chat has its session");
    assert_eq!(desk.host.session_snapshot().admitted_in(sent), Some(&session));
    let typed_messages = |session: &SessionId| -> Vec<MessageId> {
        let history = connection.fetch_history_snapshot(session).unwrap();
        history.messages.into_iter().filter(|entry| entry.role == MessageRole::User).map(|entry| entry.id).collect()
    };
    assert_eq!(typed_messages(&session), prompts);

    // The model was asked for this turn once, as the account that is signed in.
    let turns = machine.model.turns();
    let [turn] = turns.as_slice() else { panic!("{turns:?}") };
    let lease = desk.host.account_service().unwrap().credential_for(fixtures::MODEL_INVOKE).unwrap();
    let bearer = format!("Bearer {}", lease.token.access_token.expose_secret());
    let requests = machine.model.requests();
    assert!(requests.iter().all(|request| request.route == "POST /v1/chat/completions"), "{requests:?}");
    assert!(requests.iter().all(|request| request.authorization.as_deref() == Some(bearer.as_str())));
    assert_eq!((turn.texts("user"), &turn.body["model"]), (vec![TYPED.to_owned()], &json!("fable")));
    assert_eq!(desk.frame_waits(), (0, 0));

    // Stop. The engine runs turn 2 while the answer to its prompt is still on the way, so the lane
    // of the prompts is busy; the stop does not wait behind it.
    let answer = Arc::new(StepGate::default());
    *traffic.slow_answer.lock().unwrap() = Some(Arc::clone(&answer));
    let held = machine.model.holds_next("second-part-one", " second-part-two");
    desk.compose(first, "", "turn two");
    desk.press(first, "conversation/send");
    desk.until("the second turn", |desk| desk.rows(first).last().is_some_and(|row| row == "second-part-one"));
    assert_eq!((machine.model.turns().len(), answer.entered()), (2, 1));
    let mut peers = peers_of(process.pid());
    desk.press(first, "conversation/stop");
    desk.until("the stop", |desk| !desk.host.engine_controls().is_empty());
    let controls = desk.host.engine_controls();
    let [(EngineControl::Interrupt { session: stopped, .. }, Ok(()))] = controls.as_slice() else {
        panic!("{controls:?}")
    };
    assert_eq!(stopped, &session);
    assert_eq!(traffic.controls.lock().unwrap().len(), 1);
    desk.until("the end of the turn", |desk| !desk.drawn(first, "conversation/stop"));
    desk.until("the end of the model's answer", |_| held.hung_up.load(Ordering::SeqCst));
    // All of that happened while the call that sent the prompt had not returned: it is let go only
    // here, and did not give up waiting before.
    let meanwhile = ["the answer to the prompt waits", "the control arrives", "the control is answered"];
    assert_eq!(*traffic.order.lock().unwrap(), meanwhile);
    assert_eq!((answer.entered(), answer.overstayed()), (1, 0), "the stop did not wait for the prompt");
    answer.open();
    *traffic.slow_answer.lock().unwrap() = None;
    desk.until("the answer to the prompt", idle);
    assert_eq!(traffic.order.lock().unwrap()[meanwhile.len()..], ["the answer to the prompt leaves"]);
    assert_eq!(answer.overstayed(), 0);
    assert_eq!(desk.host.draft(one), "");
    assert!(desk.rows(first).iter().all(|row| !row.contains("second-part-two")), "{:?}", desk.rows(first));
    assert_eq!((machine.model.turns().len(), traffic.prompts.lock().unwrap().len()), (2, 2));
    let still = activator.process(EnginePurpose::Interactive).unwrap();
    assert_eq!((still.pid(), still.state()), (process.pid(), RuntimeState::Ready), "the stop is the turn's alone");

    // Turn 3 is admitted and the answer is lost, also to the look that follows by itself. The window
    // says so and offers to look again; that finds the prompt by its id and sends nothing.
    let held = machine.model.holds_next("third-part-one", " third-part-two");
    traffic.late_events.store(true, Ordering::SeqCst);
    traffic.lost_answers.store(2, Ordering::SeqCst);
    desk.compose(first, "", "turn three");
    desk.press(first, "conversation/send");
    desk.until("the unconfirmed prompt", |desk| desk.drawn(first, "conversation/reconcile"));
    assert_eq!(desk.host.draft(one), "turn three", "nothing is lost while it is not known");
    let third = traffic.prompts.lock().unwrap().last().unwrap().clone();
    assert_eq!(*traffic.probes.lock().unwrap(), [(session.clone(), third.clone())]);
    // The user takes longer than an engine without work is kept. This one may have the prompt, so
    // it is still there to be asked.
    machine.outside.idle();
    let watched = Instant::now() + Duration::from_millis(500);
    desk.until("a while", |_| Instant::now() > watched);
    let kept = activator.process(EnginePurpose::Interactive).expect("the engine is kept");
    assert_eq!((kept.pid(), kept.state()), (process.pid(), RuntimeState::Ready));
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    assert_eq!((traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (1, 1));
    assert!(desk.drawn(first, "conversation/reconcile"));
    desk.press(first, "conversation/reconcile");
    desk.until("the prompt that was found", |desk| !desk.drawn(first, "conversation/reconcile"));
    assert_eq!(desk.host.draft(one), "");
    assert_eq!(*traffic.probes.lock().unwrap(), vec![(session.clone(), third.clone()); 2]);
    traffic.late_events.store(false, Ordering::SeqCst);
    desk.until("the third turn", |desk| desk.rows(first).last().is_some_and(|row| row == "third-part-one"));

    // The event stream breaks in the middle of that turn. It comes back by itself, and what it
    // missed is read from the engine's history.
    let histories = traffic.histories.load(Ordering::SeqCst);
    assert_eq!(break_connections_to(port), 1, "the event stream is the one connection");
    held.released.store(true, Ordering::SeqCst);
    desk.until("the break", |_| traffic.stream_said("disconnected") == 1);
    desk.until("the stream", |_| traffic.stream_said("connected") == 2);
    desk.until("the whole answer", |desk| {
        desk.rows(first).last().is_some_and(|row| row == "third-part-one third-part-two") && idle(desk)
    });
    assert!(traffic.histories.load(Ordering::SeqCst) > histories, "the gap was read from the history");
    let rows = desk.rows(first);
    for (text, times) in [(TYPED, 1), ("turn two", 1), ("turn three", 1), ("third-part-one third-part-two", 1)] {
        assert_eq!(rows.iter().filter(|row| *row == text).count(), times, "{text}: {rows:?}");
    }
    assert_eq!(typed_messages(&session), *traffic.prompts.lock().unwrap(), "each prompt once, under its own id");
    assert_eq!((machine.model.turns().len(), traffic.prompts.lock().unwrap().len()), (3, 3));
    assert_eq!(connections_to(port).len(), 1);
    assert_eq!((traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (1, 1));
    assert_eq!(desk.host.draft(two), UNTOUCHED);

    // Nothing left this computer, and no frame waited for anything.
    peers.extend(peers_of(process.pid()));
    assert!(!peers.is_empty() && peers.iter().all(|peer| peer.starts_with("127.0.0.1:")), "{peers:?}");
    let diagnostics = desk.host.runtime_diagnostics();
    assert_eq!((diagnostics.unintended_activations(), desk.frame_waits()), (0, (0, 0)));
    let spans = diagnostics.spans();
    let titles = machine.model.requests().len() - machine.model.turns().len();

    // The end of the application is the end of its engine and of everything it started.
    let (report, end) = desk.end(Duration::from_secs(20));
    assert_eq!((report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 0));
    assert!(activator.process(EnginePurpose::Interactive).is_none());
    assert_eq!(machine.engine_processes(), 0);
    let group = Command::new("/bin/kill").args(["-0", "--", &format!("-{}", process.pid())]).output().unwrap();
    assert!(!group.status.success(), "a process of the engine's group is left");
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(), "the engine's port is closed");

    println!("path B: engine {version}, session {}, prompts {:?}", session.as_str(), typed_ids(&traffic));
    println!("path B: engine starts 1, prompts sent 3, model turns 3, title requests {titles}, interrupts 1");
    let histories = traffic.histories.load(Ordering::SeqCst);
    println!("path B: read-only probes 2, event streams opened 2, history reads {histories}");
    println!("path B: engine peers {peers:?}, model on port {}", machine.model.port);
    println!("path B: press {press:?}, first reply after {replied:?} with the start of the engine");
    for span in spans.iter().filter(|span| span.kind == ResourceKind::Engine) {
        let (request, warm, leases) = (span.request_id.as_str(), span.cache_hit, span.lease_count);
        println!("path B: engine for {request}: running {warm:?}, leases {leases}, stop {:?}", span.stop_reason);
    }
    println!("path B: frame waits 0, children left 0, the end of the application took {end:?} of 20s");
}

fn typed_ids(traffic: &Traffic) -> Vec<String> {
    traffic.prompts.lock().unwrap().iter().map(|id| id.as_str().to_owned()).collect()
}

#[test]
fn a_turn_holds_the_engine_of_this_repository_and_its_end_lets_it_go() {
    let machine = Machine::new("c5-lease");
    machine.ran_before();
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let window = desk.open(Surface::Models);
    desk.settle();
    desk.begin_chat(&machine, window);
    let held = machine.model.holds_next("part-one", " part-two");
    desk.compose(window, "", "a long turn");
    desk.press(window, "conversation/send");
    desk.until("the turn", |desk| desk.rows(window).last().is_some_and(|row| row == "part-one"));
    let process = activator.process(EnginePurpose::Interactive).unwrap();

    // The turn outlasts every idle limit, and the engine stays with it.
    machine.outside.idle();
    let watched = Instant::now() + Duration::from_millis(500);
    desk.until("a while", |_| Instant::now() > watched);
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    held.released.store(true, Ordering::SeqCst);
    desk.until("the end of the turn", |desk| {
        desk.rows(window).last().is_some_and(|row| row == "part-one part-two") && desk.idle(window)
    });
    assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process.pid());

    // The engine said the turn is over: nothing holds it any more, and the same limit ends it.
    machine.outside.idle();
    desk.until("the end of the engine", |_| activator.process(EnginePurpose::Interactive).is_none());
    assert_eq!((machine.engine_processes(), machine.model.turns().len()), (0, 1));
    assert_eq!(desk.rows(window), ["a long turn", "part-one part-two"], "what was said stays");
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// The account stays the same while its credential is renewed and then its platform moves. The engine
/// that runs takes the credential; only another one takes the route. No later request of either is
/// made the way the account called models before.
#[test]
fn a_renewed_credential_and_a_moved_route_reach_the_next_turn_of_the_same_account() {
    let machine = Machine::new("c5-access");
    machine.ran_before();
    let moved = Model::start();
    let (host, activator) = machine.start_with(ProcessEndpointOverrides::default());
    let mut desk = Desk::new(host, &machine);
    let window = desk.open(Surface::Models);
    desk.settle();
    let platform_at = |desk: &mut Desk, model: &Model| {
        let settings = machine.root.compose().layout.path(LayoutKey::Settings).to_path_buf();
        let stored = std::fs::read(&settings).ok().map(|stored| serde_json::from_slice(&stored).unwrap());
        let mut document: serde_json::Value = stored.unwrap_or_else(|| json!({ "v": 1, "ui": {} }));
        document["endpoints"] = json!({ "platform": model.origin() });
        write(&settings, document.to_string().as_bytes());
        desk.host.settings_action(desk.id(window), SettingsAction::Reload).unwrap();
        desk.until("the endpoint", |desk| desk.host.pending_settings_writes() == 0);
        assert_eq!(desk.host.resolve_endpoints().unwrap().preferred.platform.as_str(), model.origin());
    };
    platform_at(&mut desk, &machine.model);
    desk.begin_chat(&machine, window);
    let account = desk.host.account_service().unwrap();
    let (epoch, signed_in) = (account.snapshot().epoch, fixtures::token(&desk.host));
    let say = |desk: &mut Desk, model: &Model, text: &str, reply: &'static str| {
        model.answers_next(Answer::Whole(reply));
        desk.compose(window, "", text);
        desk.press(window, "conversation/send");
        desk.until(reply, |desk| desk.rows(window).last().is_some_and(|row| row == reply) && desk.idle(window));
        activator.process(EnginePurpose::Interactive).unwrap().pid()
    };
    let bearers = |model: &Model| -> Vec<String> {
        model.turns().into_iter().map(|turn| turn.authorization.unwrap().replace("Bearer ", "")).collect()
    };
    let first = say(&mut desk, &machine.model, "one", "reply-one");
    assert_eq!(bearers(&machine.model), [signed_in.as_str()]);

    // The credential is renewed: the engine that runs sends the new one.
    let generation = account.snapshot().credential_generation;
    let renewal = account.begin_or_join_renewal(epoch, generation).unwrap();
    let RenewalAction::Initiate { ticket_id, .. } = renewal else { panic!("{renewal:?}") };
    let renewed = RenewalOutcome::Renewed { credentials: fixtures::issued("renewed"), discovery: None };
    account.settle_renewal(ticket_id, epoch, renewed).unwrap();
    let renewed = fixtures::token(&desk.host);
    assert_ne!(renewed, signed_in);
    let second = say(&mut desk, &machine.model, "two", "reply-two");
    assert_eq!((second, machine.traffic.starts.load(Ordering::SeqCst)), (first, 1), "the engine goes on");
    assert_eq!(bearers(&machine.model), [signed_in.as_str(), &renewed]);

    // The platform moves: the engine that knows only the earlier one is replaced for the next turn,
    // which goes on with the same conversation.
    platform_at(&mut desk, &moved);
    let third = say(&mut desk, &moved, "three", "reply-three");
    assert_ne!(third, second);
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (2, 1));
    assert_eq!((bearers(&machine.model).len(), bearers(&moved)), (2, vec![renewed]), "nothing went the earlier way");
    assert_eq!(moved.turns()[0].texts("user"), ["one", "two", "three"]);
    assert_eq!(desk.rows(window), ["one", "reply-one", "two", "reply-two", "three", "reply-three"]);

    // A key of the user's own is read only as an engine starts, too.
    let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new("sk-own".to_owned()));
    account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap();
    assert_ne!(say(&mut desk, &moved, "four", "reply-four"), third);
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (3, 1));
    assert_eq!(account.snapshot().epoch, epoch, "it is the same account all along");
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work, machine.engine_processes()), (0, 0, 0));
}

// ── path C: the settings of a running conversation ──────────────────────────────────────────

const PROJECT_MEMORY: &str = "This project is built with Bazel";
const USER_MEMORY: &str = "The user reads Welsh";
/// An entry of the project nobody confirmed.
const PROPOSED_MEMORY: &str = "Only proposed so far";

/// The memories of these tests in the messages of `turn`: every place one of them is at, in the order
/// the model reads them.
fn memories_in(turn: &ModelRequest) -> Vec<&'static str> {
    let messages = turn.body["messages"].to_string();
    let all = [PROJECT_MEMORY, USER_MEMORY, PROPOSED_MEMORY];
    let found = all.iter().flat_map(|memory| messages.match_indices(memory).map(|(at, _)| (at, *memory)));
    found.collect::<BTreeMap<_, _>>().into_values().collect()
}

#[test]
fn the_saved_memory_is_in_the_next_request_of_a_running_engine_as_far_as_the_settings_allow() {
    let machine = Machine::new("c5-memory");
    machine.ran_before();
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let (chat, settings) = (desk.open(Surface::Models), desk.open(Surface::Settings));
    desk.settle();
    desk.begin_chat(&machine, chat);
    let told = |desk: &mut Desk, text: &str, reply: &'static str| {
        desk.say(&machine, chat, text, reply);
        memories_in(machine.model.turns().last().unwrap())
    };

    // The project's memory is a file the user keeps, with an entry nobody confirmed. What goes along
    // everywhere is typed on the settings page. The engine runs before either is there.
    assert_eq!(told(&mut desk, "one", "reply-one"), Vec::<&str>::new());
    let process = activator.process(EnginePurpose::Interactive).unwrap().pid();
    machine.remember(true, "active", PROJECT_MEMORY);
    machine.remember(true, "candidate", PROPOSED_MEMORY);
    desk.press(settings, "settings/tab-memory");
    desk.until("the memories", |desk| desk.drawn(settings, "settings/memory-item:1"));
    desk.press(settings, "settings/memory-add");
    desk.until("the dialog", |desk| desk.drawn(settings, "settings/memory-title"));
    for (field, text) in [("settings/memory-title", "languages"), ("settings/memory-body", USER_MEMORY)] {
        desk.press(settings, field);
        desk.rt(settings).ime(Ime::Commit(text.to_owned()));
        desk.turn();
    }
    // It would belong to the project; the user has it everywhere.
    desk.press(settings, "settings/memory-scope");
    desk.press(settings, "settings/memory-scope#1");
    desk.press(settings, "settings/memory-save");
    desk.until("the memory file", |desk| desk.drawn(settings, "settings/memory-item:2"));
    assert_eq!(told(&mut desk, "two", "reply-two"), [PROJECT_MEMORY, USER_MEMORY]);

    // One item at most: the project's own comes first.
    desk.press(settings, "settings/memory-max-items");
    for key in [Key::Backspace, Key::Text("1".into()), Key::Enter] {
        desk.rt(settings).key(KeyEvent { key, mods: Mods::NONE });
        desk.turn();
    }
    desk.until("the commit", |desk| desk.host.pending_settings_writes() == 0);
    desk.turn();
    assert_eq!(desk.host.settings_snapshot().ui.unwrap().value.memory.max_items, 1);
    assert_eq!(told(&mut desk, "three", "reply-three"), [PROJECT_MEMORY]);

    // Off, and on again. The memory itself is kept.
    desk.set(settings, "settings/tab-memory", "settings/memory-inject");
    assert_eq!(told(&mut desk, "four", "reply-four"), Vec::<&str>::new());
    desk.set(settings, "settings/tab-memory", "settings/memory-inject");
    assert_eq!(told(&mut desk, "five", "reply-five"), [PROJECT_MEMORY]);

    let turns = machine.model.turns();
    assert_eq!(turns[4].texts("user"), ["one", "two", "three", "four", "five"], "it is one conversation");
    assert!(machine.model.requests().iter().all(|request| !request.body.to_string().contains(PROPOSED_MEMORY)));
    assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process, "on one engine");
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
    println!("path C: memory in turns {:?}", turns.iter().map(memories_in).collect::<Vec<_>>());
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// The switch decides what the engine is told with each request, never what the engine is started with.
#[test]
fn memories_that_were_switched_off_when_the_engine_started_reach_it_once_they_are_switched_on() {
    let machine = Machine::new("c5-memory-off");
    machine.ran_before();
    let composition = machine.root.compose();
    let off = json!({ "v": 1, "ui": { "memory": { "inject": false } } });
    write(composition.layout.path(LayoutKey::Settings), off.to_string().as_bytes());
    machine.remember(false, "active", USER_MEMORY);
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let (chat, settings) = (desk.open(Surface::Models), desk.open(Surface::Settings));
    desk.settle();
    assert!(!desk.host.settings_snapshot().ui.unwrap().value.memory.inject);
    desk.begin_chat(&machine, chat);
    let told = |desk: &mut Desk, text: &str, reply: &'static str| {
        desk.say(&machine, chat, text, reply);
        memories_in(machine.model.turns().last().unwrap())
    };

    assert_eq!(told(&mut desk, "one", "reply-one"), Vec::<&str>::new());
    let process = activator.process(EnginePurpose::Interactive).unwrap().pid();
    for (text, reply, memory) in [("two", "reply-two", vec![USER_MEMORY]), ("three", "reply-three", vec![])] {
        desk.set(settings, "settings/tab-memory", "settings/memory-inject");
        assert_eq!(told(&mut desk, text, reply), memory, "{text}");
    }

    let turns = machine.model.turns();
    assert_eq!(turns[2].texts("user"), ["one", "two", "three"], "it is one conversation");
    assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process, "on one engine");
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
    println!("path C: memory switched on after the start {:?}", turns.iter().map(memories_in).collect::<Vec<_>>());
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// The files are the user's, who edits them in other programs too. Nothing tells the application, and the
/// engine that runs goes on.
#[test]
fn a_memory_removed_in_another_program_is_not_told_to_the_model_again() {
    let machine = Machine::new("c5-memory-outside");
    machine.ran_before();
    let own = machine.remember(false, "active", USER_MEMORY);
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let chat = desk.open(Surface::Models);
    desk.settle();
    desk.begin_chat(&machine, chat);
    let told = |desk: &mut Desk, text: &str, reply: &'static str| {
        desk.say(&machine, chat, text, reply);
        memories_in(machine.model.turns().last().unwrap())
    };
    // What the application does by itself while the user is in the other program: its loop turns.
    let given = machine.root.path.join("memory-context");
    let holds = |text: &str| loop {
        let files = std::fs::read_dir(&given).unwrap().map(|file| std::fs::read_to_string(file.unwrap().path()));
        match files.collect::<Result<Vec<_>, _>>() {
            Ok(files) => break files.iter().any(|file| file.contains(text)),
            // One of them was replaced after it was listed.
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        }
    };
    let changed = |desk: &mut Desk, what: &str, done: &dyn Fn() -> bool| {
        let begun = Instant::now();
        desk.until(what, |_| done());
        begun.elapsed()
    };

    assert_eq!(told(&mut desk, "one", "reply-one"), [USER_MEMORY]);
    let process = activator.process(EnginePurpose::Interactive).unwrap().pid();
    // The text of the user's own memory is deleted, and the project gets one it never had.
    std::fs::write(&own, "---\nscope: user-private\n---\n").unwrap();
    let project = machine.remember(true, "active", PROJECT_MEMORY);
    let edited = changed(&mut desk, "the edit", &|| !holds(USER_MEMORY) && holds(PROJECT_MEMORY));
    assert_eq!(told(&mut desk, "two", "reply-two"), [PROJECT_MEMORY]);
    // That file goes as a whole.
    std::fs::remove_file(project).unwrap();
    let removed = changed(&mut desk, "the removal", &|| !holds(PROJECT_MEMORY));
    assert_eq!(told(&mut desk, "three", "reply-three"), Vec::<&str>::new());

    let turns = machine.model.turns();
    assert_eq!(turns[2].texts("user"), ["one", "two", "three"], "it is one conversation");
    assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process, "on one engine");
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
    println!("path C: files edited outside were followed after {edited:?} and {removed:?}");
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// EP-08, U-27: what is asked about is the tier picked next to the composer, for the next message of the
/// very conversation that runs. The settings page has no switch for it.
#[test]
fn reasoning_of_a_running_conversation_follows_the_settings_page_and_its_approvals_the_tier_of_the_composer() {
    let machine = Machine::new("c5-switches");
    machine.ran_before();
    let layout = machine.root.compose().layout;
    // The user has no rule of their own: only the tier asks.
    assert!(!layout.path(LayoutKey::Config).exists());
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let (chat, settings) = (desk.open(Surface::Models), desk.open(Surface::Settings));
    desk.settle();
    desk.press(settings, "settings/tab-tools");
    assert!(!desk.drawn(settings, "settings/auto-approve"), "the retired switch is on no page");
    desk.begin_chat(&machine, chat);
    let shown = |desk: &Desk, text: &str| {
        desk.windows[chat].1.elements().into_iter().any(|info| info.text.as_deref() == Some(text))
    };

    // What the model thinks is shown beside what it says. The settings have no switch for that.
    machine.model.answers_next(Answer::Thought { reasoning: "weighing it up", text: "reply-thought" });
    desk.send(chat, "think");
    desk.replied(chat, "reply-thought");
    unfold_steps(desk.rt(chat));
    assert!(shown(&desk, "weighing it up") && shown(&desk, "reply-thought"));
    desk.press(settings, "settings/tab-general");
    assert!(!desk.drawn(settings, "settings/show-reasoning-summaries"), "the retired switch is on no page");
    let process = activator.process(EnginePurpose::Interactive).unwrap().pid();

    let card = |part: &str| approval_part_key("conversation/approval", part);
    let answers = |machine: &Machine| -> Vec<bool> {
        machine.traffic.approvals.lock().unwrap().iter().map(|(_, allowed)| *allowed).collect()
    };
    let calls = |desk: &mut Desk, id: &'static str, tool: &'static str, input: Value| {
        machine.model.answers_next(Answer::Calls { id, tool, input });
        desk.send(chat, id);
    };
    let runs = |command: &str| json!({ "command": format!("echo {command}"), "description": "say it" });
    // The card stands for as long as nobody presses it.
    let waits = |desk: &mut Desk, answered: usize| {
        desk.until("the card", |desk| desk.drawn(chat, &card("allow-once")));
        let watched = Instant::now() + Duration::from_millis(500);
        desk.until("a while", |_| Instant::now() > watched);
        assert_eq!((desk.host.pending_approvals().len(), answers(&machine).len()), (1, answered));
    };
    let asked_in = |machine: &Machine| machine.traffic.asked_in.lock().unwrap().len();

    // A new chat begins in the automatic tier: the engine runs the command and asks nobody.
    calls(&mut desk, "automatic", "shell", runs("c5-automatic"));
    machine.model.answers_next(Answer::Whole("reply-automatic"));
    desk.replied(chat, "reply-automatic");
    assert_eq!((answers(&machine).len(), asked_in(&machine)), (0, 0), "nothing was asked");

    // Asking is picked, and the very next message goes by it.
    desk.choose_tier(chat, PermissionTier::Ask);
    calls(&mut desk, "asked", "shell", runs("c5-asked"));
    waits(&mut desk, 0);
    machine.model.answers_next(Answer::Whole("reply-asked"));
    desk.press(chat, &card("allow-once"));
    desk.replied(chat, "reply-asked");

    // Reading only: the command neither runs nor is asked about.
    let before = asked_in(&machine);
    desk.choose_tier(chat, PermissionTier::ReadOnly);
    calls(&mut desk, "refused", "shell", runs("c5-refused"));
    machine.model.answers_next(Answer::Whole("reply-refused"));
    desk.replied(chat, "reply-refused");
    assert_eq!((answers(&machine), asked_in(&machine)), (vec![true], before));

    // Automatic again. A folder outside the workspace is the user's to open in this tier as well.
    desk.choose_tier(chat, PermissionTier::Auto);
    let outside = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("c5-outside-{}", std::process::id()));
    calls(&mut desk, "outside", "write", json!({ "path": outside.join("notes.md"), "content": "not allowed" }));
    waits(&mut desk, 1);
    desk.press(chat, &card("deny"));
    desk.until("the refusal", |desk| desk.host.pending_approvals().is_empty() && desk.idle(chat));
    assert_eq!((answers(&machine), outside.exists()), (vec![true, false], false));
    calls(&mut desk, "again", "shell", runs("c5-asked"));
    machine.model.answers_next(Answer::Whole("reply-again"));
    desk.replied(chat, "reply-again");
    assert_eq!(answers(&machine).len(), 2, "what was asked about in the other tier runs unasked in this one");

    let ran = machine.model.turns().last().unwrap().texts("tool");
    let echoed: Vec<_> = ran.iter().filter(|said| said.starts_with("c5-")).collect();
    assert_eq!(echoed, ["c5-automatic\n", "c5-asked\n", "c5-asked\n"], "{ran:?}");
    let told = machine.traffic.agents.lock().unwrap().clone();
    let told: Vec<_> = told.iter().map(|agent| PermissionTier::from_agent_name(agent.as_deref())).collect();
    let (auto, ask, read) = (PermissionTier::Auto, PermissionTier::Ask, PermissionTier::ReadOnly);
    assert_eq!(told, [auto, auto, ask, read, auto, auto]);
    assert!(!layout.path(LayoutKey::PolicyCapabilityRules).exists(), "no rule was written");
    assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process, "on one engine");
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
    println!("path C: tiers {told:?}, approvals {:?}", machine.traffic.approvals.lock().unwrap());
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// U-28, EP-10, AC-11: an automation falls due while the user has a chat. One engine process does both.
/// The run works in the automatic tier and nobody attends it: what it would have to ask for is refused at
/// once and shown nowhere, while the chat beside it asks its user as ever. The engine stays for whichever
/// goes on and ends once neither needs it.
#[test]
fn a_chat_and_the_run_beside_it_share_the_engine_of_this_repository_and_only_the_chat_asks() {
    let machine = Machine::new("c5-shared");
    machine.ran_before();
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let chat = desk.open(Surface::Models);
    desk.settle();
    desk.begin_chat(&machine, chat);
    desk.choose_tier(chat, PermissionTier::Ask);
    desk.say(&machine, chat, "hello", "reply-hello");
    let process = activator.process(EnginePurpose::Interactive).unwrap().pid();
    let one_engine = |machine: &Machine| {
        assert_eq!(activator.process(EnginePurpose::Interactive).unwrap().pid(), process);
        assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), machine.engine_processes()), (1, 1));
    };

    // The slot comes. The run would write outside its folder, and then goes on for a while.
    let elsewhere = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("c5-run-{}", std::process::id()));
    let input = json!({ "path": elsewhere.join("notes.md"), "content": "nobody allowed this" });
    machine.model.answers_next(Answer::Calls { id: "run-writes", tool: "write", input });
    let held = machine.model.holds_next("the brief", " is done");
    let task = AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("write the brief"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 5 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: machine.outside.clock.now_utc(),
        next_due: None,
    };
    desk.host.upsert_automation(task).unwrap();
    machine.outside.clock.advance_millis(5 * 60_000);
    let run = |desk: &Desk| -> RunRecord {
        let runs = desk.host.automation_snapshot().unwrap().runs;
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs[0].clone()
    };
    desk.until("the run went on without an answer", |desk| {
        assert_eq!(desk.host.pending_approvals(), [], "the run asks a user who does not attend it");
        // The engine can be this far before the host heard that the run began.
        machine.model.turns().len() == 3 && !desk.host.automation_snapshot().unwrap().runs.is_empty()
    });
    let of_run = run(&desk).staged;
    assert!(matches!(run(&desk).phase, RunPhase::Running { .. }), "{:?}", run(&desk));
    let refusal = machine.model.turns()[2].texts("tool");
    assert!(refusal.len() == 1 && !refusal[0].is_empty() && !elsewhere.exists(), "{refusal:?}");
    let told = machine.traffic.unattended.lock().unwrap().last().cloned().unwrap();
    let [listed] = told.as_slice() else { panic!("{told:?}") };
    assert_eq!((listed.session_id.as_str(), listed.agent.as_deref()), (of_run.session_id.as_str(), Some("build")));
    assert!(desk.host.session_snapshot().timeline(&of_run.session_id).is_none(), "a run is no conversation");
    one_engine(&machine);

    // The chat goes on beside it, and its user is asked.
    let input = json!({ "command": "echo c5-shared", "description": "say it" });
    machine.model.answers_next(Answer::Calls { id: "chat-runs", tool: "shell", input });
    desk.send(chat, "run it");
    let allow = approval_part_key("conversation/approval", "allow-once");
    desk.until("the card", |desk| desk.drawn(chat, &allow));
    let session = desk.host.chat(desk.id(chat)).unwrap().session.unwrap();
    let pending = desk.host.pending_approvals();
    assert_eq!(pending.iter().map(|asked| &asked.session).collect::<Vec<_>>(), [&session]);
    machine.model.answers_next(Answer::Whole("reply-shared"));
    desk.press(chat, &allow);
    desk.replied(chat, "reply-shared");
    assert_eq!(machine.traffic.approvals.lock().unwrap().len(), 1, "one answer, to the chat");
    assert_eq!(run(&desk).staged, of_run);
    one_engine(&machine);

    // The chat has nothing to do any more, and the run keeps the engine it is on.
    machine.outside.idle();
    let watched = Instant::now() + Duration::from_millis(500);
    desk.until("a while", |_| Instant::now() > watched);
    assert_eq!(desk.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    one_engine(&machine);
    // No other slot comes, and the run is looked up every few seconds until it has ended.
    let no_more = AutomationAction::SetEnabled { id: AutomationId::new("brief").unwrap(), enabled: false };
    desk.host.automation_action(desk.id(chat), no_more).unwrap();
    held.released.store(true, Ordering::SeqCst);
    desk.until("the end of the run", |desk| {
        machine.outside.clock.advance_millis(100);
        run(desk).phase.is_terminal()
    });
    assert!(matches!(run(&desk).phase, RunPhase::Succeeded { .. }), "{:?}", run(&desk));
    assert_eq!(machine.traffic.unattended.lock().unwrap().last(), Some(&Vec::new()), "it is over");

    machine.outside.idle();
    desk.until("the end of the engine", |_| activator.process(EnginePurpose::Interactive).is_none());
    assert_eq!((machine.engine_processes(), machine.traffic.starts.load(Ordering::SeqCst)), (0, 1));
    println!("shared: the engine asked in {:?}", machine.traffic.asked_in.lock().unwrap());
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// EP-08: the automatic tier asks about what the user wrote down to be asked about and refuses what they
/// wrote down to refuse, in either spelling, and nothing else of the kind.
#[test]
fn the_ask_and_deny_rules_of_the_user_hold_in_the_automatic_tier() {
    let asks = json!({ "permission": { "shell": { "echo c5-ask": "ask", "echo c5-deny": "deny" } } });
    let listed = |command: &str, effect: &str| json!({ "action": "shell", "resource": command, "effect": effect });
    let lists = json!({ "permissions": [listed("echo c5-ask", "ask"), listed("echo c5-deny", "deny")] });
    for (name, config) in [("c5-own-rules", asks), ("c5-own-list", lists)] {
        let machine = Machine::new(name);
        machine.ran_before();
        let layout = machine.root.compose().layout;
        write(layout.path(LayoutKey::Config), config.to_string().as_bytes());
        let (host, activator) = machine.start();
        let mut desk = Desk::new(host, &machine);
        let chat = desk.open(Surface::Models);
        desk.settle();
        desk.begin_chat(&machine, chat);
        let card = |part: &str| approval_part_key("conversation/approval", part);
        let answers =
            || -> Vec<bool> { machine.traffic.approvals.lock().unwrap().iter().map(|(_, allowed)| *allowed).collect() };
        let asked = || machine.traffic.asked_in.lock().unwrap().len();
        let runs = |desk: &mut Desk, command: &'static str, reply: &'static str| {
            let input = json!({ "command": format!("echo {command}"), "description": "say it" });
            machine.model.answers_next(Answer::Calls { id: reply, tool: "shell", input });
            machine.model.answers_next(Answer::Whole(reply));
            desk.send(chat, command);
        };

        runs(&mut desk, "c5-free", "reply-free");
        desk.replied(chat, "reply-free");
        assert_eq!(asked(), 0, "{name}: no rule names it");

        // The card stands for as long as nobody presses it.
        runs(&mut desk, "c5-ask", "reply-ask");
        desk.until("the card", |desk| desk.drawn(chat, &card("allow-once")));
        let watched = Instant::now() + Duration::from_millis(500);
        desk.until("a while", |_| Instant::now() > watched);
        assert_eq!((desk.host.pending_approvals().len(), answers()), (1, Vec::new()), "{name}");
        desk.press(chat, &card("allow-once"));
        desk.replied(chat, "reply-ask");

        let before = asked();
        runs(&mut desk, "c5-deny", "reply-deny");
        desk.replied(chat, "reply-deny");
        assert_eq!((asked(), answers()), (before, vec![true]), "{name}: a refusal is no question");

        let ran = machine.model.turns().last().unwrap().texts("tool");
        assert_eq!(ran.len(), 3, "{name}: {ran:?}");
        assert_eq!((ran[0].as_str(), ran[1].as_str()), ("c5-free\n", "c5-ask\n"), "{name}");
        assert!(!ran[2].starts_with("c5-deny"), "{name}: it did not run: {ran:?}");
        assert_eq!(
            *machine.traffic.agents.lock().unwrap(),
            [None::<String>, None, None],
            "{name}: one tier throughout"
        );
        assert!(!layout.path(LayoutKey::PolicyCapabilityRules).exists(), "no rule was written");
        assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
        assert!(activator.process(EnginePurpose::Interactive).is_some());
        println!("path C: {name}, approvals {:?}, refused with {:?}", answers(), ran[2]);
        let (report, _) = desk.end(Duration::from_secs(20));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
    }
}

/// The host keeps the rules of an account under the very name it tells the engine, so either finds them.
#[test]
fn what_a_signed_in_user_always_allows_is_kept_under_the_name_their_engine_looks_it_up_by() {
    let machine = Machine::new("c5-always");
    machine.ran_before();
    let composition = machine.root.compose();
    let ask = json!({ "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] });
    write(composition.layout.path(LayoutKey::Config), ask.to_string().as_bytes());
    let (host, activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let chat = desk.open(Surface::Models);
    desk.settle();
    desk.begin_chat(&machine, chat);
    let card = |part: &str| approval_part_key("conversation/approval", part);
    let asked = || machine.traffic.approvals.lock().unwrap().len();
    let calls = |desk: &mut Desk, id: &'static str, reply: &'static str| {
        let input = json!({ "command": "echo c5-always", "description": "say it" });
        machine.model.answers_next(Answer::Calls { id, tool: "shell", input });
        machine.model.answers_next(Answer::Whole(reply));
        desk.send(chat, id);
    };

    // Allowed for good on the card, which nobody but the user answers.
    calls(&mut desk, "first", "reply-first");
    desk.until("the card", |desk| desk.drawn(chat, &card("allow-always")));
    desk.press(chat, &card("allow-always"));
    desk.replied(chat, "reply-first");

    // The rule is the engine's own account's, and nobody else's. The id of the account is not in it.
    let start = EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: desk.host.account_snapshot().unwrap().epoch,
        generation: EngineGeneration::new(99),
        cancel: CancelFlag::default(),
    };
    let told = activator.spec(&start).unwrap().bootstrap.policy_account.expect("somebody is signed in");
    assert_eq!(told, format!("acct:{}", Sha256Digest::hash_bytes(SUBJECT.as_bytes()).to_hex()));
    let saved = std::fs::read(composition.layout.path(LayoutKey::PolicyCapabilityRules)).unwrap();
    let document: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(document["partitions"].as_object().unwrap().keys().collect::<Vec<_>>(), [&told]);
    assert!(!String::from_utf8_lossy(&saved).contains(SUBJECT));

    // The approval desk finds it: the same command shows no card and runs. The reply would not come if
    // a card stood.
    calls(&mut desk, "second", "reply-second");
    desk.replied(chat, "reply-second");

    // The engine finds what is kept under that name: it does not even ask. The rule is the one of the
    // project, saved for the user by the host's own writer, as the engine names projects its own way.
    let account = AccountId::new(SUBJECT).unwrap();
    let project = desk.host.workspaces_snapshot().open[0].project.clone();
    let scope = ApprovalScope::Project { project_id: project, workspace_key: String::new() };
    let rules = CapabilityRulesDocument::decode(&saved).unwrap();
    let rules = rules.rules_for(&partition_of(&scope, Some(&account)).unwrap());
    assert_eq!(rules.len(), 1);
    let everywhere = partition_of(&ApprovalScope::User, Some(&account)).unwrap();
    composition.policy.save_rules(&[everywhere], &rules).unwrap();
    let before = asked();
    calls(&mut desk, "third", "reply-third");
    desk.replied(chat, "reply-third");
    assert_eq!(asked(), before, "the engine asked nobody");

    assert_eq!(machine.model.turns().last().unwrap().texts("tool"), ["c5-always\n"; 3], "each of them ran");
    assert_eq!((machine.traffic.starts.load(Ordering::SeqCst), desk.frame_waits()), (1, (0, 0)));
    println!("path C: the rules are kept under {told}, the engine asked {before} times for 3 calls");
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}

/// A project is called what the engine that runs calls it. A repository that got its remote while its
/// folder was open has another name for whoever looks at it anew; what the user takes back is gone under
/// the one the engine goes by.
#[test]
fn what_is_taken_back_is_asked_about_again_by_an_engine_that_knows_the_project_by_an_earlier_name() {
    let machine = Machine::new("c5-renamed");
    machine.ran_before();
    let composition = machine.root.compose();
    let ask = json!({ "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] });
    write(composition.layout.path(LayoutKey::Config), ask.to_string().as_bytes());
    let project = machine.project();
    let git = |arguments: &[&str]| {
        let user = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
        let ran = Command::new("git").current_dir(project.as_str()).args(user).args(arguments).output().unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    };
    git(&["init", "--quiet"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
    let (host, _activator) = machine.start();
    let mut desk = Desk::new(host, &machine);
    let chat = desk.open(Surface::Models);
    desk.settle();
    desk.begin_chat(&machine, chat);
    let card = |part: &str| approval_part_key("conversation/approval", part);
    let asked = || machine.traffic.asked_in.lock().unwrap().len();
    let calls = |desk: &mut Desk, id: &'static str, reply: &'static str| {
        let input = json!({ "command": "echo c5-renamed", "description": "say it" });
        machine.model.answers_next(Answer::Calls { id, tool: "shell", input });
        machine.model.answers_next(Answer::Whole(reply));
        desk.send(chat, id);
    };
    calls(&mut desk, "first", "reply-first");
    desk.until("the card", |desk| desk.drawn(chat, &card("allow-always")));
    desk.press(chat, &card("allow-always"));
    desk.replied(chat, "reply-first");
    calls(&mut desk, "second", "reply-second");
    desk.replied(chat, "reply-second");
    let before = asked();

    git(&["remote", "add", "origin", "git@github.com:owner/repo.git"]);
    let settings = desk.open(Surface::Settings);
    let page = SettingsAction::SelectSection(feature_settings::SettingsSectionTab::Tools);
    desk.host.settings_action(desk.id(settings), page).unwrap();
    let rule = codepuppy_ui::list_item_key(feature_settings::allowed::ALLOWED_CONTENT, 0);
    let listed = |desk: &Desk| {
        let page = desk.host.page(desk.id(settings)).unwrap();
        page.component::<codepuppy_ui::components::Text>(&rule).map(|rule| rule.words.clone())
    };
    let allowed = codepuppy_ui::ChoiceLabel::from("echo c5-renamed".to_owned());
    desk.until("the rule", |desk| listed(desk).as_ref() == Some(&allowed));
    desk.press(settings, &codepuppy_ui::list_item_key(feature_settings::allowed::ALLOWED, 0));
    desk.until("the end of the rule", |desk| listed(desk).is_none() && desk.host.pending_background_jobs() == 0);

    calls(&mut desk, "third", "reply-third");
    desk.until("the card of the call that is not allowed any more", |desk| {
        assert!(!desk.rows(chat).iter().any(|row| row == "reply-third"), "it ran and nobody was asked");
        desk.drawn(chat, &card("deny"))
    });
    assert_eq!(asked(), before + 1, "the engine asked");
    desk.press(chat, &card("allow-once"));
    desk.replied(chat, "reply-third");
    let (report, _) = desk.end(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0));
}
