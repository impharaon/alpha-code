//! What the running engine reports by itself reaches the host here (design §4.9 RT-07, RT-10).
//!
//! Each poll takes what the event stream of the current engine delivered and applies it on the UI
//! thread, which waits for nothing: session events go to the timelines, and every read that follows
//! from a report (a history after a gap, the models an engine offers now) runs on the engine lane.
//! An approval goes to the desk on the host lane, after the decisions queued before it.

use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
use codepuppy_engine::{AskedBy, EngineApproval, EngineLiveNotification, EngineReadError};
use codepuppy_permissions::egress_cua::{ComputerUseClass, EgressDestination};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, OutboundTransport};
use codepuppy_permissions::rules::EXTERNAL_DIRECTORY_ACTION;
use codepuppy_session::ToolDisplaySnapshotV1;
use codepuppy_session::timeline::PartContent;

use super::approval_desk::EngineRequest;
use super::*;

/// Reports applied by one poll. The rest waits for the next one, so a burst never holds up a frame.
const REPORTS_PER_POLL: usize = 512;

/// What the engine reported and the host still has to act on.
#[derive(Default)]
pub(super) struct EngineNews {
    /// Sessions whose history has to be read, and those a read is under way for. A session is in both
    /// when something was missed after its read began.
    wanted: BTreeSet<SessionId>,
    reading: BTreeSet<SessionId>,
    /// The windows that opened a session whose history has not arrived yet, with what each was told
    /// about a read that failed.
    opened: BTreeMap<SessionId, BTreeMap<WindowId, Option<HostError>>>,
    models_wanted: bool,
    models_reading: bool,
    /// What the desk has not heard yet, in the order the engine said it.
    approvals: VecDeque<ApprovalNews>,
    /// Requests this engine no longer waits for; a read that began before may still list them.
    settled: BTreeSet<ApprovalRequestId>,
}

enum ApprovalNews {
    Asked(Box<EngineApproval>),
    Settled(ApprovalRequestId),
    /// The user stopped computer use: no answer before this one allows it any more.
    ComputerStopped,
}

type DeskWork = Box<dyn FnOnce(&mut ApprovalDesk) -> Result<(), ApprovalError> + Send>;

impl EngineNews {
    /// What no lane took yet.
    pub(super) fn waiting(&self) -> usize {
        self.wanted.len() + self.approvals.len() + usize::from(self.models_wanted)
    }

    /// What this host shows of `session` is not certain: its history is due.
    pub(super) fn read_again(&mut self, session: SessionId) {
        self.wanted.insert(session);
    }

    /// Whether a window that opened `session` still waits for its history.
    pub(super) fn is_awaited(&self, session: &SessionId) -> bool {
        self.opened.contains_key(session)
    }

    /// The user stopped computer use while the desk was still busy.
    pub(super) fn computer_stopped(&mut self) {
        self.approvals.push_back(ApprovalNews::ComputerStopped);
    }

    /// Another engine answers from now on; it knows nothing of the requests of the one before it.
    pub(super) fn engine_replaced(&mut self) {
        self.approvals.clear();
        self.settled.clear();
    }
}

impl HostCore {
    /// Applies what the current engine reported since the last poll.
    pub(super) fn follow_events(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.engine_generation;
        for report in engine.notifications(generation, REPORTS_PER_POLL) {
            self.engine_reported(generation, report);
        }
        self.submit_engine_reads(engine);
        self.tell_desk();
    }

    fn engine_reported(&mut self, generation: EngineGeneration, report: EngineLiveNotification) {
        match report {
            EngineLiveNotification::SessionEvent { session, event, .. } => {
                let waits = self.live_event(session.clone(), event) == LiveOutcome::Buffered;
                if waits && !self.server.news.reading.contains(&session) {
                    self.server.news.wanted.insert(session);
                }
            }
            // What the timelines hold is of an earlier stream: each waits for its history.
            EngineLiveNotification::Connected => {
                self.stream_changed(codepuppy_session::Command::StreamReconnected { generation });
            }
            EngineLiveNotification::Disconnected { .. }
            | EngineLiveNotification::GapDetected { .. }
            | EngineLiveNotification::Closed { .. } => {
                self.stream_changed(codepuppy_session::Command::StreamDisconnected);
            }
            EngineLiveNotification::HistoryRequired { session } => {
                self.server.news.wanted.insert(session);
            }
            EngineLiveNotification::ApprovalAsked(asked) => {
                self.server.news.approvals.push_back(ApprovalNews::Asked(Box::new(asked)));
            }
            EngineLiveNotification::ApprovalSettled { request, .. } => {
                self.server.news.settled.insert(request.clone());
                self.server.news.approvals.push_back(ApprovalNews::Settled(request));
            }
            EngineLiveNotification::ModelsChanged => self.server.news.models_wanted = true,
        }
    }

    /// The stream broke or came back: events may be missing, so the history of every session that
    /// now waits for it is read, also of one whose earlier read is still under way.
    fn stream_changed(&mut self, change: codepuppy_session::Command) {
        // Neither change can fail.
        self.session.apply(change).ok();
        let timelines = &self.session.snapshot().timelines;
        let waiting = timelines.iter().filter(|(_, timeline)| timeline.awaiting_snapshot());
        self.server.news.wanted.extend(waiting.map(|(session, _)| session.clone()));
        self.generation += 1;
    }

    /// Hands the reads that are due to the engine lane, one per session at a time. A lane that is
    /// full is asked again on the next poll.
    fn submit_engine_reads(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.engine_generation;
        let news = &self.server.news;
        let due: Vec<SessionId> = news.wanted.difference(&news.reading).cloned().collect();
        for session in due {
            let (engine, asked) = (Arc::clone(engine), session.clone());
            let work = move || {
                let read = engine.read_session(&asked, generation).map(Box::new);
                HostOutcome::SessionRead { session: asked, read }
            };
            if self.submit_job(None, HostJob::SessionRead { session: session.clone() }, work).is_err() {
                return;
            }
            self.server.news.wanted.remove(&session);
            self.server.news.reading.insert(session);
        }
        if self.server.news.models_wanted && !self.server.news.models_reading {
            let engine = Arc::clone(engine);
            let work = move || -> HostApply {
                engine.refresh_registration(generation);
                Box::new(|core, _, current| {
                    core.registration_read(current);
                    None
                })
            };
            let unread = |core: &mut HostCore, _: &ReceiptTag| core.registration_read(false);
            if self.submit_lane_work_or(None, LaneName::Engine, unread, work).is_ok() {
                self.server.news.models_wanted = false;
                self.server.news.models_reading = true;
            }
        }
    }

