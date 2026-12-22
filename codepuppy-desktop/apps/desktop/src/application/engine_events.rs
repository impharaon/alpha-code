//! What the running engine reports by itself reaches the host here (design §4.9 RT-07, RT-10).
//!
//! Each poll takes what the event stream of the current engine delivered and applies it on the UI
//! thread, which waits for nothing: session events go to the timelines, and every read that follows
//! from a report (a history after a gap, the models an engine offers now) runs on the engine lane.
//! An approval goes to the desk on the host lane, after the decisions queued before it.

use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
use codepuppy_engine::{EngineApproval, EngineLiveNotification};
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, OutboundTransport};
use codepuppy_session::ToolDisplaySnapshotV1;
use codepuppy_session::timeline::PartContent;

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
    /// history that could not be read leaves the session waiting: the next event of it, or the
    /// stream coming back, asks again.
    pub(super) fn session_read(&mut self, session: SessionId, read: Option<SessionRead>) {
        self.server.news.reading.remove(&session);
        let Some(SessionRead { history, approvals }) = read else { return };
        let merged = history.ok().and_then(|snapshot| self.history_arrived(session.clone(), snapshot).ok());
        if merged.is_some_and(|report| report.needs_another_snapshot) {
            self.server.news.wanted.insert(session);
        }
        for asked in approvals.unwrap_or_default() {
            let shown = self.approvals.view.pending.iter().any(|pending| pending.request == asked.request);
            if !shown && !self.server.news.settled.contains(&asked.request) {
                self.server.news.approvals.push_back(ApprovalNews::Asked(Box::new(asked)));
            }
        }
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
    fn tell_desk(&mut self) {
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
        Some(Box::new(move |desk| {
            desk.ask(request.clone(), session, facts, title, fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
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

/// The facts of an approval card and its title: the tool as its own card in the timeline names it,
/// and everything it asks to use. A tool nothing vouches for is taken for a plugin's.
fn presented_facts(session: &SessionSnapshot, asked: &EngineApproval) -> Option<(ApprovalFacts, String)> {
    let tool = asked.source.as_ref().and_then(|source| {
        let message = session.timeline(&asked.session)?.message(&source.message)?;
        let part = format!("tool:{}", source.call);
        message.parts.iter().find(|known| known.id.as_str() == part).and_then(|part| match &part.content {
            PartContent::ToolCall(call) => Some(&call.display),
            _ => None,
        })
    });
    let canonical_tool_id = tool.map_or_else(|| unknown_tool(&asked.action), |tool| Some(tool.canonical_id.clone()))?;
    let origin = tool.map_or(ToolOrigin::Plugin, |tool| tool.origin);
    let title = tool.map_or(asked.action.as_str(), |tool: &ToolDisplaySnapshotV1| tool.title.as_str());
    let facts = ApprovalFacts {
        namespace: (origin == ToolOrigin::Mcp)
            .then(|| canonical_tool_id.as_str().split(':').nth(1).map(str::to_owned))
            .flatten(),
        canonical_tool_id,
        origin,
        action: requested_action(asked),
        normalized_resources: asked.resources.clone(),
        binding_evidence_digest: None,
        workspace_directory: asked.directory.clone().ok(),
        target_identity: None,
    };
    Some((facts, format!("{title}: {}", asked.resources.join("\n"))))
}

/// The id of a tool only its permission action is known of.
fn unknown_tool(action: &str) -> Option<CanonicalToolId> {
    let id = |name: &str| CanonicalToolId::new(format!("plugin::{name}"));
    id(action).or_else(|_| id("unknown")).ok()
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
