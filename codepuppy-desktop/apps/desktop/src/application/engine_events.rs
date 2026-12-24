//! What the running engine reports by itself reaches the host here (design §4.9 RT-07, RT-10).
//!
//! Each poll takes what the event stream of the current engine delivered and applies it on the UI
//! thread, which waits for nothing: session events go to the timelines, and every read that follows
//! from a report (a history after a gap, the models an engine offers now) runs on the engine lane.
//! An approval goes to the desk on the host lane, after the decisions queued before it.

use codepuppy_contracts::entities::{CanonicalToolId, ElicitationRequestId, ToolOrigin};
use codepuppy_contracts::session::{ElicitationPrompt, ElicitationResolution};
use codepuppy_engine::{AskedBy, EngineApproval, EngineElicitation, EngineLiveNotification, EngineReadError};
use codepuppy_permissions::egress_cua::{ComputerUseClass, EgressDestination};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, OutboundTransport};
use codepuppy_permissions::rules::EXTERNAL_DIRECTORY_ACTION;
use codepuppy_session::timeline::PartContent;
use codepuppy_session::{ListedChat, ToolDisplaySnapshotV1};
use codepuppy_workspace::FolderChange;

use super::*;
use crate::composition::local::{identify_directories, protected_for_user};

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
    /// The folders whose past chats are due, and those they are read of now.
    chats_wanted: BTreeSet<CanonicalDirectory>,
    chats_reading: BTreeSet<CanonicalDirectory>,
    /// The folders whose waiting questions are due, and those they are read of now.
    questions_wanted: BTreeSet<CanonicalDirectory>,
    questions_reading: BTreeSet<CanonicalDirectory>,
    /// The questions that wait, with the folder each was asked in.
    questions: BTreeMap<ElicitationRequestId, CanonicalDirectory>,
    /// Questions this engine no longer waits for; a read that began before may still list them.
    questions_over: BTreeSet<ElicitationRequestId>,
    models_wanted: bool,
    models_reading: bool,
    /// The folders it has opened that its connectors are not in yet.
    pub(super) folders_opened: BTreeSet<CanonicalDirectory>,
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

    /// Whether the past chats of `directory` are on their way.
    pub(super) fn lists_chats_of(&self, directory: &CanonicalDirectory) -> bool {
        self.chats_wanted.contains(directory) || self.chats_reading.contains(directory)
    }

    /// The user stopped computer use while the desk was still busy.
    pub(super) fn computer_stopped(&mut self) {
        self.approvals.push_back(ApprovalNews::ComputerStopped);
    }

    /// Whether the engine still waits for the answer to `id` is not known: it is asked which questions of
    /// that folder it has.
    pub(super) fn question_uncertain(&mut self, id: &ElicitationRequestId) {
        self.questions_wanted.extend(self.questions.get(id).cloned());
    }

    /// Another engine answers from now on; it knows nothing of the requests of the one before it.
    pub(super) fn engine_replaced(&mut self) {
        self.approvals.clear();
        self.settled.clear();
        self.questions_wanted.clear();
        self.questions.clear();
        self.questions_over.clear();
        self.folders_opened.clear();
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
                // Questions may have come and gone while nobody listened.
                let asked: Vec<_> = self.server.news.questions.values().cloned().collect();
                let open: Vec<_> = self.open_folders().collect();
                // Those of a run nobody attends are taken back, whether or not a window shows its project.
                let runs = self.server.engine.as_ref().map(|engine| engine.unattended_folders(generation));
                let due = asked.into_iter().chain(open).chain(runs.into_iter().flatten());
                self.server.news.questions_wanted.extend(due);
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
            EngineLiveNotification::ElicitationAsked(asked) => self.question_asked(asked),
            EngineLiveNotification::ElicitationSettled { id, .. } => self.question_over(id),
            EngineLiveNotification::ElicitationsRequired { directory } => {
                self.server.news.questions_wanted.insert(directory);
            }
            EngineLiveNotification::FolderReady { directory } => {
                self.server.news.folders_opened.insert(directory);
            }
            // Its page looks again with the next poll that shows it.
            EngineLiveNotification::FolderChanged { event, directory, file } => {
                self.workspace.service.folder_changed(&FolderChange { event, directory, file });
            }
            EngineLiveNotification::ModelsChanged => self.server.news.models_wanted = true,
        }
    }

    /// The folders of the chats the windows show.
    fn open_folders(&self) -> impl Iterator<Item = CanonicalDirectory> + '_ {
        self.windows.values().filter_map(|state| Some(state.chat.as_ref()?.directory.clone()))
    }

    fn question_asked(&mut self, asked: EngineElicitation) {
        if let Ok(directory) = asked.directory {
            self.server.news.questions.insert(asked.prompt.id.clone(), directory);
        }
        self.elicitation_asked(asked.prompt);
    }

    /// Nobody waits for the answer to `id` any more. The engine does not say why.
    fn question_over(&mut self, id: ElicitationRequestId) {
        self.server.news.questions.remove(&id);
        self.server.news.questions_over.insert(id.clone());
        self.elicitation_settled(id, ElicitationResolution::Cancelled { message: None });
    }

    pub(super) fn elicitation_asked(&mut self, prompt: ElicitationPrompt) {
        let generation = self.server.engine_generation;
        self.generation += 1;
        // Taking a question cannot fail.
        self.session.apply(codepuppy_session::Command::ElicitationAsked { generation, prompt }).ok();
    }

    pub(super) fn elicitation_settled(&mut self, id: ElicitationRequestId, resolution: ElicitationResolution) {
        self.generation += 1;
        // Ending one that is not known changes nothing.
        self.session.apply(codepuppy_session::Command::ElicitationSettled { id, resolution }).ok();
    }

    /// Tells the engine that runs which folders the windows have open, each when its turn comes, so that it
    /// does not take them for idle. None is started or kept for it.
    pub(super) fn report_viewed_folders(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.engine_generation;
        if engine.running_generation() != Some(generation) {
            return;
        }
        let due = self.workspace.service.viewed_folders_due(self.now_ms());
        if due.is_empty() {
            return;
        }
        let engine = Arc::clone(engine);
        let work = move || -> HostApply {
            let left = engine.folders_viewed(generation, due);
            Box::new(move |core, _, _| {
                // Another engine is told of every folder.
                if core.server.engine_generation == generation {
                    core.workspace.service.views_not_taken(&left, core.now_ms());
                }
                None
            })
        };
        if self.submit_lane_work(None, LaneName::Engine, work).is_err() {
            self.workspace.service.views_unknown();
        }
    }

    fn now_ms(&self) -> u64 {
        self.clock.monotonic().nanos() / 1_000_000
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
        let runs = engine.running_generation() == Some(generation);
        if runs && !(self.submit_question_reads(engine) && self.submit_chat_lists(engine)) {
            return;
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

    /// Hands the reads of waiting questions that are due to the engine lane; `false` once it is full.
    fn submit_question_reads(&mut self, engine: &Arc<LazyEngine>) -> bool {
        let generation = self.server.engine_generation;
        let news = &self.server.news;
        let due: Vec<_> = news.questions_wanted.difference(&news.questions_reading).cloned().collect();
        for directory in due {
            let in_folder =
                |(id, folder): (&ElicitationRequestId, &CanonicalDirectory)| (*folder == directory).then(|| id.clone());
            // One that is asked while the engine is read may not be in what it says.
            let known: Vec<_> = self.server.news.questions.iter().filter_map(in_folder).collect();
            let (engine, asked, unasked) = (Arc::clone(engine), directory.clone(), directory.clone());
            let work = move || -> HostApply {
                let waiting = engine.elicitations(&asked, generation).and_then(Result::ok);
                Box::new(move |core, _, current| {
                    core.questions_read(&asked, known, waiting.filter(|_| current));
                    None
                })
            };
            let ended = move |core: &mut HostCore, _: &ReceiptTag| core.questions_read(&unasked, Vec::new(), None);
            if self.submit_lane_work_or(None, LaneName::Engine, ended, work).is_err() {
                return false;
            }
            self.server.news.questions_wanted.remove(&directory);
            self.server.news.questions_reading.insert(directory);
        }
        true
    }

    /// The engine said which questions wait in `directory`: those of `known` it does not name are over.
    /// `None` when it did not say; then they stay as they are until its stream comes back.
    fn questions_read(
        &mut self,
        directory: &CanonicalDirectory,
        known: Vec<ElicitationRequestId>,
        waiting: Option<Vec<EngineElicitation>>,
    ) {
        self.server.news.questions_reading.remove(directory);
        let Some(waiting) = waiting else { return };
        for id in known {
            if !waiting.iter().any(|asked| asked.prompt.id == id) {
                self.question_over(id);
            }
        }
        for asked in waiting {
            if !self.server.news.questions_over.contains(&asked.prompt.id) {
                self.question_asked(asked);
            }
        }
    }

    /// Hands the lists of past chats that are due to the engine lane; `false` once it is full.
    fn submit_chat_lists(&mut self, engine: &Arc<LazyEngine>) -> bool {
        let generation = self.server.engine_generation;
        let news = &self.server.news;
        let due: Vec<CanonicalDirectory> = news.chats_wanted.difference(&news.chats_reading).cloned().collect();
        for directory in due {
            let (engine, asked, unasked) = (Arc::clone(engine), directory.clone(), directory.clone());
            let work = move || -> HostApply {
                let listed = engine.chats(&asked, generation);
                Box::new(move |core, _, current| {
                    core.chats_listed(asked, listed.filter(|_| current));
                    None
                })
            };
            let ended = move |core: &mut HostCore, _: &ReceiptTag| core.chats_listed(unasked, None);
            if self.submit_lane_work_or(None, LaneName::Engine, ended, work).is_err() {
                return false;
            }
            self.server.news.chats_wanted.remove(&directory);
            self.server.news.chats_reading.insert(directory);
        }
        true
    }

    /// The engine listed the past chats of `directory`; `None` when it is gone. A window whose list is open
    /// then says why nothing of earlier is in it.
    fn chats_listed(
        &mut self,
        directory: CanonicalDirectory,
        listed: Option<Result<Vec<ListedChat>, EngineReadError>>,
    ) {
        self.server.news.chats_reading.remove(&directory);
        self.generation += 1;
        match listed {
            Some(Ok(chats)) => {
                // Hearing of them cannot fail.
                self.session.apply(codepuppy_session::Command::ChatsListed { directory, chats }).ok();
            }
            Some(Err(EngineReadError::Refused | EngineReadError::Malformed | EngineReadError::SessionNotFound)) => {
                self.chats_unlisted(&directory, ControlFailure::Refused);
            }
            Some(Err(EngineReadError::Unavailable(_) | EngineReadError::Opening)) | None => {
                self.chats_unlisted(&directory, ControlFailure::EngineOffline);
            }
        }
    }

    fn chats_unlisted(&mut self, directory: &CanonicalDirectory, failure: ControlFailure) {
        let looks_there = |state: &&mut WindowState| {
            state.chat_search.is_some() && state.chat.as_ref().is_some_and(|chat| &chat.directory == directory)
        };
        for state in self.windows.values_mut().filter(looks_there) {
            state.job_error = Some(failure.into());
        }
    }

    /// The past chats of the folder of `window` are due. The engine keeps them, so one is started for a
    /// window that asks to see them, off the frame.
    pub(super) fn look_for_chats(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(directory) = self.windows.get(&window).and_then(|state| Some(state.chat.as_ref()?.directory.clone()))
        else {
            return Ok(());
        };
        if self.server.engine.is_none() {
            return Ok(());
        }
        self.server.news.chats_wanted.insert(directory.clone());
        if self.engine_reachable() {
            return Ok(());
        }
        let (owner, asked) = (LeaseOwner::Window { id: window }, directory.clone());
        let started = self.start_engine_for(window, owner, "conversation.chats", move |core, runs| {
            if !runs {
                core.server.news.chats_wanted.remove(&asked);
            }
        });
        if started.is_err() {
            self.server.news.chats_wanted.remove(&directory);
        }
        started
    }

    /// The engine that runs now keeps the chats of the folder of every window.
    pub(super) fn list_chats_of_windows(&mut self) {
        let open: Vec<_> = self.open_folders().collect();
        self.server.news.chats_wanted.extend(open);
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
            Err(EngineReadError::Unavailable(_) | EngineReadError::Opening) => {
                Err(ControlFailure::EngineOffline.into())
            }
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
        let protected = Arc::clone(&self.approvals.protected);
        let writes_in = folders_to_write(asked);
        Some(Box::new(move |desk| {
            // As they really are now, for the card to be decided about. It reads the disk.
            let target_identity =
                writes_in.and_then(|folders| identify_directories(&folders, &protected_for_user(protected())));
            let facts = ApprovalFacts { target_identity, ..facts };
            desk.ask(request.clone(), session, facts, title, fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
            desk.look_up_rule(&request, account.as_ref(), &policy);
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

/// The folders `asked` wants to write in (`directoryAccess` of
/// `packages/ui-mac/src/shared/directory-write-approval.ts`), when an approval opens each of them as a
/// whole: the folders its targets name are exactly those it asks to use. `None` for a request to read, one
/// that names more or less than it asks for, and one for a new path, whose `directory` is only what the path
/// will be made in: opening that would open more than was asked for.
fn folders_to_write(asked: &EngineApproval) -> Option<Vec<String>> {
    let access = asked.metadata.get("directoryAccess")?;
    if asked.action != EXTERNAL_DIRECTORY_ACTION || access.get("access")?.as_str()? != "write" {
        return None;
    }
    let named = access.get("targets")?.as_array()?.iter().map(|target| target.get("directory")?.as_str());
    let mut folders: Vec<String> = Vec::new();
    for folder in named.collect::<Option<Vec<&str>>>()? {
        if !folders.iter().any(|known| known == folder) {
            folders.push(folder.to_owned());
        }
    }
    let whole = |folder: &String| format!("{}/*", folder.trim_end_matches(['/', '\\']));
    let named: BTreeSet<String> = folders.iter().map(whole).collect();
    let used: BTreeSet<String> = asked.resources.iter().cloned().collect();
    (!folders.is_empty() && named == used).then_some(folders)
}

/// Whether `asked` puts software on this computer, whether or not the engine could name it.
fn installs(asked: &EngineApproval) -> bool {
    asked.asked_by() == Some(AskedBy::Install)
        || asked.metadata.get("policy").is_some_and(|policy| policy.get("install").is_some())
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{
        PartId, RiskClassification, ServerOwner, StagedPromptRef, ToolAuthority, ToolLocation,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
    use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT, UNSANDBOXED_AGENT};
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_engine::{ApprovalSource, EngineReadError, ExchangeFailure};
    use codepuppy_models::resolve::{CatalogModel, ModelCatalog};
    use codepuppy_permissions::DomainError as Refusal;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, ComputerUseError};
    use codepuppy_session::timeline::{
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageRole, PartPayload, TextPart, TimelineEvent,
    };
    use codepuppy_session::tool_display::{ReportedToolCall, ToolCallStatus};
    use codepuppy_storage::PolicyDocument;
    use codepuppy_workspace::{DeepLinkRoute, VIEW_RETRY_MS};

    use super::*;
    use crate::application::input::tests::run_tool;
    use crate::composition::engine::{
        DirectoryOpened, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite,
        EngineStart, LazyRegistration,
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
        /// The prompts it was sent.
        prompts: Mutex<Vec<PromptSubmissionSnapshot>>,
        /// How often it was started.
        starts: Mutex<usize>,
        /// The folders opened in its fence by each revision.
        opened: Mutex<Vec<Vec<String>>>,
        /// The chats it keeps, whatever folder it is asked for; `None` while it refuses to say.
        chats: Mutex<Option<Vec<ListedChat>>>,
        /// The questions it says wait, whatever folder it is asked for, and the answers it got.
        waits: Mutex<Vec<EngineElicitation>>,
        told: Mutex<Vec<codepuppy_session::ElicitationReply>>,
        /// What becomes of the next of those answers; the ones after them are taken.
        takes: Mutex<VecDeque<Result<(), ControlFailure>>>,
        /// The session each session works for.
        works_for: Mutex<BTreeMap<SessionId, SessionId>>,
        /// The folders it was told somebody looks at, which it does not take while it still opens them.
        viewed: Mutex<Vec<CanonicalDirectory>>,
        is_opening: AtomicBool,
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
            *self.0.starts.lock().unwrap() += 1;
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
        fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
            self.0.prompts.lock().unwrap().push(submission.clone());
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

        fn settle_elicitation(&self, reply: &codepuppy_session::ElicitationReply) -> Result<(), ControlFailure> {
            self.0.told.lock().unwrap().push(reply.clone());
            self.0.takes.lock().unwrap().pop_front().unwrap_or(Ok(()))
        }
    }

    impl ApprovalReplyPort for Handle {
        fn reply_once(&self, request: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<Refusal>> {
            self.0.answers.lock().unwrap().push((request.as_str().to_owned(), true));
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
            Ok(EngineModelsSnapshot { generation, facts: EngineModelFacts::Ready(vec![model()]) })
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

        fn chats(&self, _: &CanonicalDirectory) -> Result<Vec<ListedChat>, EngineReadError> {
            self.0.chats.lock().unwrap().clone().ok_or(EngineReadError::Refused)
        }

        fn elicitations(&self, _: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
            Ok(self.0.waits.lock().unwrap().clone())
        }

        fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
            self.0.viewed.lock().unwrap().push(directory.clone());
            !self.0.is_opening.load(Ordering::SeqCst)
        }

        fn lineage(&self, session: &SessionId, _: &CanonicalDirectory) -> Option<Vec<SessionId>> {
            let works_for = self.0.works_for.lock().unwrap();
            Some(std::iter::successors(Some(session.clone()), |session| works_for.get(session).cloned()).collect())
        }

        fn open_directories(&self, directories: &[CanonicalDirectory], _: Duration) -> DirectoryOpened {
            let opened = directories.iter().map(|directory| directory.as_str().to_owned()).collect();
            self.0.opened.lock().unwrap().push(opened);
            DirectoryOpened::Opened
        }
    }

    fn model() -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("fable").unwrap() }
    }

    /// The models that are known before an engine runs.
    struct Offered;

    impl codepuppy_models::RegistrationSource for Offered {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            let generation = EngineGeneration::new(1);
            Ok(EngineModelsSnapshot { generation, facts: EngineModelFacts::Ready(vec![model()]) })
        }
    }

    /// What an account that may use [`model`] is offered.
    fn catalog() -> CatalogFacts {
        let EngineModelRef { provider_id, model_id } = model();
        CatalogFacts {
            platform_provider_id: Some(provider_id),
            catalog: Some(ModelCatalog {
                default_platform_model: Some(model_id.clone()),
                platform_models: vec![CatalogModel { id: model_id, name: "Fable".into(), variants: Vec::new() }],
                byok_providers: Vec::new(),
            }),
            ..CatalogFacts::default()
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
        environment.registration = Some(Box::new(LazyRegistration::new(Arc::clone(&lazy), Box::new(Offered))));
        environment.prompts = Some(lazy.clone());
        environment.approvals = Some(lazy.clone());
        environment.engine_generation = EngineGeneration::new(1);
        environment.engine = Some(lazy);
        let config = crate::HostConfig {
            workspace: Some(CanonicalDirectory::new(folder.to_str().unwrap()).unwrap()),
            account: AccountFacts {
                epoch: AccountEpoch::new(1),
                logged_in: true,
                account_usable: true,
                verified: true,
            },
            catalog: catalog(),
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
            last_agent: None,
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

    // ── the tier of a chat ──────────────────────────────────────────────────────────────────

    /// Presses `key` of the page `window` shows, if it can be pressed.
    fn press(host: &DesktopHost, window: WindowId, key: &str) {
        let command = match host.page(window).unwrap().find(key) {
            Some(Node::Button { command, enabled: true, .. }) => *command,
            other => panic!("{key} cannot be pressed: {other:?}"),
        };
        host.conversation_intent(window, UiIntent::Command(command)).unwrap();
    }

    /// Picks `tier` in the selector of the page.
    fn pick(host: &DesktopHost, window: WindowId, tier: PermissionTier) {
        press(host, window, feature_conversation::TIER_BUTTON);
        let index = PermissionTier::ALL.iter().position(|offered| *offered == tier).unwrap();
        let listbox = feature_conversation::TIERS;
        assert!(host.page(window).unwrap().find(listbox).is_some());
        host.conversation_intent(window, UiIntent::Choose { listbox, index }).unwrap();
        assert!(host.page(window).unwrap().find(listbox).is_none(), "it closes with the choice");
    }

    /// The tier the page of `window` says its next message goes out in.
    fn shown_tier(host: &DesktopHost, window: WindowId) -> Option<PermissionTier> {
        match host.page(window).unwrap().find(feature_conversation::TIER_BADGE)? {
            Node::Badge { label: codepuppy_ui::ChoiceLabel::Message(message), .. } => PermissionTier::ALL
                .into_iter()
                .find(|tier| codepuppy_ui::Message::permission_tier(*tier).key() == *message),
            _ => None,
        }
    }

    /// Sends `text` from `window` and waits until the engine took it: the agent it names.
    fn send(host: &DesktopHost, engine: &Engine, window: WindowId, text: &str) -> Option<String> {
        host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
        press(host, window, "conversation/send");
        settle(host);
        let prompts = engine.prompts.lock().unwrap();
        let stopped = host.core.borrow().windows.get(&window).unwrap().transient;
        let sent = prompts.last().unwrap_or_else(|| panic!("not sent: {stopped:?} {:?}", host.job_error(window)));
        assert_eq!(sent.text, text);
        sent.agent.clone()
    }

    #[test]
    fn a_chat_sends_in_the_tier_picked_for_it_and_no_engine_is_started_again() {
        let engine = Arc::<Engine>::default();
        let host = application("tiers", &engine);
        let (window, other) =
            (host.open_window(Surface::Conversation).window(), host.open_window(Surface::Conversation).window());
        assert_eq!(shown_tier(&host, window), Some(PermissionTier::Auto), "a new chat");
        assert_eq!(send(&host, &engine, window, "one"), None);

        // The engine lets go of its sandbox for a chat whose message names that agent, so every one does.
        pick(&host, window, PermissionTier::FullUnsandboxed);
        for text in ["two", "three"] {
            assert_eq!(send(&host, &engine, window, text).as_deref(), Some(UNSANDBOXED_AGENT), "{text}");
            assert_eq!(shown_tier(&host, window), Some(PermissionTier::FullUnsandboxed));
        }
        assert_eq!(shown_tier(&host, other), Some(PermissionTier::Auto), "another chat keeps its own");
        assert_eq!(send(&host, &engine, other, "elsewhere"), None);
        for (tier, agent) in [
            (PermissionTier::ReadOnly, READONLY_AGENT),
            (PermissionTier::Ask, ASK_AGENT),
            (PermissionTier::Auto, "build"),
        ] {
            pick(&host, window, tier);
            assert_eq!(send(&host, &engine, window, agent).as_deref(), Some(agent));
        }
        assert_eq!(*engine.starts.lock().unwrap(), 1);

        // The chat goes on in the tier of its last message wherever it is opened again.
        pick(&host, window, PermissionTier::Ask);
        send(&host, &engine, window, "last");
        let chat = host.chat(window).unwrap().session;
        host.open_chat_session(other, chat).unwrap();
        assert_eq!(shown_tier(&host, other), Some(PermissionTier::Ask));
        host.open_chat_session(other, None).unwrap();
        assert_eq!(shown_tier(&host, other), Some(PermissionTier::Auto), "and a new one is automatic");
        host.open_chat_session(other, Some(session("ses_before"))).unwrap();
        assert_eq!(shown_tier(&host, other), None, "a chat from before this start is not said to be automatic");
    }

    // ── past chats ──────────────────────────────────────────────────────────────────────────

    /// The past chats the page of `window` lists; `None` while the list is closed.
    fn listed(host: &DesktopHost, window: WindowId) -> Option<Vec<String>> {
        match host.page(window).unwrap().find(feature_conversation::CHATS)? {
            Node::ActionList { entries, .. } => Some(entries.clone()),
            other => panic!("not a list: {other:?}"),
        }
    }

    /// Finds the past chats with `query` and opens the one at `index`, all from the page.
    fn go_back(host: &DesktopHost, window: WindowId, query: &str, index: usize) {
        press(host, window, feature_conversation::CHATS_BUTTON);
        let key = codepuppy_ui::host::KeyEvent {
            key: codepuppy_ui::host::Key::Text(query.to_owned()),
            mods: codepuppy_ui::host::Mods::NONE,
        };
        assert!(host.handle_key(window, &key, Some(feature_conversation::CHAT_SEARCH)));
        let intent = UiIntent::Choose { listbox: feature_conversation::CHATS, index };
        host.conversation_intent(window, intent).unwrap();
        settle(host);
        assert_eq!(listed(host, window), None, "it closes with the choice");
    }

    /// P0-07, EP-08: the application starts and knows no chat. Its engine keeps those of earlier runs, and
    /// is started for them only when somebody looks for one.
    #[test]
    fn the_chats_of_earlier_runs_are_listed_and_go_on_in_the_tier_they_were_left_in() {
        let engine = Arc::<Engine>::default();
        let host = application("kept-chats", &engine);
        let window = host.open_window(Surface::Conversation).window();
        settle(&host);
        assert_eq!(*engine.starts.lock().unwrap(), 0, "nobody asked for one yet");
        let loading = |host: &DesktopHost| {
            let page = host.page(window).unwrap();
            page.find(feature_conversation::CHATS_LOADING).is_some()
        };
        press(&host, window, feature_conversation::CHATS_BUTTON);
        assert_eq!((listed(&host, window), loading(&host)), (Some(Vec::new()), true));
        settle(&host);
        assert_eq!((listed(&host, window), loading(&host)), (Some(Vec::new()), false));
        assert_eq!(host.job_error(window), Some(ControlFailure::Refused.into()), "it says why there is none");
        press(&host, window, feature_conversation::CHATS_BUTTON);

        let kept = |id: &str, title: Option<&str>, updated_ms| ListedChat {
            session: session(id),
            title: title.map(str::to_owned),
            updated_ms,
        };
        let chats = vec![
            kept("ses_new", Some("昨天的纪要"), 20),
            kept("ses_none", None, 5),
            kept("ses_old", Some("旧预算"), 10),
        ];
        *engine.chats.lock().unwrap() = Some(chats);
        press(&host, window, feature_conversation::CHATS_BUTTON);
        settle(&host);
        let unnamed =
            codepuppy_ui::I18nCatalog::new(Locale::ZhCn).text(codepuppy_ui::Message::ConversationUntitled).to_owned();
        assert_eq!(listed(&host, window).unwrap(), ["昨天的纪要", "旧预算", unnamed.as_str()]);
        press(&host, window, feature_conversation::CHATS_BUTTON);
        assert_eq!(*engine.starts.lock().unwrap(), 1);

        let last_agent = Some(codepuppy_session::LastAgent {
            message_id: MessageId::new("msg_1").unwrap(),
            agent: Some(READONLY_AGENT.to_owned()),
        });
        engine.histories.lock().unwrap().push_back(Ok(HistorySnapshot { last_agent, ..history(1) }));
        go_back(&host, window, "预算", 0);
        assert_eq!(host.chat(window).unwrap().session, Some(session("ses_old")));
        assert_eq!(shown_tier(&host, window), Some(PermissionTier::ReadOnly));
        assert_eq!(send(&host, &engine, window, "接着说").as_deref(), Some(READONLY_AGENT));
    }

    /// Whatever started the engine, the chats of the folders that are open are known from then on.
    #[test]
    fn an_engine_that_runs_says_which_chats_it_keeps_in_the_open_folders() {
        let engine = Arc::<Engine>::default();
        let chat = ListedChat { session: session("ses_old"), title: Some("旧预算".into()), updated_ms: 10 };
        *engine.chats.lock().unwrap() = Some(vec![chat]);
        let host = application("chats-at-start", &engine);
        let window = host.open_window(Surface::Conversation).window();
        send(&host, &engine, window, "你好");
        settle(&host);
        let known = host.core.borrow().session.snapshot().chats_in(&host.chat(window).unwrap().directory, "");
        assert_eq!(known.iter().map(|chat| chat.title.as_deref()).collect::<Vec<_>>(), [Some("你好"), Some("旧预算")]);
    }

    #[test]
    fn a_chat_is_started_found_and_gone_back_to_from_the_page_alone() {
        let engine = Arc::<Engine>::default();
        let host = application("past-chats", &engine);
        let window = host.open_window(Surface::Conversation).window();
        let file = |name: &str| AttachmentRef {
            mime: String::from("text/plain"),
            url: format!("file:///{name}"),
            filename: Some(name.to_owned()),
        };
        // One chat with an answer long enough to scroll, and a second one.
        send(&host, &engine, window, "把定价表改成从配置读取");
        let first = host.chat(window).unwrap().session.unwrap();
        let rows = (0..40).map(|row| HistoryPart {
            id: PartId::new(format!("prt_{row}")).unwrap(),
            payload: PartPayload::Text(TextPart { text: format!("第 {row} 段") }),
        });
        let said = [("msg_a", MessageRole::User, "把定价表改成从配置读取")].map(|(id, role, text)| HistoryMessage {
            id: MessageId::new(id).unwrap(),
            role,
            turn_id: None,
            parts: vec![HistoryPart {
                id: PartId::new("prt_said").unwrap(),
                payload: PartPayload::Text(TextPart { text: text.to_owned() }),
            }],
        });
        let answer = HistoryMessage {
            id: MessageId::new("msg_b").unwrap(),
            role: MessageRole::Assistant,
            turn_id: None,
            parts: rows.collect(),
        };
        let messages = said.into_iter().chain([answer]).collect();
        host.session_history(first.clone(), HistorySnapshot { messages, ..history(5) }).unwrap();
        host.scroll_conversation(window, TimelineScroll::Older).unwrap();
        let anchor = |host: &DesktopHost| {
            let core = host.core.borrow();
            core.conversation_props(window, core.windows.get(&window).unwrap()).anchor
        };
        let scrolled = anchor(&host);
        assert_ne!(scrolled, feature_conversation::TimelineAnchor::FollowTail);
        host.conversation_action(window, ConversationAction::EditDraft(String::from("还有"))).unwrap();
        host.attach_to_draft(window, file("报价.csv"), None).unwrap();

        press(&host, window, feature_conversation::NEW_CHAT);
        assert_eq!((host.chat(window).unwrap().session, host.draft(window)), (None, String::new()));
        send(&host, &engine, window, "整理会议纪要");
        let second = host.chat(window).unwrap().session.unwrap();
        assert_ne!(first, second);

        assert_eq!(listed(&host, window), None);
        press(&host, window, feature_conversation::CHATS_BUTTON);
        assert_eq!(listed(&host, window).unwrap(), ["整理会议纪要", "把定价表改成从配置读取"]);
        press(&host, window, feature_conversation::CHATS_BUTTON);
        go_back(&host, window, "定价", 0);

        // As it was left: its messages, where it was scrolled, what was typed and attached.
        assert_eq!(host.chat(window).unwrap().session, Some(first.clone()));
        assert_eq!((anchor(&host), host.draft(window).as_str()), (scrolled, "还有"));
        let core = host.core.borrow();
        let page = core.conversation_props(window, core.windows.get(&window).unwrap());
        assert_eq!(page.attachments.iter().map(|chip| chip.name.as_str()).collect::<Vec<_>>(), ["报价.csv"]);
        assert_eq!(page.timeline.len(), 41);
        drop(core);
        // The engine started neither again for that, and read nothing twice.
        assert_eq!(*engine.starts.lock().unwrap(), 1);
        go_back(&host, window, "会议", 0);
        assert_eq!(host.chat(window).unwrap().session, Some(second));
    }

    #[test]
    fn a_press_on_the_list_opens_the_chat_that_was_drawn_there() {
        let engine = Arc::<Engine>::default();
        let host = application("drawn-chats", &engine);
        let (window, other) =
            (host.open_window(Surface::Conversation).window(), host.open_window(Surface::Conversation).window());
        send(&host, &engine, window, "第一个");
        let first = host.chat(window).unwrap().session;
        press(&host, window, feature_conversation::NEW_CHAT);
        press(&host, window, feature_conversation::CHATS_BUTTON);
        assert!(matches!(host.present(window, Env::new(false, 1.0)), frame::Frame::Open(_)));
        // Another window starts one meanwhile, which takes the first place.
        send(&host, &engine, other, "第二个");
        assert_eq!(listed(&host, window).unwrap()[0], "第二个");
        let pressed = UiIntent::Choose { listbox: feature_conversation::CHATS, index: 0 };
        host.conversation_intent(window, pressed).unwrap();
        assert_eq!(host.chat(window).unwrap().session, first);
    }

    // ── a turn that reviews ─────────────────────────────────────────────────────────────────

    /// What a review is about goes with its own message, in the tier the chat reviews in, and no turn
    /// takes anything of another (`l1r-review-turn-supply`).
    #[test]
    fn each_review_turn_brings_its_own_files_and_the_tier_of_its_chat() {
        let engine = Arc::<Engine>::default();
        let host = application("review-turns", &engine);
        let window = host.open_window(Surface::Conversation).window();
        let file = |name: &str| AttachmentRef {
            mime: String::from("text/x-diff"),
            url: format!("file:///{name}"),
            filename: Some(name.to_owned()),
        };
        pick(&host, window, PermissionTier::ReadOnly);
        for (turn, (text, name)) in
            [("审阅这份改动", "第一轮.diff"), ("再看修改后的", "第二轮.diff")].into_iter().enumerate()
        {
            host.attach_to_draft(window, file(name), None).unwrap();
            assert_eq!(send(&host, &engine, window, text).as_deref(), Some(READONLY_AGENT), "{text}");
            let prompts = engine.prompts.lock().unwrap();
            let sent = &prompts[turn];
            let files = vec![codepuppy_contracts::session::PromptPartSnapshotV1::File {
                mime: String::from("text/x-diff"),
                url: format!("file:///{name}"),
                filename: Some(name.to_owned()),
            }];
            assert_eq!((&sent.parts, sent.model.as_ref()), (&files, Some(&model())), "{text}");
            assert_eq!(prompts.len(), turn + 1);
        }
        let prompts = engine.prompts.lock().unwrap().clone();
        assert_eq!(prompts[0].session_id, prompts[1].session_id);
        assert_ne!(prompts[0].message_id, prompts[1].message_id);

        // Follow-ups while the review runs, queued or put in, are of the same kind.
        let chat = host.chat(window).unwrap().session.unwrap();
        let generation = host.core.borrow().server.engine_generation;
        let started = TimelineEvent::ExecutionStarted { turn_id: None };
        host.session_live_event(chat, LiveEvent { generation, seq: EventSeq::new(1), event: started });
        for (delivery, text) in [
            (codepuppy_contracts::session::PromptDelivery::Queue, "排队的一条"),
            (codepuppy_contracts::session::PromptDelivery::Steer, "插入的一条"),
        ] {
            host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
            host.conversation_action(window, ConversationAction::SendWith(delivery)).unwrap();
            settle(&host);
            let prompts = engine.prompts.lock().unwrap();
            let sent = prompts.last().unwrap();
            assert_eq!((sent.text.as_str(), sent.delivery), (text, delivery));
            assert_eq!((sent.agent.as_deref(), sent.parts.len()), (Some(READONLY_AGENT), 0), "{text}");
        }
    }

    // ── questions of connectors and hooks ───────────────────────────────────────────────────

    /// An engine that takes answers to its questions as it was told to.
    #[derive(Default)]
    struct Asker {
        takes: Mutex<VecDeque<Result<(), ControlFailure>>>,
        told: Mutex<Vec<codepuppy_session::ElicitationReply>>,
    }

    impl EngineControlPort for Asker {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Ok(())
        }

        fn settle_elicitation(&self, reply: &codepuppy_session::ElicitationReply) -> Result<(), ControlFailure> {
            self.told.lock().unwrap().push(reply.clone());
            self.takes.lock().unwrap().pop_front().unwrap_or(Ok(()))
        }
    }

    /// The question `id` of `owner`, for a name and whether to go on.
    fn question(id: &str, owner: &str) -> codepuppy_contracts::session::ElicitationPrompt {
        let form = format!(
            r#"{{ "id": "{id}", "sessionID": "{owner}", "title": "部署到哪里？", "fields": [
                {{ "key": "name", "type": "string", "required": true }},
                {{ "key": "go", "type": "boolean" }}
            ] }}"#
        );
        serde_json::from_str(&form).unwrap()
    }

    /// Which questions wait, whatever window shows them.
    fn waiting_questions(host: &DesktopHost) -> Vec<String> {
        host.core.borrow().session.snapshot().elicitations.keys().map(ToString::to_string).collect()
    }

    /// T15: what a connector asks through the running engine is answered there, and what came and went
    /// while the stream was broken is caught up with.
    #[test]
    fn a_question_of_the_engine_that_runs_is_answered_there_and_a_broken_stream_hides_none() {
        use feature_conversation::{ELICITATION_SUBMIT, elicitation_input};
        let engine = Arc::<Engine>::default();
        let host = application("asks", &engine);
        let window = host.open_window(Surface::Conversation).window();
        send(&host, &engine, window, "接上它");
        settle(&host);
        let chat = host.chat(window).unwrap();
        let asked = |id: &str, owner: &str| EngineElicitation {
            prompt: question(id, owner),
            directory: Ok(chat.directory.clone()),
        };
        let say = |said: EngineLiveNotification| engine.says.lock().unwrap().push_back(said);

        let own = chat.session.as_ref().unwrap().as_str();
        say(EngineLiveNotification::ElicitationAsked(asked("frm_1", own)));
        settle(&host);
        let key = codepuppy_ui::host::KeyEvent {
            key: codepuppy_ui::host::Key::Text(String::from("正式")),
            mods: codepuppy_ui::host::Mods::NONE,
        };
        assert!(host.handle_key(window, &key, Some(elicitation_input(0))));
        press(&host, window, ELICITATION_SUBMIT);
        settle(&host);
        let told: Vec<_> = engine.told.lock().unwrap().iter().map(|reply| reply.id.to_string()).collect();
        assert_eq!((told, waiting_questions(&host)), (vec![String::from("frm_1")], Vec::new()));

        // Another client answers one; of the next two, one is over before the stream is back.
        say(EngineLiveNotification::ElicitationAsked(asked("frm_2", "global")));
        settle(&host);
        assert_eq!(waiting_questions(&host), ["frm_2"]);
        let owner = codepuppy_contracts::session::ElicitationOwner::Global;
        say(EngineLiveNotification::ElicitationSettled { id: question("frm_2", "global").id, owner });
        say(EngineLiveNotification::ElicitationAsked(asked("frm_3", "global")));
        say(EngineLiveNotification::ElicitationAsked(asked("frm_4", own)));
        settle(&host);
        assert_eq!(waiting_questions(&host), ["frm_3", "frm_4"]);
        *engine.waits.lock().unwrap() = vec![asked("frm_4", own), asked("frm_5", "global")];
        say(EngineLiveNotification::Disconnected { cursor: None });
        settle(&host);
        assert_eq!(waiting_questions(&host), ["frm_3", "frm_4"], "nothing is known to have changed");
        say(EngineLiveNotification::Connected);
        settle(&host);
        assert_eq!(waiting_questions(&host), ["frm_4", "frm_5"]);
        assert_eq!(engine.told.lock().unwrap().len(), 1, "nobody answered for the user");
    }

    /// P1-05: a question that was not taken back stays where it can be taken back again. When nobody knows
    /// whether it was, the engine is asked which questions wait, and told nothing a second time.
    #[test]
    fn a_question_that_was_not_taken_back_stays_and_one_nobody_is_sure_of_is_looked_up() {
        use feature_conversation::ELICITATION_CANCEL;
        let engine = Arc::<Engine>::default();
        let host = application("asks-again", &engine);
        let window = host.open_window(Surface::Conversation).window();
        send(&host, &engine, window, "接上它");
        settle(&host);
        let directory = host.chat(window).unwrap().directory;
        let ask = |id: &str| {
            let asked = EngineElicitation { prompt: question(id, "global"), directory: Ok(directory.clone()) };
            *engine.waits.lock().unwrap() = vec![asked.clone()];
            engine.says.lock().unwrap().push_back(EngineLiveNotification::ElicitationAsked(asked));
            settle(&host);
            assert_eq!(waiting_questions(&host), [id]);
        };
        let cancel = |taken: Result<(), ControlFailure>| {
            engine.takes.lock().unwrap().push_back(taken);
            press(&host, window, ELICITATION_CANCEL);
            settle(&host);
        };
        let told = || engine.told.lock().unwrap().len();

        ask("frm_1");
        cancel(Err(ControlFailure::EngineOffline));
        assert_eq!(waiting_questions(&host), ["frm_1"], "nothing left this side, so the asker waits on");
        assert_eq!(host.job_error(window), Some(ControlFailure::EngineOffline.into()), "and the window says so");
        cancel(Ok(()));
        assert_eq!((waiting_questions(&host), told()), (Vec::new(), 2));

        ask("frm_2");
        cancel(Err(ControlFailure::Unconfirmed));
        assert_eq!((waiting_questions(&host), told()), (vec![String::from("frm_2")], 3), "the engine still names it");
        engine.waits.lock().unwrap().clear();
        cancel(Err(ControlFailure::Unconfirmed));
        assert_eq!((waiting_questions(&host), told()), (Vec::new(), 4), "it arrived after all");
    }

    /// The questions of an engine are gone with it, so one of them is taken back without any. An answer
    /// reaches nobody then.
    #[test]
    fn a_question_whose_engine_has_ended_can_be_taken_back_and_starts_none() {
        let engine = Arc::<Engine>::default();
        let host = application("asked-before", &engine);
        let lazy = host.core.borrow().server.engine.clone().unwrap();
        let settled = |resolution| {
            let prompt = question("frm_1", "global");
            lazy.settle_elicitation(&codepuppy_session::ElicitationReply {
                id: prompt.id,
                owner: prompt.owner,
                resolution,
            })
        };
        assert_eq!(settled(ElicitationResolution::Cancelled { message: None }), Ok(()));
        let answer = codepuppy_contracts::session::ElicitationAnswer::new();
        assert_eq!(settled(ElicitationResolution::Submitted { answer }), Err(ControlFailure::EngineOffline));
        assert_eq!(*engine.starts.lock().unwrap(), 0);
    }

    /// EP-10: a run nobody attends has nobody to ask. What it or a session that works for it asks is on no
    /// page and is taken back once, so that its turn goes on; everybody else's waits for the user.
    #[test]
    fn a_question_of_a_run_nobody_attends_is_on_no_page_and_is_taken_back_once() {
        let engine = Arc::<Engine>::default();
        let host = application("asks-nobody", &engine);
        let window = host.open_window(Surface::Conversation).window();
        send(&host, &engine, window, "你好");
        settle(&host);
        let directory = host.chat(window).unwrap().directory;
        engine.works_for.lock().unwrap().insert(session("ses_child"), session("ses_run"));
        host.core.borrow().server.engine.as_ref().unwrap().attend_all_but(BTreeMap::from([(session("ses_run"), None)]));
        let asked =
            |id: &str, owner: &str| EngineElicitation { prompt: question(id, owner), directory: Ok(directory.clone()) };
        let say = |said: EngineLiveNotification| engine.says.lock().unwrap().push_back(said);
        // Each with who asked it, in the order the engine heard.
        let told = || -> Vec<(String, String)> {
            let told = engine.told.lock().unwrap();
            assert!(told.iter().all(|reply| reply.resolution == ElicitationResolution::Cancelled { message: None }));
            told.iter().map(|reply| (reply.id.to_string(), String::from(reply.owner.clone()))).collect()
        };
        let of = |id: &str, owner: &str| (id.to_owned(), owner.to_owned());
        for (id, owner) in [("frm_1", "ses_run"), ("frm_2", "ses_child"), ("frm_3", "ses_else"), ("frm_4", "global")] {
            engine.waits.lock().unwrap().push(asked(id, owner));
            say(EngineLiveNotification::ElicitationAsked(asked(id, owner)));
        }
        settle(&host);
        assert_eq!(waiting_questions(&host), ["frm_3", "frm_4"]);
        let first = [of("frm_1", "ses_run"), of("frm_2", "ses_child")];
        assert_eq!(told(), first);

        // The stream broke. The engine still names what it was told of, and one that was asked meanwhile.
        engine.waits.lock().unwrap().push(asked("frm_5", "ses_child"));
        for said in [EngineLiveNotification::Disconnected { cursor: None }, EngineLiveNotification::Connected] {
            say(said);
        }
        settle(&host);
        assert_eq!(told(), [first.as_slice(), &[of("frm_5", "ses_child")]].concat(), "each is told of once");
        assert_eq!(waiting_questions(&host), ["frm_3", "frm_4"]);

        // One that may not have arrived is sent again only while the engine still names it. One that did not
        // leave this side goes out with the stream that comes back.
        engine.told.lock().unwrap().clear();
        engine.takes.lock().unwrap().extend([
            Err(ControlFailure::Unconfirmed),
            Ok(()),
            Err(ControlFailure::EngineOffline),
        ]);
        engine.waits.lock().unwrap().push(asked("frm_6", "ses_run"));
        say(EngineLiveNotification::ElicitationAsked(asked("frm_6", "ses_run")));
        settle(&host);
        assert_eq!(told(), [of("frm_6", "ses_run"), of("frm_6", "ses_run")]);
        engine.waits.lock().unwrap().push(asked("frm_7", "ses_run"));
        say(EngineLiveNotification::ElicitationAsked(asked("frm_7", "ses_run")));
        settle(&host);
        assert_eq!(told().len(), 3);
        say(EngineLiveNotification::Connected);
        settle(&host);
        assert_eq!(told()[2..], [of("frm_7", "ses_run"), of("frm_7", "ses_run")]);
        assert_eq!(waiting_questions(&host), ["frm_3", "frm_4"]);
    }

    /// T17: the engine watches the folders that are open, and is told that they are; none is started for it.
    #[test]
    fn a_folder_that_is_open_is_named_to_the_engine_and_what_changes_in_it_is_heard() {
        let engine = Arc::<Engine>::default();
        let host = application("watched", &engine);
        let window = host.open_window(Surface::Conversation).window();
        settle(&host);
        assert_eq!((*engine.starts.lock().unwrap(), engine.viewed.lock().unwrap().len()), (0, 0));
        engine.is_opening.store(true, Ordering::SeqCst);
        send(&host, &engine, window, "你好");
        settle(&host);
        let told = || std::mem::take(&mut *engine.viewed.lock().unwrap());
        let viewed = told();
        let [directory] = viewed.as_slice() else { panic!("told once: {viewed:?}") };
        // One that did not take it is told again until it does.
        for is_opening in [true, false] {
            engine.is_opening.store(is_opening, Ordering::SeqCst);
            let until = Instant::now() + 10 * Duration::from_millis(VIEW_RETRY_MS);
            while engine.viewed.lock().unwrap().is_empty() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
                settle(&host);
            }
            assert_eq!(told(), viewed, "opening: {is_opening}");
        }
        std::thread::sleep(Duration::from_millis(2 * VIEW_RETRY_MS));
        settle(&host);
        assert_eq!(told(), []);

        let change = FolderChange {
            event: String::from("evt_1"),
            directory: directory.clone(),
            file: format!("{}/new.txt", directory.as_str()),
        };
        let FolderChange { event, directory, file } = change.clone();
        engine.says.lock().unwrap().push_back(EngineLiveNotification::FolderChanged { event, directory, file });
        settle(&host);
        assert!(!host.folder_changed(&change), "the folder has heard of it");
        assert!(host.folder_changed(&FolderChange { event: String::from("evt_2"), ..change }));
    }

    #[test]
    fn a_question_is_answered_once_and_one_that_is_over_leaves_the_page() {
        use codepuppy_contracts::session::ElicitationResolution;
        use feature_conversation::{
            ELICITATION_CANCEL, ELICITATION_REFUSED, ELICITATION_SUBMIT, ELICITATION_TIMED_OUT, elicitation_input,
            elicitation_options,
        };
        let asker = Arc::<Asker>::default();
        let folder = std::env::temp_dir().join("cp-engine-questions");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let mut environment = crate::HostEnvironment::system(|_| None);
        environment.engine_control = Some(asker.clone());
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
        let host = composition.desktop_host(config, environment);
        let window = host.open_window(Surface::Conversation).window();
        let find = |key: &str| host.page(window).unwrap().find(key).cloned();
        let typing = |text: &str| {
            let key = codepuppy_ui::host::KeyEvent {
                key: codepuppy_ui::host::Key::Text(text.to_owned()),
                mods: codepuppy_ui::host::Mods::NONE,
            };
            assert!(host.handle_key(window, &key, Some(elicitation_input(0))));
        };
        let told = || asker.told.lock().unwrap().iter().map(|reply| reply.resolution.clone()).collect::<Vec<_>>();

        host.elicitation_asked(question("frm_1", "global"));
        assert!(matches!(find(ELICITATION_SUBMIT), Some(Node::Button { enabled: false, .. })), "a name is required");
        typing("正式");
        let flip = UiIntent::Choose { listbox: elicitation_options(1), index: 0 };
        host.conversation_intent(window, flip).unwrap();
        // The engine refuses it: the card says so and can be sent again.
        asker.takes.lock().unwrap().push_back(Err(ControlFailure::Refused));
        press(&host, window, ELICITATION_SUBMIT);
        assert!(matches!(find(ELICITATION_CANCEL), Some(Node::Button { enabled: false, .. })), "it is on its way");
        settle(&host);
        assert!(find(ELICITATION_REFUSED).is_some());
        typing("环境");
        press(&host, window, ELICITATION_SUBMIT);
        settle(&host);
        assert!(find(ELICITATION_SUBMIT).is_none(), "it is answered");
        let answers: Vec<_> = told()
            .into_iter()
            .map(|resolution| match resolution {
                ElicitationResolution::Submitted { answer } => serde_json::to_value(answer).unwrap(),
                other => panic!("not an answer: {other:?}"),
            })
            .collect();
        let answer = |name: &str| serde_json::json!({ "name": name, "go": true });
        assert_eq!(answers, [answer("正式"), answer("正式环境")]);

        // Taken back by the user. While the engine cannot be reached the asker waits on, and so does the card.
        asker.told.lock().unwrap().clear();
        asker.takes.lock().unwrap().push_back(Err(ControlFailure::EngineOffline));
        host.elicitation_asked(question("frm_2", "global"));
        press(&host, window, ELICITATION_CANCEL);
        settle(&host);
        assert_eq!(host.job_error(window), Some(ControlFailure::EngineOffline.into()));
        press(&host, window, ELICITATION_CANCEL);
        settle(&host);
        assert!(find(ELICITATION_CANCEL).is_none());
        assert_eq!(told(), [const { ElicitationResolution::Cancelled { message: None } }; 2]);

        // Withdrawn by who asked, or left unanswered for too long: nothing goes to the engine.
        asker.told.lock().unwrap().clear();
        let id = |id: &str| codepuppy_contracts::entities::ElicitationRequestId::new(id).unwrap();
        host.elicitation_asked(question("frm_3", "global"));
        host.elicitation_settled(id("frm_3"), ElicitationResolution::Cancelled { message: None });
        assert!(find(ELICITATION_CANCEL).is_none() && find(ELICITATION_TIMED_OUT).is_none());
        host.elicitation_asked(question("frm_4", "global"));
        host.elicitation_settled(id("frm_4"), ElicitationResolution::TimedOut);
        assert!(find(ELICITATION_CANCEL).is_none() && find(ELICITATION_TIMED_OUT).is_some());

        // A press answers the question that was drawn, never the one that took its place.
        host.elicitation_asked(question("frm_5", "global"));
        assert!(matches!(host.present(window, Env::new(false, 1.0)), frame::Frame::Open(_)));
        host.elicitation_settled(id("frm_5"), ElicitationResolution::Cancelled { message: None });
        host.elicitation_asked(question("frm_6", "global"));
        host.conversation_action(window, ConversationAction::CancelElicitation).unwrap();
        settle(&host);
        assert_eq!(told(), []);
        assert!(matches!(host.present(window, Env::new(false, 1.0)), frame::Frame::Open(_)));
        press(&host, window, ELICITATION_CANCEL);
        settle(&host);
        assert_eq!(told().len(), 1);
    }

    // ── tool cards ──────────────────────────────────────────────────────────────────────────

    #[test]
    fn commands_and_edits_open_as_the_settings_say_and_each_card_can_be_turned_over() {
        let (host, engine, window) = chat("tool-cards");
        for (seq, call, tool) in [
            (2, "call_1", "builtin:opencode:shell"),
            (3, "call_2", "builtin:opencode:edit"),
            (4, "call_3", "builtin:opencode:read"),
        ] {
            call_with(&host, seq, call, (tool, ToolOrigin::Builtin), "what it did");
        }
        // The first row is the user's own message.
        let open = |window: WindowId| -> Vec<Option<bool>> {
            let core = host.core.borrow();
            let state = core.windows.get(&window).unwrap();
            let cards = core.conversation_props(window, state).timeline;
            let card = |item| match item {
                feature_conversation::TimelineItemView::ToolCard(card) => Some(card.expanded),
                _ => None,
            };
            cards.into_iter().filter_map(card).collect()
        };
        assert_eq!(open(window), [Some(false), Some(false), None]);
        host.conversation_action(window, ConversationAction::ToggleToolCard(1)).unwrap();
        assert_eq!(open(window), [Some(true), Some(false), None]);
        let other = host.open_window(Surface::Conversation).window();
        host.open_chat_session(other, Some(session("ses_1"))).unwrap();
        assert_eq!(open(other), [Some(false), Some(false), None], "each window turns its own");

        let on = SettingsAction::SetGeneral(feature_settings::GeneralToggle::EditToolPartsExpanded, true);
        host.settings_action(window, on).unwrap();
        settle(&host);
        assert_eq!(open(window), [Some(true), Some(true), None]);
        host.conversation_action(window, ConversationAction::ToggleToolCard(1)).unwrap();
        host.conversation_action(window, ConversationAction::ToggleToolCard(2)).unwrap();
        assert_eq!(open(window), [Some(false), Some(false), None]);
        assert!(engine.answers.lock().unwrap().is_empty());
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
        call_with(host, seq, call, (canonical, origin), "");
    }

    /// The same with what its card says of it.
    fn call_with(host: &DesktopHost, seq: u64, call: &str, (canonical, origin): (&str, ToolOrigin), summary: &str) {
        let tool = ReportedToolCall {
            canonical_id: CanonicalToolId::new(canonical).unwrap(),
            origin,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: ToolCallStatus::Running,
            title: String::from("tool"),
            summary: summary.to_owned(),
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
        let computer = |class| ApprovalAction::ComputerUse { class };
        let asks = [
            ("mcp:codepuppy-computer-use:get_window_state", "policy", ToolOrigin::Mcp, computer(Observe)),
            ("mcp:codepuppy-computer-use:browser_click", "policy", ToolOrigin::Mcp, computer(Page)),
            ("mcp:codepuppy-computer-use:brand_new", "policy", ToolOrigin::Mcp, computer(Act)),
            ("plugin::codepuppy_hub_install", "install", ToolOrigin::Plugin, ApprovalAction::PackageInstall),
            ("plugin:acme:add", "install", ToolOrigin::Plugin, ApprovalAction::PackageInstall),
            ("plugin:codepuppy-cloud:cloud_dispatch", "policy", ToolOrigin::Plugin, ApprovalAction::Tool),
            ("mcp:github:create_issue", "ruleset", ToolOrigin::Mcp, ApprovalAction::Tool),
            ("plugin:acme:deploy", "directory", ToolOrigin::Plugin, ApprovalAction::Tool),
            // Its name is that of the driver, its server is not.
            ("mcp:remote:cua_click", "policy", ToolOrigin::Mcp, ApprovalAction::Tool),
        ];
        for (index, (canonical, asked_by, origin, action)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            let call = format!("call_{index}");
            let resource = format!("call:{call}");
            ask_with(&host, &engine, &request, (canonical, &[&resource], gate(canonical, asked_by)), Some(&call));
            let what = format!("{canonical} {asked_by}");
            assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{what}");
            let facts = host.pending_approvals()[0].facts.clone();
            let server = canonical.split(':').nth(1).filter(|_| origin == ToolOrigin::Mcp);
            assert_eq!((facts.origin, facts.namespace.as_deref()), (origin, server), "{what}");
            assert_eq!((facts.canonical_tool_id.as_str(), facts.action), (canonical, action), "{what}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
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

    // ── a folder outside the project ────────────────────────────────────────────────────────

    /// The engine asks to write in `targets`, each the path and its `directory`, for `resources`.
    fn ask_to_write(
        host: &DesktopHost,
        engine: &Engine,
        request: &str,
        access: &str,
        (resources, targets): (&[&str], &[(&str, &str)]),
    ) {
        let targets: Vec<serde_json::Value> = targets
            .iter()
            .map(|(absolute, directory)| serde_json::json!({ "absolute": absolute, "directory": directory }))
            .collect();
        let metadata = serde_json::json!({ "directoryAccess": { "access": access, "targets": targets } });
        ask_with(host, engine, request, ("external_directory", resources, metadata), None);
    }

    /// What `script` prints for the path `path`. Only adapters touch files, so the system's own tools do
    /// it here.
    fn shell(script: &str, path: &str) -> String {
        run_tool("/bin/sh", &["-c", script, "sh", path], &std::env::temp_dir()).trim_end().to_owned()
    }

    /// A folder beside the project, by its real path.
    fn folder_beside(host: &DesktopHost, name: &str) -> String {
        let project = host.core.borrow().workspace.service.snapshot().open[0].directory.clone();
        let make = r#"mkdir -p "$1" && cd "$1" && pwd -P"#;
        shell(make, &format!("{}-{name}", project.as_str()))
    }

    /// The request as `approveRefusedWrites` of `packages/ext/src/policy/index.ts` makes it.
    #[test]
    fn a_folder_the_user_lets_be_written_is_opened_in_the_running_engine_and_kept() {
        let (host, engine, window) = chat("folder-write");
        let folder = folder_beside(&host, "other");
        let (file, whole) = (format!("{folder}/notes.md"), format!("{folder}/*"));
        ask_to_write(&host, &engine, "per_1", "write", (&[&whole], &[(&file, &folder)]));
        let shown = host.pending_approvals()[0].facts.target_identity.clone().expect("the card is about a folder");
        let [shown] = shown.as_slice() else { panic!("one folder: {shown:?}") };
        assert_eq!((shown.requested_path.as_str(), shown.canonical_dir.as_str()), (&*folder, &*folder));
        let real = codepuppy_platform::directory_identity(std::path::Path::new(&folder)).unwrap();
        assert_eq!((shown.device_id, shown.inode_id), (real.device, real.inode));
        assert!(!shown.is_protected_subpath);

        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!(host.job_error(window), None);
        assert_eq!(
            *engine.opened.lock().unwrap(),
            [std::slice::from_ref(&folder)],
            "the fence of the engine that runs was revised"
        );
        assert_eq!(answered_and_waiting(&host, &engine), (vec![(String::from("per_1"), true)], Vec::new()));
        let policy = host.core.borrow().approvals.policy.clone();
        for document in [PolicyDocument::WriteLocations, PolicyDocument::CapabilityRules] {
            let Ok(RawReadOutcome::Bytes(bytes)) = policy.read(document) else { panic!("{document:?} was not kept") };
            assert!(String::from_utf8(bytes).unwrap().contains(&folder), "{document:?}");
        }
    }

    #[test]
    fn a_folder_that_was_replaced_or_is_protected_is_not_opened() {
        let (host, engine, window) = chat("folder-refused");
        let (moved, kept) = (folder_beside(&host, "moved"), folder_beside(&host, "kept"));
        let internals = format!("{kept}/.git");
        shell(r#"mkdir -p "$1""#, &internals);
        for (request, folder) in [("per_1", &moved), ("per_2", &internals)] {
            let (file, whole) = (format!("{folder}/a"), format!("{folder}/*"));
            ask_to_write(&host, &engine, request, "write", (&[&whole], &[(&file, folder)]));
            let shown = host.pending_approvals()[0].facts.target_identity.clone().unwrap();
            assert!(shown.iter().all(|shown| shown.is_protected_subpath == (*folder == internals)));
            if *folder == moved {
                // One made beside it first is certainly another folder.
                shell(r#"mkdir "$1-new" && rm -r "$1" && mv "$1-new" "$1""#, folder);
            }
            host.run_command(window, Command::ApprovalAllowOnce).unwrap();
            settle(&host);
            assert!(engine.opened.lock().unwrap().is_empty(), "{folder}");
            assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request.to_owned()]), "{folder}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().clear();
        }
    }

    /// One card stands for every folder a command was refused in (`approveRefusedWrites`), and one answer
    /// opens them all: together, each as itself, and none while any of them is not what the card showed.
    #[test]
    fn the_folders_of_one_request_are_opened_together_or_not_at_all() {
        let (host, engine, window) = chat("folders-write");
        let ask = |request: &str, folders: [&str; 2]| {
            let [first, second] = folders.map(|folder| (format!("{folder}/a.txt"), format!("{folder}/*")));
            let targets = [(first.0.as_str(), folders[0]), (second.0.as_str(), folders[1])];
            ask_to_write(&host, &engine, request, "write", (&[&first.1, &second.1], &targets));
        };
        let sound = folder_beside(&host, "sound");
        let other = folder_beside(&host, "sound-too");
        for (request, choice) in [("per_1", Command::ApprovalAllowOnce), ("per_2", Command::ApprovalAllowAlways)] {
            ask(request, [&sound, &other]);
            host.run_command(window, choice).unwrap();
            settle(&host);
            assert_eq!(host.job_error(window), None);
            let opened = std::mem::take(&mut *engine.opened.lock().unwrap());
            assert_eq!(opened, [[sound.clone(), other.clone()]], "{request}: one revision");
            let answered = std::mem::take(&mut *engine.answers.lock().unwrap());
            assert_eq!(answered, [(request.to_owned(), true)]);
        }
        let policy = host.core.borrow().approvals.policy.clone();
        for document in [PolicyDocument::WriteLocations, PolicyDocument::CapabilityRules] {
            let Ok(RawReadOutcome::Bytes(bytes)) = policy.read(document) else { panic!("{document:?} was not kept") };
            let kept = String::from_utf8(bytes).unwrap();
            for folder in [&sound, &other] {
                let named = [format!("{folder}\""), format!("{folder}/*\"")];
                assert!(named.iter().any(|named| kept.contains(named)), "{document:?}: {kept}");
            }
        }

        let (moved, kept) = (folder_beside(&host, "swapped"), folder_beside(&host, "holds"));
        let internals = format!("{kept}/.git");
        shell(r#"mkdir -p "$1""#, &internals);
        for (request, folder) in [("per_3", &moved), ("per_4", &internals)] {
            ask(request, [&sound, folder]);
            if *folder == moved {
                shell(r#"mkdir "$1-new" && rm -r "$1" && mv "$1-new" "$1""#, folder);
            }
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            assert!(engine.opened.lock().unwrap().is_empty(), "{folder}");
            assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request.to_owned()]), "{folder}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().clear();
        }
    }

    /// Opening the folder such a request names would open more, or less, than it asks for.
    #[test]
    fn a_request_that_names_more_or_less_than_the_folders_it_writes_in_is_about_none() {
        let (host, engine, window) = chat("folder-other");
        let (one, two) = (folder_beside(&host, "one"), folder_beside(&host, "two"));
        let [of_one, of_two] = [&one, &two].map(|folder| format!("{folder}/*"));
        let [in_one, in_two] = [&one, &two].map(|folder| format!("{folder}/a.txt"));
        let (made, of_made) = (format!("{one}/made"), format!("{one}/made/*"));
        type Ask<'a> = (&'a str, &'a [&'a str], &'a [(&'a str, &'a str)]);
        let asks: [Ask<'_>; 7] = [
            ("read", &[&of_one], &[(&in_one, &one)]),
            ("write", &[&of_one, &of_two], &[(&in_one, &one)]),
            ("write", &[&of_one], &[(&in_one, &one), (&in_two, &two)]),
            ("write", &[&of_one, &of_made], &[(&in_one, &one), (&made, &one)]),
            // A folder that is not there yet goes with the one it will be made in.
            ("write", &[&of_made], &[(&made, &one)]),
            ("write", &[&of_one], &[]),
            ("write", &[&of_made], &[(&made, &made)]),
        ];
        for (index, (access, resources, targets)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            ask_to_write(&host, &engine, &request, access, (resources, targets));
            assert_eq!(host.pending_approvals()[0].facts.target_identity, None, "{access} {resources:?}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
        }
        // Several files of one folder are one folder.
        ask_to_write(&host, &engine, "per_same", "write", (&[&of_one], &[(&in_one, &one), (&in_one, &one)]));
        assert!(host.pending_approvals()[0].facts.target_identity.is_some());
    }

    // ── who answers ─────────────────────────────────────────────────────────────────────────

    /// Settings of an earlier version, with permissions approved automatically.
    fn approve_automatically(host: &DesktopHost) {
        let current = host.settings_snapshot().ui;
        let service = Arc::clone(&host.core.borrow().settings);
        let on = |ui: &mut codepuppy_contracts::settings::CodePuppySettings| {
            ui.permissions.auto_approve = true;
            true
        };
        service.edit_ui(current.as_ref(), on).unwrap();
        settle(host);
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.permissions.auto_approve), Some(true));
    }

    /// The requests the engine got an answer to, and those that wait for the user.
    fn answered_and_waiting(host: &DesktopHost, engine: &Engine) -> (Vec<(String, bool)>, Vec<String>) {
        let waiting = host.pending_approvals().iter().map(|card| card.request.to_string()).collect();
        (engine.answers.lock().unwrap().clone(), waiting)
    }

    /// What a chat may do without asking is its tier, which the engine goes by before it asks at all
    /// (EP-08): what reaches this host is the user's to answer.
    #[test]
    fn what_an_earlier_version_approved_automatically_waits_for_the_user() {
        let (host, engine, window) = chat("auto-approve");
        approve_automatically(&host);
        call_tool(&host, 2, "call_cloud", "plugin:codepuppy-cloud:cloud_dispatch", ToolOrigin::Plugin);
        let asks: [(&str, &[&str], Option<&str>); 8] = [
            ("shell", &["cargo build"], None),
            ("edit", &["src/main.rs"], None),
            ("webfetch", &["https://example.com/"], None),
            ("some_plugin_tool", &["*"], None),
            ("external_directory", &["/tmp/other/*"], None),
            ("codepuppy_hub_install", &["*"], None),
            ("computer_use", &["*"], None),
            ("cloud_dispatch", &["*"], Some("call_cloud")),
        ];
        for (index, (action, resources, call)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            ask_for(&host, &engine, &request, (action, resources), call);
            assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{action}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().clear();
        }
        let kept = host.settings_snapshot().ui.map(|ui| ui.value.permissions.auto_approve);
        assert_eq!(kept, Some(true), "the document stays as it was written");
    }
}