    /// A read of `session` ended; `None` when its engine is gone or it says nothing any more. A
    /// history that could not be read leaves the session waiting: the next event of it, the stream
    /// coming back, or opening it once more asks again.
    pub(super) fn session_read(&mut self, session: SessionId, read: Option<SessionRead>) {
        self.server.news.reading.remove(&session);
        let Some(SessionRead { history, approvals }) = read else {
            return self.history_unread(&session, ControlFailure::EngineOffline.into());
        };
        let merged = match history {
            Ok(snapshot) => self.history_arrived(session.clone(), snapshot).map_err(|_| ControlFailure::Refused.into()),
            Err(EngineReadError::SessionNotFound) => {
                Err(HostError::OperationRefused(codepuppy_ui::Message::ConversationRejectedSessionGone))
            }
            Err(EngineReadError::Unavailable(_)) => Err(ControlFailure::EngineOffline.into()),
            Err(EngineReadError::Refused | EngineReadError::Malformed) => Err(ControlFailure::Refused.into()),
        };
        match merged {
            Ok(report) => {
                if report.needs_another_snapshot {
                    self.server.news.wanted.insert(session.clone());
                }
                self.history_read(&session);
            }
            Err(failure) => self.history_unread(&session, failure),
        }
        for asked in approvals.unwrap_or_default() {
            let shown = self.approvals.view.pending.iter().any(|pending| pending.request == asked.request);
            if !shown && !self.server.news.settled.contains(&asked.request) {
                self.server.news.approvals.push_back(ApprovalNews::Asked(Box::new(asked)));
            }
        }
    }

    /// `window` opened `session`: its history is due, and a read that fails is reported there. What
    /// an earlier read was reported with goes.
    pub(super) fn read_for(&mut self, window: WindowId, session: SessionId) {
        let told = self.server.news.opened.entry(session.clone()).or_default().insert(window, None);
        self.take_back(window, told.flatten());
        self.server.news.read_again(session);
    }

    /// The history of `session` is here. A window that was told it is not shows no failure any more.
    fn history_read(&mut self, session: &SessionId) {
        for (window, told) in self.server.news.opened.remove(session).unwrap_or_default() {
            self.take_back(window, told);
        }
    }

    /// `window` no longer shows the failure it was `told`; one of something else stays.
    fn take_back(&mut self, window: WindowId, told: Option<HostError>) {
        if let Some(state) = self.windows.get_mut(&window)
            && told.is_some()
            && state.job_error == told
        {
            state.job_error = None;
        }
    }

    /// The history of `session` could not be read. A window that opened it and has nothing of it to
    /// show says so once; it can be opened again there.
    fn history_unread(&mut self, session: &SessionId, failure: HostError) {
        let shown = self.session.snapshot().timeline(session).is_some_and(|held| !held.messages().is_empty());
        let Some(opened) = self.server.news.opened.get_mut(session) else { return };
        opened.retain(|window, told| {
            let there =
                |state: &&mut WindowState| state.chat.as_ref().and_then(|chat| chat.session.as_ref()) == Some(session);
            let Some(state) = self.windows.get_mut(window).filter(there) else { return false };
            if !shown && told.is_none() {
                state.job_error = Some(failure.clone());
                *told = Some(failure.clone());
            }
            true
        });
        if opened.is_empty() {
            self.server.news.opened.remove(session);
        }
        self.generation += 1;
    }

    /// The registrations were read again; `current` while they are those of the running engine.
    fn registration_read(&mut self, current: bool) {
        self.server.news.models_reading = false;
        if current {
            self.registrations += 1;
            // A failed read leaves the facts unknown, which the snapshot says.
            self.models.refresh().ok();
        }
    }

    /// Hands what the engine said about approvals to the desk, in order, on the host lane. The desk
    /// takes nothing while it still has to move on to the current fence.
    pub(super) fn tell_desk(&mut self) {
        while self.approvals.fence_due.is_none() {
            let Some(news) = self.server.news.approvals.pop_front() else { return };
            let work = match &news {
                ApprovalNews::Asked(asked) => self.ask_desk(asked),
                ApprovalNews::Settled(request) => {
                    let request = request.clone();
                    Some(Box::new(move |desk: &mut ApprovalDesk| {
                        desk.settled_by_engine(&request);
                        Ok(())
                    }) as DeskWork)
                }
                ApprovalNews::ComputerStopped => Some(Box::new(|desk: &mut ApprovalDesk| {
                    desk.computer_use().stop();
                    Ok(())
                }) as DeskWork),
            };
            let Some(work) = work else { continue };
            let desk = Arc::clone(&self.approvals.desk);
            let queued = self.submit_job(None, HostJob::Approval, move || {
                let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
                let result = work(&mut desk).map(|()| None);
                HostOutcome::Approval { result, view: Box::new(ApprovalsView::of(&desk)) }
            });
            if queued.is_err() {
                self.server.news.approvals.push_front(news);
                return;
            }
        }
    }

    /// The desk's part of taking `asked`; `None` for a request no window here can decide.
    fn ask_desk(&self, asked: &EngineApproval) -> Option<DeskWork> {
        let (facts, title) = presented_facts(self.session.snapshot(), asked)?;
        self.admit_request(asked.fence.engine_generation, &facts).ok()?;
        let origin = self.approval_origin(&asked.session, facts.workspace_directory.as_ref());
        let (request, session) = (asked.request.clone(), asked.session.clone());
        let (fence, clock) = (self.fence(), Arc::clone(&self.clock));
        let account = self.account.host.as_ref().and_then(|account| account.service.snapshot().account.clone());
        let policy = self.approvals.policy.clone();
        let users_own = is_the_users_to_answer(asked);
        let said = said_by_the_engine(asked);
        let protected = Arc::clone(&self.approvals.protected);
        Some(Box::new(move |desk| {
            desk.ask(request.clone(), session, facts, title, fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
            desk.bind_engine_request(&request, said);
            desk.look_up_rule(&request, account.as_ref(), &policy);
            if !users_own {
                desk.look_up_policy(&request, account.as_ref(), &policy, &protected());
            }
            Ok(())
        }))
    }

    /// Waits for the reads that follow from what the engine reported so far. Off the frame only.
    pub(super) fn finish_engine_reads(&mut self) {
        let Some(engine) = self.server.engine.clone() else { return };
        loop {
            self.submit_engine_reads(&engine);
            let ended = self.engine_reads.finish();
            if !self.absorb_jobs(ended) {
                break;
            }
        }
        self.submit_due_fence();
        self.tell_desk();
    }
}

/// The facts of an approval card and its title: the tool as the request itself names it or else as its
/// own card in the timeline does, and everything it asks to use. A request may come before its call was
/// reported. A tool nothing vouches for is taken for a plugin's.
fn presented_facts(session: &SessionSnapshot, asked: &EngineApproval) -> Option<(ApprovalFacts, String)> {
    let card = asked.source.as_ref().and_then(|source| {
        let message = session.timeline(&asked.session)?.message(&source.message)?;
        let part = format!("tool:{}", source.call);
        message.parts.iter().find(|known| known.id.as_str() == part).and_then(|part| match &part.content {
            PartContent::ToolCall(call) => Some(&call.display),
            _ => None,
        })
    });
    let named = asked.tool().or_else(|| card.map(|tool| (tool.origin, tool.canonical_id.clone())));
    let action = match computer_use(&asked.action, named.as_ref()) {
        Some(class) => ApprovalAction::ComputerUse { class },
        None if installs(asked) => ApprovalAction::PackageInstall,
        None => requested_action(asked),
    };
    let (origin, canonical_tool_id) = match named {
        Some(tool) => tool,
        None => (ToolOrigin::Plugin, unknown_tool(&asked.action)?),
    };
    let title = card.map_or(asked.action.as_str(), |tool: &ToolDisplaySnapshotV1| tool.title.as_str());
    let facts = ApprovalFacts {
        namespace: (origin == ToolOrigin::Mcp)
            .then(|| canonical_tool_id.as_str().split(':').nth(1).map(str::to_owned))
            .flatten(),
        canonical_tool_id,
        origin,
        action,
        normalized_resources: asked.resources.clone(),
        binding_evidence_digest: None,
        workspace_directory: asked.directory.clone().ok(),
        target_identity: None,
    };
    Some((facts, format!("{title}: {}", asked.resources.join("\n"))))
}

/// What the rules of the user are looked up for. Those for a tool by its identity are written for the
/// resource `*` (`rulesetIdentityEffect` of `packages/ext/src/policy/gate.ts`).
fn said_by_the_engine(asked: &EngineApproval) -> EngineRequest {
    let whole_tool = asked.tool().map(|_| String::from("*"));
    EngineRequest {
        action: asked.action.clone(),
        resources: asked.resources.iter().cloned().chain(whole_tool).collect(),
        by_rule: asked.asked_by() == Some(AskedBy::Rule),
    }
}

/// Whether `asked` puts software on this computer, whether or not the engine could name it.
fn installs(asked: &EngineApproval) -> bool {
    asked.asked_by() == Some(AskedBy::Install)
        || asked.metadata.get("policy").is_some_and(|policy| policy.get("install").is_some())
}

/// Whether `asked` opens a folder outside the workspace or installs code that runs on this computer.
/// No setting answers that for the user (`autoApprovable` in
/// `packages/ui-mac/src/renderer/codepuppy-ui/permission-auto-approve.ts`), nor what is asked for a
/// reason this build does not know.
fn is_the_users_to_answer(asked: &EngineApproval) -> bool {
    const HUB: &str = "codepuppy_hub_";
    let of_the_hub = asked
        .tool()
        .is_some_and(|(_, tool)| tool.as_str().rsplit(':').next().is_some_and(|name| name.starts_with(HUB)));
    asked.action == EXTERNAL_DIRECTORY_ACTION
        || asked.action.starts_with(HUB)
        || of_the_hub
        || asked.metadata.get("directoryAccess").is_some()
        || installs(asked)
        || asked.asked_by() == Some(AskedBy::Unknown)
}

/// The id of a tool only its permission action is known of.
fn unknown_tool(action: &str) -> Option<CanonicalToolId> {
    let id = |name: &str| CanonicalToolId::new(format!("plugin::{name}"));
    id(action).or_else(|_| id("unknown")).ok()
}

/// The name of the computer-use driver among the engine's MCP servers.
const COMPUTER_USE: &str = "codepuppy-computer-use";

/// What a request does with the computer; `None` when it is no request of the computer-use driver.
/// The gate asks for the driver's tools by their identity, the engine names them
/// `codepuppy-computer-use_<tool>`; `cua_<tool>` is the same tool under the driver's own name, and
/// `computer` and `computer_use` do whatever they are told. A call that is known to be another server's
/// stays that server's, whatever its tool is called: what the user allows the driver is not for it.
fn computer_use(action: &str, tool: Option<&(ToolOrigin, CanonicalToolId)>) -> Option<ComputerUseClass> {
    let of_the_driver = |id: &str| -> Option<ComputerUseClass> {
        id.strip_prefix("mcp:")?.strip_prefix(COMPUTER_USE)?.strip_prefix(':').map(computer_use_class)
    };
    if let Some(class) = of_the_driver(action) {
        return Some(class);
    }
    if let Some((ToolOrigin::Mcp, id)) = tool {
        return of_the_driver(id.as_str());
    }
    if matches!(action, "computer" | "computer_use") {
        return Some(ComputerUseClass::Act);
    }
    let own = action.strip_prefix(COMPUTER_USE).and_then(|rest| rest.strip_prefix('_'));
    action.strip_prefix("cua_").or(own).map(computer_use_class)
}

/// The class of a tool of the driver (`COMPUTER_USE_TOOLS` of `computer-use-service.ts`). One this
/// build does not know may do anything.
fn computer_use_class(name: &str) -> ComputerUseClass {
    match name {
        "get_guide"
        | "check_permissions"
        | "get_screen_size"
        | "list_apps"
        | "list_windows"
        | "get_window_state"
        | "get_accessibility_tree"
        | "get_desktop_state"
        | "get_cursor_position"
        | "zoom"
        | "verify_state"
        | "get_browser_state"
        | "get_agent_cursor_state"
        | "get_session"
        | "list_sessions"
        | "get_config"
        | "get_recording_state"
        | "health_report"
        | "debug_window_info" => ComputerUseClass::Observe,
        name if name == "page" || name.starts_with("browser_") => ComputerUseClass::Page,
        _ => ComputerUseClass::Act,
    }
}

/// What the engine's permission action does. An action this build does not know, or a request that
/// does not state its destination plainly, stays the tool's own.
fn requested_action(asked: &EngineApproval) -> ApprovalAction {
    match asked.action.as_str() {
        "read" | "glob" | "grep" => ApprovalAction::Read,
        "edit" => ApprovalAction::Write,
        "shell" | "bash" => ApprovalAction::Shell { program: asked.resources.first().cloned().unwrap_or_default() },
        "webfetch" => match asked.resources.as_slice() {
            [url] => outbound(url).unwrap_or(ApprovalAction::Tool),
            _ => ApprovalAction::Tool,
        },
        _ => ApprovalAction::Tool,
    }
}

fn outbound(url: &str) -> Option<ApprovalAction> {
    let (scheme, rest) = url.split_once("://")?;
    let (transport, standard) = match scheme.to_ascii_lowercase().as_str() {
        "https" => (OutboundTransport::Https, 443),
        "http" => (OutboundTransport::Cleartext, 80),
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let address = authority.rsplit('@').next()?;
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (address, standard),
    };
    let destination = EgressDestination::new(host, port).ok()?;
    Some(ApprovalAction::Outbound { destination, transport })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{
        PartId, RiskClassification, ServerOwner, StagedPromptRef, ToolAuthority, ToolLocation,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::EngineModelFacts;
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_engine::{ApprovalSource, EngineReadError, ExchangeFailure};
    use codepuppy_permissions::DomainError as Refusal;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, ComputerUseError};
    use codepuppy_session::timeline::{
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageRole, PartPayload, TextPart, TimelineEvent,
    };
    use codepuppy_session::tool_display::{ReportedToolCall, ToolCallStatus};
    use codepuppy_workspace::DeepLinkRoute;

    use super::*;
    use crate::composition::engine::{
        EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite, EngineStart,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport};

    // ── an engine that runs in this process ─────────────────────────────────────────────────

    /// An engine that answers history reads with what `histories` holds, says what `says` holds and
    /// keeps the answers it was given.
    #[derive(Default)]
    struct Engine {
        generation: Mutex<Option<EngineGeneration>>,
        histories: Mutex<VecDeque<Result<HistorySnapshot, EngineReadError>>>,
        says: Mutex<VecDeque<EngineLiveNotification>>,
        /// The requests it got an answer to, and whether they were allowed.
        answers: Mutex<Vec<(String, bool)>>,
        /// How many of the next answers it refuses to take.
        refuses: Mutex<u32>,
    }

    /// The engine as each of its ports.
    struct Handle(Arc<Engine>);

    fn unanswered<E>() -> MutationFailure<E> {
        MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
    }

    impl EngineActivatorPort for Handle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            *self.0.generation.lock().unwrap() = Some(start.generation);
            let ports = Arc::new(Handle(Arc::clone(&self.0)));
            Ok(EngineRuntimePorts {
                instance: EngineInstanceId(1),
                generation: start.generation,
                prompts: ports.clone(),
                control: ports.clone(),
                approvals: ports.clone(),
                registration: ports.clone(),
                automation: ports.clone(),
                live: ports,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}
    }

    impl codepuppy_session::PromptTransportPort for Handle {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for Handle {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    impl EngineControlPort for Handle {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Ok(())
        }
    }

    impl ApprovalReplyPort for Handle {
        fn reply_once(&self, request: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<Refusal>> {
            self.0.answers.lock().unwrap().push((request.as_str().to_owned(), true));
            let mut refuses = self.0.refuses.lock().unwrap();
            if *refuses > 0 {
                *refuses -= 1;
                return Err(MutationFailure::definite(Refusal::ReplyRefused));
            }
            Ok(())
        }

        fn reply_reject(&self, request: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<Refusal>> {
            self.0.answers.lock().unwrap().push((request.as_str().to_owned(), false));
            Ok(())
        }
    }

    impl codepuppy_models::RegistrationSource for Handle {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            let generation = self.0.generation.lock().unwrap().unwrap();
            Ok(EngineModelsSnapshot { generation, facts: EngineModelFacts::Ready(Vec::new()) })
        }
    }

    impl codepuppy_automation::AutomationEnginePort for Handle {
        fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
            StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    impl EngineLivePort for Handle {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            self.0.says.lock().unwrap().pop_front()
        }

        fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            let next = self.0.histories.lock().unwrap().pop_front();
            let generation = self.0.generation.lock().unwrap().unwrap();
            next.unwrap_or(Err(EngineReadError::Refused)).map(|history| HistorySnapshot { generation, ..history })
        }

        fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            Ok(Vec::new())
        }
    }

    /// An application whose engine is `engine`, started when it is first needed.
    fn application(name: &str, engine: &Arc<Engine>) -> DesktopHost {
        // What an earlier run of the test kept, like a rule, is not of this one.
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        let folder = std::env::temp_dir().join(format!("cp-engine-events-{started}-{name}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let mut environment = crate::HostEnvironment::system(|_| None);
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(&folder),
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
        };
        let (clock, ids) = (Arc::clone(&environment.clock), Arc::clone(&environment.ids));
        let diagnostics = Arc::clone(&environment.diagnostics);
        let lazy = Arc::new(LazyEngine::new(Arc::new(Handle(Arc::clone(engine))), site, clock, ids, diagnostics));
        environment.prompts = Some(lazy.clone());
        environment.approvals = Some(lazy.clone());
        environment.engine_generation = EngineGeneration::new(1);
        environment.engine = Some(lazy);
        let config = crate::HostConfig {
            workspace: Some(CanonicalDirectory::new(folder.to_str().unwrap()).unwrap()),
            account: AccountFacts {
                epoch: AccountEpoch::new(1),
                logged_in: false,
                account_usable: false,
                verified: false,
            },
            catalog: CatalogFacts::default(),
            locale: Locale::ZhCn,
        };
        composition.desktop_host(config, environment)
    }

    /// Everything queued lands, and the engine is heard.
    fn settle(host: &DesktopHost) {
        for _ in 0..3 {
            host.flush_background();
            host.poll_background();
        }
        host.flush_background();
    }

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    // ── the history of a chat that is opened ────────────────────────────────────────────────

    /// A history that holds one message, as of the event `seq`.
    fn history(seq: u64) -> HistorySnapshot {
        let text = PartPayload::Text(TextPart { text: String::from("hello") });
        HistorySnapshot {
            generation: EngineGeneration::new(1),
            seq: EventSeq::new(seq),
            messages: vec![HistoryMessage {
                id: MessageId::new("msg_1").unwrap(),
                role: MessageRole::User,
                turn_id: None,
                parts: vec![HistoryPart { id: PartId::new("prt_1").unwrap(), payload: text }],
            }],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
        }
    }

    /// How a window comes to show a chat.
    type Open = fn(&DesktopHost, WindowId, &str);

    #[test]
    fn a_chat_whose_history_cannot_be_read_says_so_where_it_was_opened_and_can_be_opened_again() {
        let by_link = |host: &DesktopHost, window, id: &str| {
            let route = DeepLinkRoute::OpenChat { directory: None, session_id: Some(session(id)), prompt: None };
            host.core.borrow_mut().arrive(window, &route, None);
        };
        let by_press = |host: &DesktopHost, window, id: &str| {
            host.open_chat_session(window, Some(session(id))).unwrap();
        };
        let ways: [(&str, Open); 2] = [("ses_link", by_link), ("ses_press", by_press)];
        for (id, open) in ways {
            let engine = Arc::<Engine>::default();
            let host = application(id, &engine);
            let (window, other) =
                (host.open_window(Surface::Conversation).window(), host.open_window(Surface::Conversation).window());
            let shown = || {
                let core = host.core.borrow();
                core.session.snapshot().timeline(&session(id)).map_or(0, |timeline| timeline.messages().len())
            };
            for (answer, said) in [
                (
                    Err(EngineReadError::SessionNotFound),
                    HostError::OperationRefused(codepuppy_ui::Message::ConversationRejectedSessionGone),
                ),
                (Err(EngineReadError::Malformed), ControlFailure::Refused.into()),
                (
                    Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout))),
                    ControlFailure::EngineOffline.into(),
                ),
            ] {
                engine.histories.lock().unwrap().push_back(answer);
                open(&host, window, id);
                settle(&host);
                assert_eq!((shown(), host.job_error(window)), (0, Some(said)), "{id}");
                assert_eq!(host.job_error(other), None, "{id}: nobody asked for it there");
                assert!(engine.histories.lock().unwrap().is_empty(), "{id}: it was read again");
            }
            // A turn that starts there says nothing of what was said before.
            let generation = host.core.borrow().server.engine_generation;
            let started = TimelineEvent::ExecutionStarted { turn_id: None };
            host.session_live_event(session(id), LiveEvent { generation, seq: EventSeq::new(1), event: started });
            engine.histories.lock().unwrap().push_back(Ok(history(2)));
            open(&host, window, id);
            settle(&host);
            assert_eq!((shown(), host.job_error(window)), (1, None), "{id}");

            // Shown once, it is not read again for each window that opens it.
            open(&host, other, id);
            settle(&host);
            assert_eq!((shown(), host.job_error(other)), (1, None), "{id}");
        }
    }

    // ── computer use ────────────────────────────────────────────────────────────────────────

    /// The engine asks to run `action` in `session`, for the tool call `call` if it names one.
    fn ask(host: &DesktopHost, engine: &Engine, request: &str, action: &str, call: Option<&str>) {
        ask_for(host, engine, request, (action, &["*"]), call);
    }

    /// The same for the `resources` of the action.
    fn ask_for(
        host: &DesktopHost,
        engine: &Engine,
        request: &str,
        (action, resources): (&str, &[&str]),
        call: Option<&str>,
    ) {
        ask_with(host, engine, request, (action, resources, serde_json::Value::Null), call);
    }

    /// The same with what the engine says about it.
    fn ask_with(
        host: &DesktopHost,
        engine: &Engine,
        request: &str,
        (action, resources, metadata): (&str, &[&str], serde_json::Value),
        call: Option<&str>,
    ) {
        let core = host.core.borrow();
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(EngineApproval {
            request: ApprovalRequestId::new(request).unwrap(),
            session: session("ses_1"),
            fence: core.fence(),
            directory: Ok(core.workspace.service.snapshot().open[0].directory.clone()),
            action: action.to_owned(),
            resources: resources.iter().map(|resource| (*resource).to_owned()).collect(),
            source: call
                .map(|call| ApprovalSource { message: MessageId::new("msg_1").unwrap(), call: call.to_owned() }),
            metadata,
            message: None,
        }));
        drop(core);
        settle(host);
    }

    /// The tool of the call `call` in the running turn, as its card names it.
    fn call_tool(host: &DesktopHost, seq: u64, call: &str, canonical: &str, origin: ToolOrigin) {
        let tool = ReportedToolCall {
            canonical_id: CanonicalToolId::new(canonical).unwrap(),
            origin,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: ToolCallStatus::Running,
            title: String::from("tool"),
            summary: String::new(),
        };
        let event = TimelineEvent::PartUpserted {
            message_id: MessageId::new("msg_1").unwrap(),
            part_id: PartId::new(format!("tool:{call}")).unwrap(),
            part: PartPayload::ToolCall(tool),
        };
        let generation = host.core.borrow().server.engine_generation;
        host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(seq), event });
    }

    /// An application that shows the chat `ses_1`, which its engine knows.
    fn chat(name: &str) -> (DesktopHost, Arc<Engine>, WindowId) {
        let engine = Arc::<Engine>::default();
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let host = application(name, &engine);
        let window = host.open_window(Surface::Conversation).window();
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        (host, engine, window)
    }

    #[test]
    fn a_request_to_use_the_computer_is_shown_as_one_by_what_its_tool_does() {
        use ComputerUseClass::{Act, Observe, Page};
        let (host, engine, _) = chat("computer-class");
        call_tool(&host, 2, "call_own", "mcp:codepuppy-computer-use:get_window_state", ToolOrigin::Mcp);
        call_tool(&host, 3, "call_other", "mcp:remote:cua_click", ToolOrigin::Mcp);
        for (index, (action, call, class)) in [
            ("computer", None, Some(Act)),
            ("computer_use", None, Some(Act)),
            ("cua_click", None, Some(Act)),
            ("cua_get_window_state", None, Some(Observe)),
            ("codepuppy-computer-use_browser_click", None, Some(Page)),
            ("codepuppy-computer-use_page", None, Some(Page)),
            // One this build does not know may do anything.
            ("codepuppy-computer-use_brand_new", None, Some(Act)),
            ("codepuppy-computer-use_get_window_state", Some("call_own"), Some(Observe)),
            // Another server's tool does not become the driver by its name.
            ("remote_cua_click", Some("call_other"), None),
            ("cua_click", Some("call_other"), None),
            ("computers", None, None),
        ]
        .into_iter()
        .enumerate()
        {
            let request = format!("per_{index}");
            ask(&host, &engine, &request, action, call);
            let asked = host.pending_approvals();
            let asked = asked.iter().find(|pending| pending.request.as_str() == request).unwrap();
            let expected = class.map_or(ApprovalAction::Tool, |class| ApprovalAction::ComputerUse { class });
            assert_eq!(asked.facts.action, expected, "{action} {call:?}");
        }
    }

    /// What the gate of the extension says of a tool it asks for by its identity (`confirm` of
    /// `packages/ext/src/policy/gate.ts`; the install is the one of `plugin-host.test.ts`, whose package
    /// the desktop could not verify and so does not name).
    fn gate(canonical: &str, asked_by: &str) -> serde_json::Value {
        serde_json::json!({ "policy": { "directory": "/work", "canonical": canonical, "askedBy": asked_by } })
    }

    /// The engine asks before it reports the call, so no card names the tool yet.
    #[test]
    fn a_request_that_comes_before_its_call_keeps_the_identity_of_its_tool() {
        use ComputerUseClass::{Act, Observe, Page};
        let (host, engine, window) = chat("identity-first");
        approve_automatically(&host, window, true);
        let computer = |class| ApprovalAction::ComputerUse { class };
        let asks = [
            ("mcp:codepuppy-computer-use:get_window_state", "policy", ToolOrigin::Mcp, computer(Observe), false),
            ("mcp:codepuppy-computer-use:browser_click", "policy", ToolOrigin::Mcp, computer(Page), false),
            ("mcp:codepuppy-computer-use:brand_new", "policy", ToolOrigin::Mcp, computer(Act), false),
            ("plugin::codepuppy_hub_install", "install", ToolOrigin::Plugin, ApprovalAction::PackageInstall, false),
            ("plugin:acme:add", "install", ToolOrigin::Plugin, ApprovalAction::PackageInstall, false),
            ("plugin:codepuppy-cloud:cloud_dispatch", "policy", ToolOrigin::Plugin, ApprovalAction::Tool, false),
            // A rule asks each time; why the others are asked for is not known to this build.
            ("mcp:github:create_issue", "ruleset", ToolOrigin::Mcp, ApprovalAction::Tool, false),
            ("mcp:github:create_issue", "egress", ToolOrigin::Mcp, ApprovalAction::Tool, false),
            ("plugin:acme:deploy", "directory", ToolOrigin::Plugin, ApprovalAction::Tool, false),
            ("mcp:github:create_issue", "policy", ToolOrigin::Mcp, ApprovalAction::Tool, true),
            ("plugin:acme:deploy", "policy", ToolOrigin::Plugin, ApprovalAction::Tool, true),
            // Its name is that of the driver, its server is not.
            ("mcp:remote:cua_click", "policy", ToolOrigin::Mcp, ApprovalAction::Tool, true),
        ];
        for (index, (canonical, asked_by, origin, action, passes)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            let call = format!("call_{index}");
            let resource = format!("call:{call}");
            ask_with(&host, &engine, &request, (canonical, &[&resource], gate(canonical, asked_by)), Some(&call));
            let what = format!("{canonical} {asked_by}");
            if passes {
                assert_eq!(answered_and_waiting(&host, &engine), (allowed(&[&request]), Vec::new()), "{what}");
            } else {
                assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{what}");
                let facts = host.pending_approvals()[0].facts.clone();
                let server = canonical.split(':').nth(1).filter(|_| origin == ToolOrigin::Mcp);
                assert_eq!((facts.origin, facts.namespace.as_deref()), (origin, server), "{what}");
                assert_eq!((facts.canonical_tool_id.as_str(), facts.action), (canonical, action), "{what}");
                host.run_command(window, Command::ApprovalDeny).unwrap();
                settle(&host);
            }
            engine.answers.lock().unwrap().clear();
        }
    }

    #[test]
    fn a_command_allowed_for_good_is_not_asked_about_again_and_no_other_one_is_allowed_with_it() {
        let (host, engine, window) = chat("command-rule");
        let answered = || engine.answers.lock().unwrap().iter().map(|(request, _)| request.clone()).collect::<Vec<_>>();
        let waits = || host.pending_approvals().iter().map(|card| card.request.to_string()).collect::<Vec<_>>();
        ask_for(&host, &engine, "per_1", ("shell", &["cargo test"]), None);
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        ask_for(&host, &engine, "per_2", ("shell", &["cargo test"]), None);
        assert_eq!((answered(), waits()), (vec!["per_1".to_owned()], vec!["per_2".to_owned()]), "once is once");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);

        ask_for(&host, &engine, "per_3", ("shell", &["cargo test"]), None);
        assert_eq!((answered(), waits()), (["per_1", "per_2", "per_3"].map(str::to_owned).to_vec(), Vec::new()));
        for (request, other) in [("per_4", "cargo test --release"), ("per_5", "cargo *")] {
            ask_for(&host, &engine, request, ("shell", &[other]), None);
            assert_eq!((answered().len(), waits()), (3, vec![request.to_owned()]), "{other}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().pop();
        }
    }

    /// The engine's parser states `echo hello pwd` as one command and `echo hello && pwd` as two.
    #[test]
    fn allowing_one_command_for_good_does_not_allow_two_that_are_spelled_with_the_same_words() {
        let one: &[&str] = &["echo hello pwd"];
        let two: &[&str] = &["echo hello", "pwd"];
        for (name, allowed, other) in [("one-command", one, two), ("two-commands", two, one)] {
            let (host, engine, window) = chat(name);
            let answered = || engine.answers.lock().unwrap().len();
            ask_for(&host, &engine, "per_1", ("shell", allowed), None);
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            ask_for(&host, &engine, "per_2", ("shell", allowed), None);
            assert_eq!(
                (answered(), host.pending_approvals().len()),
                (2, 0),
                "{name}: the same call is not asked about"
            );
            ask_for(&host, &engine, "per_3", ("shell", other), None);
            let waits = host.pending_approvals();
            assert_eq!((answered(), waits.len()), (2, 1), "{name}: {other:?} waits for the user");
        }
    }

    #[test]
    fn computer_use_allowed_for_the_session_ends_at_once_when_the_user_stops() {
        let (host, engine, window) = chat("computer-session");
        let clock = Arc::clone(&host.core.borrow().clock);
        let may_act = || host.computer_use().authorize(&session("ses_1"), clock.as_ref());
        let answered = || engine.answers.lock().unwrap().clone();
        let allowed = |request: &str| (request.to_owned(), true);
        let offers_always = || match host.page(window).unwrap().find("conversation/approval") {
            Some(Node::ApprovalBanner { allow_always_cmd, scope_detail, .. }) => {
                Some((allow_always_cmd.is_some(), scope_detail.contains("本次会话内允许")))
            }
            _ => None,
        };
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant));

        ask(&host, &engine, "per_1", "computer_use", None);
        assert_eq!(offers_always(), Some((true, true)), "it says how long it is allowed for");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!((host.job_error(window), may_act()), (None, Ok(())));
        ask(&host, &engine, "per_2", "cua_click", None);
        assert_eq!((answered(), offers_always()), (vec![allowed("per_1"), allowed("per_2")], None), "without asking");

        host.run_command(window, Command::ConversationStop).ok();
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant), "before anything else happens");
        ask(&host, &engine, "per_3", "cua_click", None);
        assert_eq!((answered().len(), offers_always()), (2, Some((true, true))), "and the user is asked again");

        // An answer that is still on its way when the user stops allows nothing afterwards either.
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        host.run_command(window, Command::ConversationStop).ok();
        settle(&host);
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant));

        // A single approval is for one call.
        ask(&host, &engine, "per_4", "cua_click", None);
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!((may_act(), may_act()), (Ok(()), Err(ComputerUseError::NoGrant)));
    }

    // ── permissions approved automatically ──────────────────────────────────────────────────

    /// Sets the switch of the settings page and waits until it is saved.
    fn approve_automatically(host: &DesktopHost, window: WindowId, on: bool) {
        host.settings_action(window, SettingsAction::SetAutoApprove(on)).unwrap();
        settle(host);
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.permissions.auto_approve), Some(on));
    }

    /// The requests the engine got an answer to, and those that wait for the user.
    fn answered_and_waiting(host: &DesktopHost, engine: &Engine) -> (Vec<(String, bool)>, Vec<String>) {
        let waiting = host.pending_approvals().iter().map(|card| card.request.to_string()).collect();
        (engine.answers.lock().unwrap().clone(), waiting)
    }

    fn allowed(requests: &[&str]) -> Vec<(String, bool)> {
        requests.iter().map(|request| ((*request).to_owned(), true)).collect()
    }

    #[test]
    fn permissions_approved_automatically_answer_once_for_as_long_as_the_switch_is_on() {
        let (host, engine, window) = chat("auto-approve");
        ask_for(&host, &engine, "per_waits", ("shell", &["cargo build"]), None);
        assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![String::from("per_waits")]), "it is off");

        // What waits already is answered as well: the user no longer wants to be asked about it.
        approve_automatically(&host, window, true);
        assert_eq!(answered_and_waiting(&host, &engine), (allowed(&["per_waits"]), Vec::new()));
        ask_for(&host, &engine, "per_shell", ("shell", &["cargo test"]), None);
        ask_for(&host, &engine, "per_edit", ("edit", &["src/main.rs"]), None);
        ask_for(&host, &engine, "per_fetch", ("webfetch", &["https://example.com/"]), None);
        ask(&host, &engine, "per_tool", "some_plugin_tool", None);
        let all = ["per_waits", "per_shell", "per_edit", "per_fetch", "per_tool"];
        assert_eq!(answered_and_waiting(&host, &engine), (allowed(&all), Vec::new()));

        // Nothing was remembered: the very same calls wait for the user once it is off again.
        let policy = host.core.borrow().approvals.policy.clone();
        let rules = policy.read(codepuppy_storage::PolicyDocument::CapabilityRules);
        assert_eq!(rules, Ok(RawReadOutcome::Missing));
        approve_automatically(&host, window, false);
        ask_for(&host, &engine, "per_again", ("shell", &["cargo test"]), None);
        assert_eq!(answered_and_waiting(&host, &engine), (allowed(&all), vec![String::from("per_again")]));
    }

    #[test]
    fn a_policy_that_cannot_be_read_leaves_every_call_to_the_user() {
        use codepuppy_storage::PolicyDocument::{CapabilityRules, GovernanceMaterialized};
        for (name, document) in [("auto-rules", CapabilityRules), ("auto-governance", GovernanceMaterialized)] {
            let (host, engine, window) = chat(name);
            approve_automatically(&host, window, true);
            let policy = host.core.borrow().approvals.policy.clone();
            ask_for(&host, &engine, "per_before", ("shell", &["cargo test"]), None);
            policy.commit(document, b"{ broken").unwrap();
            ask_for(&host, &engine, "per_after", ("shell", &["cargo test"]), None);
            let expected = (allowed(&["per_before"]), vec![String::from("per_after")]);
            assert_eq!(answered_and_waiting(&host, &engine), expected, "{document:?}");
        }
    }

    #[test]
    fn what_is_the_users_own_to_give_is_asked_about_however_permissions_are_approved() {
        use serde_json::{Value, json};
        let (host, engine, window) = chat("auto-asks");
        approve_automatically(&host, window, true);
        call_tool(&host, 2, "call_cloud", "plugin:codepuppy-cloud:cloud_dispatch", ToolOrigin::Plugin);
        let asks: [(&str, &[&str], Value, Option<&str>); 10] = [
            ("external_directory", &["/tmp/other/*"], Value::Null, None),
            ("shell", &["ls"], json!({ "directoryAccess": { "path": "/tmp/other" } }), None),
            ("edit", &["/tmp/other/notes.md"], Value::Null, None),
            ("edit", &["src/main.rs", "../other/notes.md"], Value::Null, None),
            ("edit", &["~/notes.md"], Value::Null, None),
            ("edit", &[".git/hooks/pre-commit"], Value::Null, None),
            ("codepuppy_hub_install", &["*"], Value::Null, None),
            ("some_tool", &["*"], json!({ "policy": { "install": { "id": "server" } } }), None),
            ("computer_use", &["*"], Value::Null, None),
            ("cloud_dispatch", &["*"], Value::Null, Some("call_cloud")),
        ];
        for (index, (action, resources, metadata, call)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            ask_with(&host, &engine, &request, (action, resources, metadata), call);
            let expected = (Vec::new(), vec![request]);
            assert_eq!(answered_and_waiting(&host, &engine), expected, "{action} {resources:?}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().clear();
        }
    }

    /// The document V1 writes for the managed built-ins (`projectBuiltinPolicy` of
    /// `packages/ui-mac/src/main/codepuppy-builtin-policy.ts`) sets no ceiling for approvals. One that says
    /// anything it does not, or says it differently, is not understood.
    #[test]
    fn only_a_managed_policy_that_is_understood_lets_a_call_through() {
        let understood = [
            r#"{"keys":[],"document":{}}"#,
            r#"{"keys":[["agent","build","disable"],["permission","skill","*"],["permission","skill","deploy"],["command","deploy","template"],["command","deploy","description"]],
                "document":{"agent":{"build":{"disable":true}},"permission":{"skill":{"*":"allow","deploy":"deny"}},"command":{"deploy":{"template":"off","description":"off"}}}}"#,
            r#"{"keys":[["agent","plan","prompt"]],"document":{"agent":{"plan":{"hidden":true,"prompt":"p","model":"m","description":"d","variant":"v","color":"c","temperature":0.5,"steps":3,"permission":{"edit":"deny","bash":{"git *":"allow"}}}}}}"#,
        ];
        let not_understood = [
            r#"{"keys":[],"document":{"permission":{"skill":false}}}"#,
            r#"{"keys":[["permission","shell"]],"document":{"permission":{"shell":"deny"}}}"#,
            r#"{"keys":[],"document":{},"killSwitch":true}"#,
            r#"{"keys":[]}"#,
            r#"{"document":{}}"#,
            r#"[[],{}]"#,
            r#"{"keys":{},"document":{}}"#,
            r#"{"keys":["agent.build"],"document":{}}"#,
            r#"{"keys":[["agent",1]],"document":{}}"#,
            r#"{"keys":[],"document":[]}"#,
            r#"{"keys":[],"document":null}"#,
            r#"{"keys":[],"document":{"tools":{}}}"#,
            r#"{"keys":[],"document":{"permission":null}}"#,
            r#"{"keys":[],"document":{"permission":{"skill":{"deploy":"never"}}}}"#,
            r#"{"keys":[],"document":{"permission":{"skill":{"deploy":true}}}}"#,
            r#"{"keys":[],"document":{"agent":[]}}"#,
            r#"{"keys":[],"document":{"agent":{"build":true}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"disable":"true"}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"disable":false}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"prompt":null}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"steps":0}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"steps":1.5}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"temperature":"hot"}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"tools":{}}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"permission":"ask"}}}}"#,
            r#"{"keys":[],"document":{"agent":{"build":{"permission":{"edit":"never"}}}}}"#,
            r#"{"keys":[],"document":{"command":{"deploy":"off"}}}"#,
            r#"{"keys":[],"document":{"command":{"deploy":{"description":"off"}}}}"#,
            r#"{"keys":[],"document":{"command":{"deploy":{"template":1}}}}"#,
            r#"{"keys":[],"document":{"command":{"deploy":{"template":"off","agent":"build"}}}}"#,
            r#"{"keys":[["agent","build","permission"]],"document":{"agent":{"build":{"permission":{"bash":"ask"}}}}}"#,
        ];
        let (host, engine, window) = chat("managed-policy");
        approve_automatically(&host, window, true);
        let stores = host.core.borrow().approvals.policy.clone();
        let policies = understood.map(|policy| (policy, true)).into_iter();
        for (index, (policy, passes)) in policies.chain(not_understood.map(|policy| (policy, false))).enumerate() {
            stores.commit(codepuppy_storage::PolicyDocument::GovernanceMaterialized, policy.as_bytes()).unwrap();
            let request = format!("per_{index}");
            ask_for(&host, &engine, &request, ("shell", &["cargo test"]), None);
            if passes {
                assert_eq!(answered_and_waiting(&host, &engine), (allowed(&[&request]), Vec::new()), "{policy}");
            } else {
                assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{policy}");
                host.run_command(window, Command::ApprovalDeny).unwrap();
                settle(&host);
            }
            engine.answers.lock().unwrap().clear();
        }
    }

    /// The rules of the user's own `config.jsonc`, read as the engine reads them: for each resource the last
    /// one that matches counts.
    #[test]
    fn what_the_user_wrote_to_be_asked_about_is_asked_however_permissions_are_approved() {
        let shell: (&str, &[&str]) = ("shell", &["cargo test"]);
        let edit: (&str, &[&str]) = ("edit", &["src/main.rs"]);
        let both: (&str, &[&str]) = ("shell", &["cargo test", "rm -r target"]);
        let github: (&str, &[&str]) = ("mcp:github:create_issue", &["binding:1@4"]);
        let asks = [
            (r#"{ "permission": { "shell": "ask" } }"#, shell),
            (r#"{ "permission": { "shell": { "*": "ask" } }, /* mine */ }"#, shell),
            (r#"{ "permission": { "bash": { "cargo *": "ask" } } }"#, shell),
            (r#"{ "permission": "ask" }"#, edit),
            (r#"{ "permission": { "write": "ask" } }"#, edit),
            (r#"{ "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] }"#, shell),
            (r#"{ "permissions": [{ "action": "*", "resource": "cargo *", "effect": "deny" }] }"#, shell),
            (
                r#"{ "permission": { "shell": "allow" }, "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] }"#,
                shell,
            ),
            (r#"{ "tools": { "bash": false } }"#, shell),
            // The last one counts, not the first of the alphabet, and one part of a line is enough.
            (r#"{ "permission": { "shell": { "cargo *": "allow", "*": "ask" } } }"#, shell),
            (r#"{ "permission": { "shell": { "*": "ask", "cargo *": "allow" } } }"#, both),
            (r#"{ "permission": { "mcp:github:*": "ask" } }"#, github),
            // The request does not say which agent asks.
            (
                r#"{ "agents": { "build": { "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] } } }"#,
                shell,
            ),
            // What cannot be read may say anything.
            (r#"{ "permission": { "#, shell),
            (r#"[]"#, shell),
            (r#"{ "permission": { "shell": "sometimes" } }"#, shell),
        ];
        let lets_through = [
            (r#"{ "model": "deepseek/deepseek-chat" }"#, shell),
            (r#"{ "permission": { "edit": "ask" } }"#, shell),
            (r#"{ "permission": { "shell": { "rm *": "ask" } } }"#, shell),
            (r#"{ "permission": { "shell": { "*": "ask", "cargo *": "allow" } } }"#, shell),
            (r#"{ "permission": { "mcp:github:*": "ask" } }"#, ("mcp:linear:create_issue", &["binding:1@4"][..])),
        ];
        let (host, engine, window) = chat("own-rules");
        approve_automatically(&host, window, true);
        let root = host.core.borrow().workspace.service.snapshot().open[0].directory.clone();
        let config = std::path::Path::new(root.as_str()).join("config.jsonc");
        let cases = asks.map(|case| (case, false)).into_iter().chain(lets_through.map(|case| (case, true)));
        for (index, ((written, (action, resources)), passes)) in cases.enumerate() {
            let ordinary = codepuppy_contracts::storage::Confidentiality::Ordinary;
            let hardening = &crate::PlatformWriteHardening;
            codepuppy_storage::write_durable(&config, written.as_bytes(), ordinary, hardening).unwrap();
            let request = format!("per_{index}");
            let said = if action.contains(':') { gate(action, "policy") } else { serde_json::Value::Null };
            ask_with(&host, &engine, &request, (action, resources, said), None);
            if passes {
                assert_eq!(answered_and_waiting(&host, &engine), (allowed(&[&request]), Vec::new()), "{written}");
            } else {
                assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{written}");
                host.run_command(window, Command::ApprovalDeny).unwrap();
                settle(&host);
            }
            engine.answers.lock().unwrap().clear();
        }
    }

    #[test]
    fn an_automatic_answer_the_engine_did_not_take_brings_the_card_back() {
        let (host, engine, window) = chat("auto-refused");
        approve_automatically(&host, window, true);
        *engine.refuses.lock().unwrap() = 1;
        ask_for(&host, &engine, "per_1", ("shell", &["cargo test"]), None);
        settle(&host);
        let waiting = vec![String::from("per_1")];
        assert_eq!(answered_and_waiting(&host, &engine), (allowed(&["per_1"]), waiting), "it is tried once");

        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!(answered_and_waiting(&host, &engine), (allowed(&["per_1", "per_1"]), Vec::new()));
    }

    /// The user turns it off while the answer waits for the lane.
    #[test]
    fn an_automatic_answer_that_has_not_been_given_yet_ends_with_the_switch() {
        let (host, engine, window) = chat("auto-late");
        ask_for(&host, &engine, "per_1", ("shell", &["cargo test"]), None);
        let target = host.pending_approvals()[0].presented();
        host.core.borrow_mut().submit_decision(None, target, ApprovalChoice::UnderAutoApproval).unwrap();
        settle(&host);
        assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![String::from("per_1")]));
        host.run_command(window, Command::ApprovalDeny).unwrap();
        settle(&host);
        assert_eq!(answered_and_waiting(&host, &engine), (vec![(String::from("per_1"), false)], Vec::new()));
    }
}
