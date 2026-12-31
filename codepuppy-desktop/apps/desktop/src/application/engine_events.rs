//! What the running engine reports by itself reaches the host here (design §4.9 RT-07, RT-10).
//!
//! Each poll takes what the event stream of the current engine delivered and applies it on the UI
//! thread, which waits for nothing: session events go to the timelines, and every read that follows
//! from a report (a history after a gap, the models an engine offers now) runs on the engine lane.
//! What an approval is about is looked up first ([`super::look_ups`]). Then it goes to the desk on the
//! decision lane, after the decisions queued before it.

use codepuppy_contracts::entities::{
    CanonicalToolId, ElicitationRequestId, EnginePurpose, McpAppViewId, ToolAuthority, ToolOrigin,
};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::session::{ElicitationOwner, ElicitationPrompt, ElicitationResolution};
use codepuppy_engine::life::{Delay, ToldDelay};
use codepuppy_engine::{
    ApprovalSource, AskedBy, EngineApproval, EngineElicitation, EngineLiveNotification, EngineReadError, SessionLine,
};
use codepuppy_extensions::chat_install::InstallCard;
use codepuppy_permissions::directory_fence::DirectoryTargets;
use codepuppy_permissions::egress_cua::{ComputerUseClass, EgressDestination};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, OutboundTransport, risk_from_metadata};
use codepuppy_permissions::rules::EXTERNAL_DIRECTORY_ACTION;
use codepuppy_permissions::{FolderAccess, PolicyBasis, RememberBasis};
use codepuppy_platform::package_managers::Destination;
use codepuppy_preview::connector_view_of;
use codepuppy_session::timeline::TimelineEvent;
use codepuppy_session::{ChatListing, ChatWaits, Command as SessionCommand, LiveEngine, ToolDisplaySnapshotV1};
use codepuppy_workspace::FolderChange;

use super::approvals::{ApprovalsView, DeskWork};
use super::look_ups::LookUpOf;
use super::receipts::Scope;
use super::*;
use crate::composition::engine::{EngineDemand, EngineHold};
use crate::composition::local::{EngineProjects, protected_for_user};
use crate::composition::managed_engine::predecessor_may_run;
use crate::runtime::{AcquireError, Due, ResourceKey};

/// The server scope (`LifecycleScope::Server`): the engine generation and what reaches the engine.
pub(super) struct ServerScope {
    generation: EngineGeneration,
    /// The engine prompt transport; `None` until an engine is connected.
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    control: Option<Arc<dyn EngineControlPort>>,
    /// The engine behind the ports above when it starts on demand.
    engine: Option<Arc<LazyEngine>>,
    /// The running engine generation the host last took the registrations of.
    registered: Option<EngineGeneration>,
    /// Counts the registrations the engine published.
    registrations: u64,
    /// What the engine reported and the host still has to act on.
    news: EngineNews,
}

/// What an engine is started for.
#[derive(Clone)]
pub(super) enum Wanted {
    /// The history of a session a window opened.
    History(SessionId),
    /// The projects and chats the engine keeps.
    Chats,
    /// What the last turn of a session changed.
    Changes(SessionId),
    /// The documents a session wrote.
    Files(SessionId),
}

impl Wanted {
    const fn history(&self) -> Option<&SessionId> {
        match self {
            Self::History(session) => Some(session),
            Self::Chats | Self::Changes(_) | Self::Files(_) => None,
        }
    }
}

/// What follows from the engine for others, and for its own receipts.
pub(super) enum EngineEffect {
    /// What this host shows of the session is not certain: its history is due.
    ReadAgain(SessionId),
    /// The user stopped the command that was at work for the session.
    CallStopped(SessionId),
    /// Whether the engine still waits for the answer to this question is not known.
    QuestionUncertain(ElicitationRequestId),
    /// The engine that was started for what `window` wanted runs, or does not. `None`: the account it was asked for has
    /// gone, which says nothing of an engine, and whoever is there now is asked anew.
    Started { window: WindowId, wanted: Wanted, runs: Option<bool> },
    /// The engine said what it holds of a session; `None` when it is gone or says nothing any more.
    /// `known` are the requests of it that were shown before.
    SessionRead { session: SessionId, known: Vec<ApprovalRequestId>, read: Option<Box<SessionRead>> },
    /// The engine said which questions wait in a folder; `known` were asked before.
    QuestionsRead { known: Vec<ElicitationRequestId>, waiting: Vec<EngineElicitation> },
    /// The engine said which sessions run and whom they and those it was asked for work for.
    LinesRead(Vec<SessionLine>),
    /// The engine listed its projects and chats; `None` when it is gone.
    ChatsListed(Option<Result<ChatListing, EngineReadError>>),
    /// The engine that runs registered its models again.
    Registered,
    /// What a request of the engine is about was looked up.
    RequestLookedUp(Box<EngineApproval>, LookedUp),
}

/// What a window says that asked for an engine and got none.
pub(super) fn not_started(error: &AcquireError) -> HostError {
    if predecessor_may_run(error) {
        return HostError::OperationRefused(Message::AppEngineUnconfirmed);
    }
    ControlFailure::EngineOffline.into()
}

/// Reports applied by one poll. The rest waits for the next one, so a burst never holds up a frame.
const REPORTS_PER_POLL: usize = 512;

/// How long after a read of a chat had no answer that chat is read again, of which there is something to show.
const READ_AGAIN_NANOS: u64 = 15_000_000_000;

/// What the engine reported and the host still has to act on.
#[derive(Default)]
pub(super) struct EngineNews {
    /// The sessions whose history is read, again when something was missed after that read began.
    histories: Due<SessionId>,
    /// Those of them something was heard of during that read. It shows with a history alone, and may be the last there is
    /// to hear.
    heard_meanwhile: BTreeSet<SessionId>,
    /// Those of which something was heard that no read has brought to a page since, with when one last had no answer.
    unshown: BTreeMap<SessionId, MonotonicInstant>,
    /// Sessions an engine is started for to read their history, once for each start that is under way.
    starting: Vec<SessionId>,
    /// The windows that opened a session whose history has not arrived yet, with what each was told
    /// about a read that failed.
    opened: BTreeMap<SessionId, BTreeMap<WindowId, Option<HostError>>>,
    /// The sessions an engine that is gone left open: nobody knows what they are at until another one says so.
    left_open: BTreeSet<SessionId>,
    /// An engine was asked for those since. What it gave no answer about does not come by itself.
    has_asked: bool,
    /// The engine that ended by itself and that nothing here followed yet but the messages that wait.
    lost: Option<EngineGeneration>,
    /// The pages say that no engine comes any more by itself.
    stays_down: bool,
    /// What they say of one that is late.
    late: ToldDelay,
    /// The list of the projects and chats, and whether the last try to read it failed.
    chats: Due<()>,
    chats_failed: bool,
    /// The folders whose waiting questions are read.
    question_folders: Due<CanonicalDirectory>,
    /// The questions that wait, with the folder each was asked in.
    questions: BTreeMap<ElicitationRequestId, CanonicalDirectory>,
    /// Questions this engine no longer waits for; a read that began before may still list them.
    questions_over: BTreeSet<ElicitationRequestId>,
    /// Sessions nobody here knows whom they work for, and with `None` which sessions run. One read answers all.
    lines: Due<Option<SessionId>>,
    /// The sessions the engine was asked about already.
    lines_asked: BTreeSet<SessionId>,
    models: Due<()>,
    /// The folders it has opened that its connectors are not in yet.
    folders_opened: BTreeSet<CanonicalDirectory>,
    /// What the desk has not heard yet, in the order it was heard of.
    approvals: VecDeque<ApprovalNews>,
    /// The requests that are looked up, or wait for that.
    looking_up: BTreeSet<ApprovalRequestId>,
    /// Requests this engine no longer waits for; a read that began before may still list them.
    settled: BTreeSet<ApprovalRequestId>,
}

enum ApprovalNews {
    Asked(Box<EngineApproval>, LookedUp),
    /// Nobody waits for the answer any more, and whether the call goes on, as far as the engine said.
    Settled(ApprovalRequestId, Option<bool>),
    /// The user stopped computer use: no answer before this one allows it any more.
    ComputerStopped,
}

/// What the disk and the engine say about a request, before the desk has it.
#[derive(Clone)]
pub(super) struct LookedUp {
    /// The folders it is to write, as they really were then, for the card to be decided about.
    target_identity: Option<DirectoryTargets>,
    origin: Option<ApprovalOrigin>,
    /// Where what it installs goes.
    installs: Vec<Destination>,
    /// The package of the catalog it installs.
    package: Option<Box<InstallCard>>,
}

impl EngineNews {
    /// Another engine answers from now on; it knows nothing of the requests of the one before it.
    fn engine_replaced(&mut self) {
        self.has_asked = false;
        self.approvals.clear();
        self.looking_up.clear();
        self.settled.clear();
        self.unshown.clear();
        self.question_folders.forget_all();
        self.questions.clear();
        self.questions_over.clear();
        self.lines.forget_all();
        self.lines_asked.clear();
        self.folders_opened.clear();
    }

    /// What was heard of a chat may be the last there is to hear, so nothing else asks for what is still to be shown of it.
    fn reads_again(&mut self, now: MonotonicInstant) {
        for (session, unanswered) in &mut self.unshown {
            if now.saturating_elapsed_since(*unanswered) >= READ_AGAIN_NANOS {
                *unanswered = now;
                self.histories.want(session.clone());
            }
        }
    }

    /// The engine was asked for `lines`. When it did not answer, the next word of one of them asks again.
    fn lines_over(&mut self, lines: &BTreeSet<Option<SessionId>>, is_answered: bool) {
        for line in lines {
            self.lines.ended(line);
            if let (Some(session), false) = (line, is_answered) {
                self.lines_asked.remove(session);
            }
        }
    }
}

impl ServerScope {
    pub(super) fn start(
        generation: EngineGeneration,
        prompts: Option<Arc<dyn codepuppy_session::Ports>>,
        control: Option<Arc<dyn EngineControlPort>>,
        engine: Option<Arc<LazyEngine>>,
    ) -> Self {
        Self { generation, prompts, control, engine, registered: None, registrations: 0, news: EngineNews::default() }
    }

    /// The engine generation everything is asked under now.
    pub(super) const fn generation(&self) -> EngineGeneration {
        self.generation
    }

    /// The engine that starts on demand, if there is one.
    pub(super) const fn engine(&self) -> Option<&Arc<LazyEngine>> {
        self.engine.as_ref()
    }

    pub(super) const fn prompts(&self) -> Option<&Arc<dyn codepuppy_session::Ports>> {
        self.prompts.as_ref()
    }

    /// The engine that runs now, and whether a folder was taken back that it may still open.
    pub(super) fn live(&self) -> Option<LiveEngine> {
        let Some(engine) = &self.engine else {
            let generation = self.generation;
            return self.prompts.as_ref().map(|_| LiveEngine { generation, fence_taken_back: false });
        };
        let generation = engine.running_generation()?;
        Some(LiveEngine { generation, fence_taken_back: engine.keeps_out_of_the_fence_of(generation) })
    }

    /// Whether the running engine still has a folder open that the user took back.
    pub(super) fn keeps_a_folder_taken_back(&self) -> bool {
        self.engine.as_ref().is_some_and(|engine| engine.keeps_out_of_the_fence_of(self.generation))
    }

    /// Whether the engine of `generation` runs and everything is asked under it: only then is what it asks for a request.
    pub(super) fn runs(&self, generation: EngineGeneration) -> bool {
        generation == self.generation && self.engine.as_ref().is_none_or(|engine| takes_answers(engine, generation))
    }

    /// The engine that ended by itself, once. What else follows from that is [due](HostCore::follow_loss).
    pub(super) fn take_loss(&mut self) -> Option<EngineGeneration> {
        let lost = self.engine.as_ref()?.take_loss()?;
        self.news.lost = Some(lost);
        Some(lost)
    }

    /// Whether an engine runs that a control could reach.
    pub(super) fn is_reachable(&self) -> bool {
        match &self.engine {
            Some(engine) => engine.is_running(EnginePurpose::Interactive),
            None => self.control.is_some(),
        }
    }

    /// Keeps the engine that reported `turn` for as long as that turn of `session` runs on it.
    pub(super) fn follow_turn(&self, session: &SessionId, turn: TurnChange) {
        let Some(engine) = &self.engine else { return };
        match turn {
            TurnChange::Started(generation) => {
                engine.turn_started_in(session, generation);
            }
            TurnChange::Ended(generation) => engine.turn_ended_in(session, generation),
        }
    }

    /// The projects and chats could not be read. An engine that is not there does not list what changed meanwhile either;
    /// the next one lists it all.
    fn leaves_chats_unread(&mut self, is_offline: bool) {
        self.news.chats_failed = true;
        if is_offline {
            self.news.chats.forget(&());
        }
    }

    /// `window` waits for the history of `session`, which is due. Returns what an earlier read was reported with there.
    fn is_awaited_by(&mut self, window: WindowId, session: SessionId) -> Option<HostError> {
        let told = self.news.opened.entry(session.clone()).or_default().insert(window, None);
        self.news.histories.want(session);
        told.flatten()
    }

    /// No window waits any more for what it opened. Returns what each was told of a read that failed.
    pub(super) fn nothing_is_awaited(&mut self) -> impl Iterator<Item = (WindowId, Option<HostError>)> + use<> {
        if let Some(engine) = &self.engine {
            engine.nobody_waits();
        }
        self.news.left_open.clear();
        std::mem::take(&mut self.news.opened).into_values().flatten()
    }

    /// What hears of running turns where no engine starts on demand.
    pub(super) const fn control(&self) -> Option<&Arc<dyn EngineControlPort>> {
        self.control.as_ref()
    }

    /// Whether this host makes the transcripts of attached files itself. A host whose engine controls were given to it leaves
    /// them to that engine.
    pub(super) const fn makes_transcripts(&self) -> bool {
        self.engine.is_some() || self.control.is_none()
    }

    /// The engine does not wait for the answer to `request` any more; `is_allowed` is what it said of the call.
    fn approval_over(&mut self, request: ApprovalRequestId, is_allowed: Option<bool>) {
        self.news.settled.insert(request.clone());
        self.news.approvals.push_back(ApprovalNews::Settled(request, is_allowed));
    }

    /// How often the engine published what it registered.
    pub(super) const fn registrations(&self) -> u64 {
        self.registrations
    }

    /// What the engine reported that no lane took yet.
    pub(super) fn waiting(&self) -> usize {
        self.news.histories.len_wanted() + self.news.approvals.len() + self.news.models.len_wanted()
    }

    /// Whether the engine no longer waits for the answer to `request`.
    pub(super) fn is_settled(&self, request: &ApprovalRequestId) -> bool {
        self.news.settled.contains(request)
    }

    /// Whether a window that opened `session` still waits for its history.
    pub(super) fn is_awaited(&self, session: &SessionId) -> bool {
        self.news.opened.contains_key(session)
    }

    /// Whether the history of `session` is on its way, or the engine that has it starts.
    pub(super) fn is_history_due(&self, session: &SessionId) -> bool {
        let is_to_come = !self.news.has_asked && !self.stays_down();
        self.is_asked_for(session) || (self.news.left_open.contains(session) && is_to_come)
    }

    fn is_asked_for(&self, session: &SessionId) -> bool {
        self.news.starting.contains(session) || self.news.histories.is_due(session)
    }

    fn stays_down(&self) -> bool {
        self.engine.as_ref().is_some_and(|engine| engine.stays_down())
    }

    /// Whether the history of `session` waits for an engine that does not come any more unless somebody presses
    /// for one.
    pub(super) fn is_out_of_reach(&self, session: &SessionId) -> bool {
        self.stays_down() && self.news.left_open.contains(session) && !self.is_asked_for(session)
    }

    /// How long the engine has been waited for already, and since when, once that is too long.
    pub(super) const fn late(&self) -> Option<(Delay, UtcTimestamp)> {
        self.news.late.told()
    }

    /// No engine said yet what `chat` is at.
    pub(super) fn leaves_open(&mut self, chat: Option<SessionId>) {
        self.news.left_open.extend(chat);
    }

    /// Whether the projects and chats are on their way.
    pub(super) fn is_listing_chats(&self) -> bool {
        self.news.chats.is_due(&())
    }

    /// Something of the projects or chats changed.
    pub(super) fn chats_changed(&mut self) {
        self.news.chats.want(());
    }

    /// The projects and chats are asked for from the engine that starts now, whatever became of them before.
    pub(super) fn chats_are_due(&mut self) {
        self.news.chats.want(());
        self.news.chats_failed = false;
    }

    /// Whether the last try to read the projects and chats failed.
    pub(super) const fn chats_unread(&self) -> bool {
        self.news.chats_failed
    }

    /// Something of `session` ended that may have asked for something: the engine says which of the requests in
    /// `shown` still wait, for it does not say that one was dropped.
    pub(super) fn requests_are_due(&mut self, session: &SessionId, shown: &ApprovalsView) {
        if !shown.asked_by_engine(Some(session)).is_empty() {
            self.news.histories.want(session.clone());
        }
    }

    /// The folders the engine has opened that its connectors are not in yet.
    pub(super) const fn folders_opened(&self) -> &BTreeSet<CanonicalDirectory> {
        &self.news.folders_opened
    }

    /// Its connectors are on their way into those folders.
    pub(super) fn connectors_follow(&mut self) {
        self.news.folders_opened.clear();
    }

    /// The interactive engine as the registry knows it, starting or running.
    pub(super) fn interactive(&self) -> Option<(ResourceKey, LeaseGeneration)> {
        let engine = self.engine.as_ref()?;
        let key = engine.key(EnginePurpose::Interactive).ok()?;
        let generation = engine.registry().view(&key)?.generation;
        Some((key, generation))
    }
}

impl HostCore {
    pub(super) fn engine_effect(&mut self, effect: EngineEffect) -> Result<(), HostError> {
        match effect {
            EngineEffect::ReadAgain(session) => self.server.news.histories.want(session),
            EngineEffect::CallStopped(session) => {
                // The engine does not say that it waits no more for what the command asked. An answer that is on its
                // way there may have asked it as well: only the engine knows that.
                let timeline = self.conversation.snapshot().timeline(&session);
                if !timeline.is_some_and(SessionTimeline::is_running) {
                    for request in self.approvals.view().asked_by_engine(Some(&session)) {
                        self.server.approval_over(request, None);
                    }
                }
                self.server.news.histories.want(session);
            }
            // It is asked which questions of that folder it has.
            EngineEffect::QuestionUncertain(id) => {
                let folder = self.server.news.questions.get(&id).cloned();
                self.server.news.question_folders.want_each(folder);
            }
            EngineEffect::Started { window, wanted, runs } => {
                if let Wanted::History(session) = &wanted {
                    let starting = &mut self.server.news.starting;
                    if let Some(at) = starting.iter().position(|due| due == session) {
                        starting.swap_remove(at);
                    }
                }
                let (runs, is_refused) = (runs == Some(true), runs == Some(false));
                match wanted {
                    Wanted::History(session) if runs => self.read_for(window, session),
                    Wanted::Chats if is_refused => self.chats_unlisted(None),
                    // The next engine lists them all.
                    Wanted::Chats if !runs => self.server.news.chats.forget(&()),
                    Wanted::Changes(session) => self.workspace.changes_engine_started(&session, !is_refused),
                    Wanted::Files(session) => self.workspace.files_engine_started(&session, !is_refused),
                    Wanted::History(_) | Wanted::Chats => {}
                }
                self.kernel.redraw();
                if runs {
                    // Takes over the engine that started, and reads what is due from it.
                    self.follow_engine();
                }
            }
            EngineEffect::SessionRead { session, known, read } => {
                self.session_read(session, known, read.map(|read| *read));
            }
            EngineEffect::QuestionsRead { known, waiting } => self.questions_read(known, waiting),
            EngineEffect::LinesRead(lines) => self.lines_read(lines),
            EngineEffect::ChatsListed(listed) => self.chats_listed(listed),
            EngineEffect::Registered => {
                self.server.registrations += 1;
                self.engine_registered();
            }
            EngineEffect::RequestLookedUp(asked, looked_up) => {
                self.server.news.approvals.push_back(ApprovalNews::Asked(asked, looked_up));
                self.tell_desk();
            }
        }
        Ok(())
    }

    /// The user stopped computer use while the desk was still busy.
    pub(super) fn computer_stopped(&mut self) {
        self.server.news.approvals.push_back(ApprovalNews::ComputerStopped);
        self.tell_desk();
    }

    /// Starts the engine for what `window` wants, off the frame, before what is due is read from it; the
    /// window is told when it does not run.
    pub(super) fn start_engine_for(
        &mut self,
        window: WindowId,
        owner: LeaseOwner,
        subject: &'static str,
        wanted: Wanted,
    ) -> Result<(), HostError> {
        let Some(engine) = self.server.engine.clone() else { return Ok(()) };
        // Only the chat that is waited for says that its history cannot be read.
        let within: &[Scope] = match &wanted {
            Wanted::History(_) => &[Scope::Account, Scope::Session],
            Wanted::Chats | Wanted::Changes(_) | Wanted::Files(_) => &[Scope::Account],
        };
        let (history, unheard, unasked) = (wanted.history().cloned(), wanted.clone(), wanted.clone());
        let ended = move |effects: &mut Effects, wanted, runs| {
            effects.look_again(EngineEffect::Started { window, wanted, runs });
        };
        let start = move || -> Settle<ServerScope> {
            let started = engine.request_blocking(owner, EngineDemand::user(subject));
            let started = started.map(|held| drop(EngineHold::new(engine, held)));
            Box::new(move |_, standing, effects| {
                let runs = started.is_ok();
                ended(effects, wanted, (runs || standing.is_current()).then_some(runs));
                started.err().map(|error| not_started(&error))
            })
        };
        let start = Job::on(LaneName::Engine, start).asked_in(window).within(within);
        let start = start.if_lost(move |_, standing, effects| {
            ended(effects, unheard, standing.is_current().then_some(false));
        });
        self.submit(start.if_not_begun(move |_, _, effects| ended(effects, unasked, None)))?;
        self.server.news.starting.extend(history);
        Ok(())
    }

    /// Follows the engine without waiting: the milestones it reached join the timeline, prompts it
    /// became ready for go out, a new generation is taken over with what it registered, what it
    /// reported is applied, what is idle for long enough is stopped and what runs earlier code of the packages
    /// makes room for the next. Returns whether anything shown changed.
    pub(super) fn follow_engine(&mut self) -> bool {
        let before = (self.kernel.generation, self.windows.changes());
        let Some(engine) = self.server.engine.clone() else {
            self.follow_waiting_sends();
            return (self.kernel.generation, self.windows.changes()) != before;
        };
        engine.registry().tick();
        if engine.look_after() {
            self.start_next_engine();
        }
        for (milestone, at) in self.kernel.diagnostics.milestones() {
            // One the timeline has already stays as it is.
            self.kernel.timeline.mark(milestone, at, None).ok();
        }
        self.follow_waiting_sends();
        self.follow_warm_up(&engine);
        self.take_over_engine();
        self.follow_events(&engine);
        self.follow_waiting_sends();
        self.follow_loss(&engine);
        self.report_viewed_folders(&engine);
        (self.kernel.generation, self.windows.changes()) != before
    }

    /// Takes over the generation of the engine that runs now, once, with what it registered.
    pub(super) fn take_over_engine(&mut self) {
        let running = self.server.engine.as_ref().and_then(|engine| engine.running_generation());
        let Some(generation) = running else { return };
        if self.server.registered.replace(generation) == running {
            return;
        }
        self.kernel.redraw();
        self.end_unanswered();
        self.server.news.engine_replaced();
        self.advance_engine_generation(generation);
        self.conversation.wake_outgoing_backoff(false);
        self.server.registrations += 1;
        self.engine_registered();
        self.server.chats_changed();
        self.workspace.service().views_unknown();
    }

    /// Once the engine is gone nothing it ran goes on, however it ended, and nobody waits for what it asked. Another
    /// one is brought back whatever the windows show: the user hears then what became of a turn they do not look at,
    /// and of what a chat had left at work in the background, which nobody here knows of. One that was let go of when
    /// nothing ran any more is not missed.
    fn follow_loss(&mut self, engine: &Arc<LazyEngine>) {
        // One that ended before it was heard of here is the last one just as well.
        let is_lost = self.server.news.lost.take().is_some_and(|lost| lost >= self.server.generation);
        let is_gone = engine.running_generation().is_none() && self.server.registered.take().is_some();
        let left_a_chat = is_gone && self.conversation.runs_a_turn();
        if left_a_chat {
            engine.left_a_chat();
        }
        if is_lost || left_a_chat {
            self.stream_changed(SessionCommand::EngineGone);
            let news = &mut self.server.news;
            news.left_open.extend(news.histories.forget_all());
            news.left_open.extend(news.opened.keys().cloned());
            // The next one comes by itself.
            news.has_asked = false;
        }
        if is_lost || is_gone {
            self.end_unanswered();
            for request in self.approvals.view().asked_by_engine(None) {
                self.server.approval_over(request, None);
            }
            let questions: Vec<_> = self.server.news.questions.keys().cloned().collect();
            questions.into_iter().for_each(|id| self.question_over(id));
            self.tell_desk();
        }
        engine.bring_back(!self.data_clear.is_running());
        let stays_down = engine.stays_down();
        let is_told = std::mem::replace(&mut self.server.news.stays_down, stays_down) == stays_down;
        let (now, time_of_day) = (self.kernel.clock.monotonic(), self.kernel.clock.now_utc());
        if self.server.news.late.follow(engine.delay(), now, time_of_day) || !is_told {
            self.kernel.redraw();
        }
    }

    /// The engine that asked is gone. What the user was still asked about there never ran, which no engine can tell
    /// later: only the desk knows.
    fn end_unanswered(&mut self) {
        for (session, calls) in self.approvals.view().unanswered() {
            self.stream_moved(SessionCommand::EndUnanswered { session, calls });
        }
    }

    /// A new engine generation started: requests, previews and tunnels of the earlier one can no
    /// longer be decided or served, exactly as when the account changes.
    pub(super) fn advance_engine_generation(&mut self, generation: EngineGeneration) {
        if generation == self.server.generation {
            return;
        }
        self.server.generation = generation;
        let account_epoch = self.account.epoch();
        let proxy = ProxyFence { account_epoch, engine_generation: generation };
        if let Some(egress) = self.account.egress() {
            // A start that is further on already moved it.
            egress.advance(proxy);
        }
        let fence = self.fence();
        self.advance_approval_fence(fence);
        let changed = codepuppy_preview::Command::FenceChanged { account_epoch, engine_generation: generation };
        self.preview(changed).ok();
    }

    /// Applies what the current engine reported since the last poll.
    pub(super) fn follow_events(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.generation;
        // Until it is gone for good it may still talk. What it begins or asks for once that was followed here ends nowhere.
        if self.server.registered.is_some() {
            for report in engine.notifications(generation, REPORTS_PER_POLL) {
                self.engine_reported(generation, report);
            }
        }
        self.submit_engine_reads(engine);
        if !self.approvals.is_behind() {
            // Which calls were carried out counts once their engine is gone, so the desk hears it before that.
            self.follow_desk();
        }
        self.tell_desk();
    }

    /// The engine of `generation` talks, and what it said before may not have been heard: what the timelines hold is of
    /// then, so each waits for its history.
    fn look_up_all(&mut self, generation: EngineGeneration) {
        self.stream_changed(SessionCommand::StreamReconnected { generation });
        // Questions may have come and gone while nobody listened.
        let asked: Vec<_> = self.server.news.questions.values().cloned().collect();
        let open: Vec<_> = self.open_folders().collect();
        // Those of a run nobody attends are taken back, whether or not a window shows its project.
        let runs = self.server.engine.as_ref().map(|engine| engine.unattended_folders(generation));
        let due = asked.into_iter().chain(open).chain(runs.into_iter().flatten());
        let is_there = self.server.runs(generation);
        let news = &mut self.server.news;
        news.question_folders.want_each(due);
        // So may subagents, and what one waits for is said once.
        news.lines.want(None);
        // Also one of which no timeline is here yet.
        news.histories.want_each(news.left_open.iter().cloned());
        news.has_asked |= is_there;
    }

    fn engine_reported(&mut self, generation: EngineGeneration, report: EngineLiveNotification) {
        match report {
            EngineLiveNotification::SessionEvent { session, event, .. } => {
                use TimelineEvent::{ExecutionCutOff, ExecutionIdle, ExecutionInterrupted};

                self.place(&session);
                let is_over = matches!(event.event, ExecutionIdle | ExecutionInterrupted | ExecutionCutOff);
                let is_buffered = self.live_event(session.clone(), event) == LiveOutcome::Buffered;
                // After a turn the page shows that alone where it could not be read what was said before.
                let waits = is_buffered || is_over && self.server.is_awaited(&session);
                let news = &mut self.server.news;
                if waits && news.histories.is_on_its_way(&session) {
                    news.heard_meanwhile.insert(session);
                } else if waits {
                    news.histories.want(session);
                }
            }
            EngineLiveNotification::Connected => {
                self.look_up_all(generation);
                // The rule of a tool that nobody confirmed goes before that engine gets far.
                self.settle_leftovers();
            }
            // Whatever else the engine says may be among what was missed.
            EngineLiveNotification::GapDetected { .. } => {
                self.look_up_all(generation);
                self.server.news.models.want(());
                self.server.chats_changed();
                self.connectors_changed();
                self.workspace.service().views_unknown();
            }
            EngineLiveNotification::Disconnected { .. } => self.stream_changed(SessionCommand::StreamDisconnected),
            EngineLiveNotification::Closed { .. } => self.stream_changed(SessionCommand::EngineGone),
            EngineLiveNotification::HistoryRequired { session } => self.server.news.histories.want(session),
            EngineLiveNotification::HelperStarted(helper) => self.helper_found(helper),
            EngineLiveNotification::ApprovalAsked(asked) => {
                self.place(&asked.session);
                self.look_up_request(asked);
            }
            EngineLiveNotification::ApprovalSettled { request, is_allowed, .. } => {
                self.server.approval_over(request, is_allowed);
            }
            EngineLiveNotification::ElicitationAsked(asked) => self.question_asked(asked),
            EngineLiveNotification::ElicitationSettled { id, .. } => self.question_over(id),
            EngineLiveNotification::ElicitationsRequired { directory } => {
                self.server.news.question_folders.want(directory)
            }
            EngineLiveNotification::FolderReady { directory } => {
                self.server.news.folders_opened.insert(directory);
            }
            // Its page looks again with the next poll that shows it.
            EngineLiveNotification::FolderChanged { event, directory, file } => {
                self.workspace.service().folder_changed(&FolderChange { event, directory, file });
            }
            EngineLiveNotification::ModelsChanged => self.server.news.models.want(()),
            EngineLiveNotification::ConnectorsChanged => {
                self.connectors_changed();
                // Of a tool that is there now it can be said what the user chose about it.
                self.settle_leftovers();
            }
            EngineLiveNotification::ChatsChanged => self.server.chats_changed(),
            EngineLiveNotification::ChatRenamed { session, name } => self.chat_renamed(session, name),
            EngineLiveNotification::ChatGone { session, is_deleted } => self.chat_gone(session, is_deleted),
        }
    }

    /// Nobody waits for what a view of a connector asked that is not open any more. The engine takes its question back and
    /// does not say so.
    pub(super) fn only_open_views_ask(&mut self, is_open: impl Fn(&McpAppViewId) -> bool) {
        let settled = &self.server.news.settled;
        let asked = self.approvals.view().asked_by_views();
        let left = asked.filter(|(request, view)| !settled.contains(*request) && !is_open(view));
        for request in left.map(|(request, _)| request.clone()).collect::<Vec<_>>() {
            self.server.approval_over(request, None);
        }
        self.tell_desk();
    }

    /// The folders of the chats the windows show.
    pub(super) fn open_folders(&self) -> impl Iterator<Item = CanonicalDirectory> + '_ {
        self.windows.values().filter_map(|state| Some(state.chat.as_ref()?.directory.clone()))
    }

    fn question_asked(&mut self, asked: EngineElicitation) {
        if let ElicitationOwner::Session(session) = &asked.prompt.owner {
            self.place(session);
            self.chat_has_begun(session);
        }
        if let Ok(directory) = asked.directory {
            self.server.news.questions.insert(asked.prompt.id.clone(), directory);
        }
        let ElicitationPrompt { id, owner, title, .. } = &asked.prompt;
        let is_new = asked.is_of_connector && !self.conversation.snapshot().elicitations.contains_key(id);
        if let (true, ElicitationOwner::Session(session)) = (is_new, owner) {
            self.chat_waits(session, ChatWaits::Answer(title.clone()), id.as_str());
        }
        self.elicitation_asked(asked.prompt);
    }

    /// Nobody waits for the answer to `id` any more. The engine does not say why.
    fn question_over(&mut self, id: ElicitationRequestId) {
        self.server.news.questions.remove(&id);
        self.server.news.questions_over.insert(id.clone());
        self.elicitation_settled(id, ElicitationResolution::Cancelled { message: None });
    }

    /// The stream broke or came back: events may be missing, so the history of every session that
    /// now waits for it is read, also of one whose earlier read is still under way.
    fn stream_changed(&mut self, change: SessionCommand) {
        let waiting = self.stream_moved(change);
        self.server.news.histories.want_each(waiting);
    }

    /// Lets go of the history of `session`, which is due, when nobody is to see it: its chat was removed or put away, and no
    /// window shows it since. Returns whether that is so. Two things of it still count: a card that waits there and may be
    /// settled by now, and whether its turn goes on, which keeps the engine, for as long as the stream has not said it.
    fn lets_go_of(&mut self, engine: &LazyEngine, session: &SessionId, known: &[ApprovalRequestId]) -> bool {
        let snapshot = self.conversation.snapshot();
        let chat = snapshot.chat_of(session);
        let shows_it = |window| self.chat_session(window).is_some_and(|shown| &shown == chat || &shown == session);
        if !known.is_empty() || !snapshot.is_gone(chat) || self.windows.ids().into_iter().any(shows_it) {
            return false;
        }
        let timeline = snapshot.timeline(session);
        // While the stream was not broken it says the end by itself.
        let may_be_unheard = timeline.is_none_or(SessionTimeline::awaiting_snapshot);
        match timeline.and_then(SessionTimeline::is_heard_running) {
            None if may_be_unheard && engine.running_turns().contains(session) => return false,
            Some(false) => self.server.follow_turn(session, TurnChange::Ended(self.server.generation)),
            _ => {}
        }
        self.server.news.histories.ended(session);
        self.server.news.unshown.remove(session);
        true
    }

    /// Hands the reads that are due to the engine lane, one per session at a time. A lane that is
    /// full is asked again on the next poll.
    fn submit_engine_reads(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.generation;
        self.server.news.reads_again(self.kernel.clock.monotonic());
        while let Some(session) = self.server.news.histories.take() {
            // One that is asked while the engine is read may not be in what it says.
            let known = self.approvals.view().asked_by_engine(Some(&session));
            if self.lets_go_of(engine, &session, &known) {
                continue;
            }
            let (engine, asked) = (Arc::clone(engine), session.clone());
            let unread = session.clone();
            let read = move || -> Settle<ServerScope> {
                let read = engine.read_session(&asked, generation).map(Box::new);
                Box::new(move |own, standing, effects| {
                    // Nobody else would ask again for what waits for the user there.
                    let waits = read.as_ref().map(|read| &read.approvals);
                    own.news.histories.ended_with(&asked, !matches!(waits, Some(Err(unread)) if unread.may_pass()));
                    let read = read.filter(|_| standing.is_current());
                    effects.look_again(EngineEffect::SessionRead { session: asked, known, read });
                    None
                })
            };
            let read = Job::on(LaneName::Engine, read).lost_untold().if_lost(move |own, _, effects| {
                own.news.histories.ended(&unread);
                effects.look_again(EngineEffect::SessionRead { session: unread, known: Vec::new(), read: None });
            });
            if self.submit(read).is_err() {
                self.server.news.histories.lost(session);
                return;
            }
        }
        if self.server.runs(generation)
            && !(self.submit_question_reads(engine)
                && self.submit_session_lines(engine)
                && self.submit_chat_list(engine))
        {
            return;
        }
        if self.server.news.models.take().is_some() {
            let engine = Arc::clone(engine);
            let read = move || -> Settle<ServerScope> {
                engine.refresh_registration(generation);
                Box::new(|own, _, effects| {
                    own.news.models.ended(&());
                    effects.raise(EngineEffect::Registered);
                    None
                })
            };
            let read = Job::on(LaneName::Engine, read).if_lost(|own, _, _| own.news.models.ended(&()));
            if self.submit(read).is_err() {
                self.server.news.models.lost(());
            }
        }
    }

    /// Hands the reads of waiting questions that are due to the engine lane; `false` once it is full.
    fn submit_question_reads(&mut self, engine: &Arc<LazyEngine>) -> bool {
        let generation = self.server.generation;
        while let Some(directory) = self.server.news.question_folders.take() {
            let in_folder =
                |(id, folder): (&ElicitationRequestId, &CanonicalDirectory)| (*folder == directory).then(|| id.clone());
            // One that is asked while the engine is read may not be in what it says.
            let known: Vec<_> = self.server.news.questions.iter().filter_map(in_folder).collect();
            let (engine, asked, unasked) = (Arc::clone(engine), directory.clone(), directory.clone());
            let read = move || -> Settle<ServerScope> {
                let waiting = engine.elicitations(&asked, generation);
                Box::new(move |own, _, effects| {
                    let is_unsaid = matches!(waiting, Some(Err(unread)) if unread.may_pass());
                    own.news.question_folders.ended_with(&asked, !is_unsaid);
                    // Without an answer they stay as they are until its stream comes back.
                    if let Some(Ok(waiting)) = waiting {
                        effects.raise(EngineEffect::QuestionsRead { known, waiting });
                    }
                    None
                })
            };
            let read = Job::on(LaneName::Engine, read).if_lost(move |own, _, _| {
                own.news.question_folders.ended(&unasked);
            });
            if self.submit(read).is_err() {
                self.server.news.question_folders.lost(directory);
                return false;
            }
        }
        true
    }

    /// The engine said which questions of one folder wait: those of `known` it does not name are over.
    fn questions_read(&mut self, known: Vec<ElicitationRequestId>, waiting: Vec<EngineElicitation>) {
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

    /// The engine is to say whom `session` works for when nobody here knows, once.
    fn place(&mut self, session: &SessionId) {
        if !self.conversation.snapshot().is_placed(session) && self.server.news.lines_asked.insert(session.clone()) {
            self.server.news.lines.want(Some(session.clone()));
        }
    }

    /// Has the engine say which sessions run and whom those work for that nobody here knows, one read at a time;
    /// `false` when the lane is full.
    fn submit_session_lines(&mut self, engine: &Arc<LazyEngine>) -> bool {
        let due = self.server.news.lines.take_all();
        if due.is_empty() {
            return true;
        }
        let asked: BTreeSet<SessionId> = due.iter().flatten().cloned().collect();
        let (engine, generation) = (Arc::clone(engine), self.server.generation);
        let (heard, unheard) = (due.clone(), due.clone());
        let read = move || -> Settle<ServerScope> {
            let lines = engine.session_lines(&asked, generation).and_then(Result::ok);
            Box::new(move |own, _, effects| {
                own.news.lines_over(&heard, lines.is_some());
                if let Some(lines) = lines {
                    effects.raise(EngineEffect::LinesRead(lines));
                }
                None
            })
        };
        let read = Job::on(LaneName::Engine, read).lost_untold().if_lost(move |own, _, _| {
            own.news.lines_over(&unheard, false);
        });
        if self.submit(read).is_err() {
            due.into_iter().for_each(|one| self.server.news.lines.lost(one));
            return false;
        }
        true
    }

    /// The engine said whom these sessions work for. What one that runs did and waits for is read when it was not
    /// heard of before.
    fn lines_read(&mut self, lines: Vec<SessionLine>) {
        for SessionLine { session, line, runs } in lines {
            let snapshot = self.conversation.snapshot();
            let is_new = snapshot.timeline(&session).is_none() || !snapshot.is_placed(&session);
            line.into_iter().for_each(|helper| self.helper_found(helper));
            if runs && is_new {
                self.server.news.histories.want(session);
            }
        }
    }

    /// Hands the list of the projects and chats to the engine lane when it is due, one read at a time; `false`
    /// when the lane is full.
    fn submit_chat_list(&mut self, engine: &Arc<LazyEngine>) -> bool {
        if self.server.news.chats.take().is_none() {
            return true;
        }
        let (engine, generation) = (Arc::clone(engine), self.server.generation);
        let list = move || -> Settle<ServerScope> {
            let listed = engine.chats(generation);
            Box::new(move |own, standing, effects| {
                own.news.chats.ended(&());
                effects.look_again(EngineEffect::ChatsListed(listed.filter(|_| standing.is_current())));
                None
            })
        };
        let list = Job::on(LaneName::Engine, list).if_lost(|own, _, effects| {
            own.news.chats.ended(&());
            effects.look_again(EngineEffect::ChatsListed(None));
        });
        if self.submit(list).is_err() {
            self.server.news.chats.lost(());
            return false;
        }
        true
    }

    /// The engine listed its projects and chats; `None` when it is gone. Without them the windows say so where
    /// they stand.
    fn chats_listed(&mut self, listed: Option<Result<ChatListing, EngineReadError>>) {
        self.kernel.redraw();
        match listed {
            Some(Ok(listing)) => {
                self.server.news.chats_failed = false;
                self.conversation.chats_heard(listing);
            }
            Some(Err(EngineReadError::Unavailable(_) | EngineReadError::Opening)) | None => self.chats_unlisted(None),
            Some(Err(_)) => {
                let unread = codepuppy_ui::Message::ConversationSessionsUnread;
                self.chats_unlisted(Some(HostError::OperationRefused(unread)));
            }
        }
    }

    /// The projects and chats could not be read, for no engine unless there is another `reason`.
    pub(super) fn chats_unlisted(&mut self, reason: Option<HostError>) {
        self.server.leaves_chats_unread(reason.is_none());
        let failure = reason.unwrap_or_else(|| ControlFailure::EngineOffline.into());
        for window in self.windows.ids() {
            let state = self.windows.get(&window);
            if state.is_some_and(|state| state.parts.conversation().chat_search().is_some()) {
                self.windows.tell(window, failure.clone());
            }
        }
    }

    /// The projects and chats are due. The engine keeps them, so one is started for a window that asks to see
    /// them, off the frame.
    pub(super) fn look_for_chats(&mut self, window: WindowId) -> Result<(), HostError> {
        if self.server.engine.is_none() {
            return Ok(());
        }
        self.server.chats_changed();
        if self.server.is_reachable() {
            return Ok(());
        }
        let owner = LeaseOwner::Window { id: window };
        let started = self.start_engine_for(window, owner, "conversation.chats", Wanted::Chats);
        if started.is_err() {
            self.server.news.chats.forget(&());
        }
        started
    }

    /// A read of `session` ended; `None` when its engine is gone or it says nothing any more. A
    /// history that could not be read leaves the session waiting: the next event of it, also one that
    /// came during the read, the stream coming back, or opening it once more asks again. What was heard
    /// of it by then is asked for [once in a while](EngineNews::reads_again) until it shows.
    fn session_read(&mut self, session: SessionId, known: Vec<ApprovalRequestId>, read: Option<SessionRead>) {
        let is_heard = self.server.news.heard_meanwhile.remove(&session);
        let Some(SessionRead { history, approvals }) = read else {
            return self.history_unread(&session, ControlFailure::EngineOffline.into());
        };
        if is_heard && history.as_ref().is_err_and(|unread| unread.may_pass()) {
            self.server.news.histories.want(session.clone());
        }
        let has_unshown = self.conversation.snapshot().timeline(&session).is_some_and(|chat| chat.buffered() > 0);
        let unshown = &mut self.server.news.unshown;
        if has_unshown && history.as_ref().is_err_and(|unread| unread.is_silence()) {
            unshown.insert(session.clone(), self.kernel.clock.monotonic());
        } else {
            unshown.remove(&session);
        }
        if !matches!(history, Err(EngineReadError::Unavailable(_) | EngineReadError::Opening)) {
            // Whatever it said, another engine would say the same.
            self.server.news.left_open.remove(&session);
        }
        // It is there, and this build could not make a conversation of it.
        let unread = || HostError::OperationRefused(codepuppy_ui::Message::ConversationUnread);
        let merged = match history {
            Ok(snapshot) => {
                let merged = self.history_arrived(session.clone(), snapshot);
                merged.map(Some).map_err(|_| unread())
            }
            Err(EngineReadError::SessionNotFound) => Ok(None),
            Err(EngineReadError::Unavailable(_) | EngineReadError::Opening) => {
                Err(ControlFailure::EngineOffline.into())
            }
            Err(EngineReadError::Refused | EngineReadError::Malformed) => Err(unread()),
        };
        match merged {
            Ok(report) => {
                if report.as_ref().is_some_and(|report| report.needs_another_snapshot) {
                    self.server.news.histories.want(session.clone());
                }
                let is_new = report.is_none() && self.chat_not_found(&session);
                self.chat_answered(&session, is_new || report.is_some());
            }
            Err(failure) => self.history_unread(&session, failure),
        }
        let Ok(approvals) = approvals else { return };
        // Nobody waits any more for those the engine does not name.
        for request in known.into_iter().filter(|request| approvals.iter().all(|asked| &asked.request != request)) {
            self.server.approval_over(request, None);
        }
        for asked in approvals {
            if !self.approvals.has(&asked.request) && !self.server.news.settled.contains(&asked.request) {
                self.look_up_request(asked);
            }
        }
    }

    /// `window` opened `session`: its history is due, and a read that fails is reported there. What
    /// an earlier read was reported with goes.
    pub(super) fn read_for(&mut self, window: WindowId, session: SessionId) {
        let told = self.server.is_awaited_by(window, session);
        self.windows.take_back(window, told);
    }

    /// The engine answered for `session`: its history is here, or there is no such chat, and then the page of
    /// the windows that went there says so. One that was told of a failed read shows no failure any more.
    fn chat_answered(&mut self, session: &SessionId, is_there: bool) {
        for (window, told) in self.server.news.opened.remove(session).unwrap_or_default() {
            self.windows.take_back(window, told);
            self.own::<ShellScope>().chat_is_there(window, session, is_there);
        }
    }

    /// The history of `session` could not be read. A window that opened it and has nothing of it to
    /// show says so once; it can be opened again there, and it is asked for again after the next turn.
    fn history_unread(&mut self, session: &SessionId, failure: HostError) {
        let shown = self.conversation.snapshot().timeline(session).is_some_and(|held| !held.messages().is_empty());
        let Some(opened) = self.server.news.opened.get_mut(session) else { return };
        opened.retain(|window, told| {
            let chat = self.windows.get(window).and_then(|state| state.chat.as_ref());
            if chat.and_then(|chat| chat.session.as_ref()) != Some(session) {
                return false;
            }
            if !shown && told.is_none() {
                self.windows.tell(*window, failure.clone());
                *told = Some(failure.clone());
            }
            true
        });
        if opened.is_empty() {
            self.server.news.opened.remove(session);
        }
        self.kernel.redraw();
    }

    /// Hands what the engine said about approvals to the desk, in order, on the decision lane. The desk takes
    /// nothing while it still has to move on to the current fence.
    pub(super) fn tell_desk(&mut self) {
        while !self.approvals.is_behind() {
            let Some(news) = self.server.news.approvals.pop_front() else { return };
            let work = match &news {
                ApprovalNews::Asked(asked, looked_up) => self.ask_desk(asked, looked_up),
                ApprovalNews::Settled(request, is_allowed) => {
                    let (request, is_allowed) = (request.clone(), *is_allowed);
                    Some(Box::new(move |desk: &mut ApprovalDesk| {
                        desk.settled_by_engine(&request, is_allowed);
                        Ok(())
                    }) as DeskWork)
                }
                ApprovalNews::ComputerStopped => Some(Box::new(|desk: &mut ApprovalDesk| {
                    desk.computer_use().stop();
                    Ok(())
                }) as DeskWork),
            };
            let Some(work) = work else { continue };
            if self.submit_desk_work(work).is_err() {
                self.server.news.approvals.push_front(news);
                return;
            }
        }
    }

    /// The facts of the card of `asked` and its title; `None` for a request no window here can decide.
    fn facts_of(&self, asked: &EngineApproval) -> Option<(ApprovalFacts, String)> {
        let presented = presented_facts(self.conversation.snapshot(), asked)?;
        self.admit_request(asked.fence.engine_generation, &presented.0).ok()?;
        Some(presented)
    }

    /// Has the folders `asked` is about looked at, and the engine say what it calls the project it came from.
    /// Its card comes after that. A request no window here can decide has none.
    fn look_up_request(&mut self, asked: EngineApproval) {
        let Some((facts, _)) = self.facts_of(&asked) else { return };
        let request = asked.request.clone();
        if !self.server.news.looking_up.insert(request.clone()) {
            return;
        }
        self.chat_has_begun(&asked.session);
        let origin = self.approval_origin(&asked.session, facts.workspace_directory.as_ref());
        let of = LookUpOf::origin_or(origin.as_ref(), &asked.session);
        let unseen = LookedUp { target_identity: None, origin: origin.clone(), installs: Vec::new(), package: None };
        let unseen = (Box::new(asked.clone()), unseen);
        let packages = self.extensions.cards_of_installs(self.kernel.locale);
        let (engine, projects) = (self.server.engine.clone(), EngineProjects::new(self.server.engine.clone()));
        let (mut asked, protected) = (Box::new(asked), Arc::clone(self.approvals.protected()));
        let look_at = Arc::clone(self.approvals.look_at());
        let look = move || -> Settle<ServerScope> {
            // The engine first: it has been let go by the time a folder does not answer.
            let origin = origin
                .map(|origin| ApprovalOrigin { engines: projects.name(&origin.directory).ok().flatten(), ..origin });
            // It seldom says where its shell starts: in the project the request came from.
            let cwd = asked.directory.as_ref().ok().or(origin.as_ref().map(|origin| &origin.directory));
            let installs = engine.zip(cwd).map(|(engine, cwd)| engine.destinations(&asked, cwd)).unwrap_or_default();
            let package = packages(&asked, origin.as_ref()).map(Box::new);
            let protected = protected_for_user(protected());
            let opens = folders_to_write(&asked, |path| {
                look_at(path).is_ok_and(|found| protected.opens_alone(found.canonical_dir.as_str(), found.is_there))
            });
            let target_identity =
                opens.and_then(|opens| DirectoryTargets::identify(&opens, &protected, |path| look_at(path)));
            if let Some(targets) = &target_identity {
                // The card names what it opens, also where the engine asks for the whole home.
                asked.resources = targets.card_resources();
            } else if asked.action == EXTERNAL_DIRECTORY_ACTION {
                asked.resources =
                    codepuppy_permissions::directory_fence::canonical_folder_resources(&asked.resources, |path| {
                        look_at(path).ok().map(|found| found.canonical_dir)
                    });
            }
            Box::new(move |own, _, effects| {
                own.news.looking_up.remove(&asked.request);
                let looked_up = LookedUp { target_identity, origin, installs, package };
                effects.raise(EngineEffect::RequestLookedUp(asked, looked_up));
                None
            })
        };
        // The user is asked all the same when nobody could look.
        let look = Job::look(look).lost_untold().if_lost(move |own, _, effects| {
            let (asked, looked_up) = unseen;
            own.news.looking_up.remove(&asked.request);
            effects.raise(EngineEffect::RequestLookedUp(asked, looked_up));
        });
        if self.look_up(of, look).is_err() {
            self.server.news.looking_up.remove(&request);
        }
    }

    /// The desk's part of taking `asked`; `None` for a request that is over, or that no window here can decide
    /// any more.
    fn ask_desk(&self, asked: &EngineApproval, looked_up: &LookedUp) -> Option<DeskWork> {
        let LookedUp { target_identity, origin, installs, package } = looked_up.clone();
        if self.server.news.settled.contains(&asked.request) {
            return None;
        }
        let (facts, title) = self.facts_of(asked)?;
        let facts = ApprovalFacts { target_identity, ..facts };
        let (request, session) = (asked.request.clone(), asked.session.clone());
        let (fence, clock) = (self.fence(), Arc::clone(&self.kernel.clock));
        let account = self.account.signed_in();
        let policy = self.approvals.policy().clone();
        let call = asked.source.as_ref().and_then(ApprovalSource::part);
        let view = asked.viewed_call().and_then(|call| connector_view_of(&asked.session, call));
        let remember = remember_basis(asked);
        let declared_risk = risk_from_metadata(&asked.metadata);
        let card = card_of(self.conversation.snapshot(), asked);
        let whose = self.conversation.whose(card, &facts, &asked.metadata["authority"]);
        let asks = asked.message.clone().unwrap_or_else(|| asked.action.clone());
        Some(Box::new(move |desk| {
            desk.ask(request.clone(), session, facts, title, fence, clock.as_ref())?;
            desk.note(&request, |pending| {
                (pending.origin, pending.remember) = (origin, Some(remember));
                (pending.call, pending.view, pending.whose) = (call, view, whose);
                (pending.installs, pending.declared_risk) = (installs, declared_risk);
                pending.package = package;
                pending.asks = Some(asks);
            });
            desk.look_up_rule(&request, account.as_ref(), &policy);
            Ok(())
        }))
    }

    /// Waits for the reads that follow from what the engine reported so far. Off the frame only.
    pub(super) fn finish_engine_reads(&mut self) {
        let Some(engine) = self.server.engine.clone() else { return };
        loop {
            self.submit_engine_reads(&engine);
            let ended = self.kernel.lanes.engine.finish();
            if !self.absorb_jobs(ended) {
                break;
            }
        }
        self.submit_due_fence();
        self.tell_desk();
    }
}

/// Whether the engine of `generation` waits for what it asked. One that was told to stop is none that runs any more.
pub(super) fn takes_answers(engine: &LazyEngine, generation: EngineGeneration) -> bool {
    engine.running_generation() == Some(generation)
}

/// The card of the very call that asks, where it has one yet.
fn card_of<'a>(session: &'a SessionSnapshot, asked: &EngineApproval) -> Option<&'a ToolDisplaySnapshotV1> {
    let source = asked.source.as_ref()?;
    session.card(&asked.session, &source.message, &source.part()?)
}

/// The facts of an approval card and its title: the tool as the request itself names it or else as its
/// own card in the timeline does, and everything it asks to use. A request may come before its call was
/// reported. A tool nothing vouches for is taken for a plugin's, and what one says of itself is in neither.
fn presented_facts(session: &SessionSnapshot, asked: &EngineApproval) -> Option<(ApprovalFacts, String)> {
    let card = card_of(session, asked);
    let named = asked.tool().or_else(|| card.map(|tool| (tool.origin, tool.canonical_id.clone())));
    let action = match computer_use(asked) {
        Some(class) => ApprovalAction::ComputerUse { class },
        None if installs(asked) => ApprovalAction::PackageInstall,
        None => requested_action(asked),
    };
    let (origin, canonical_tool_id) = match named {
        Some(tool) => tool,
        None => (ToolOrigin::Plugin, unknown_tool(&asked.action)?),
    };
    let facts = ApprovalFacts {
        namespace: (origin == ToolOrigin::Mcp)
            .then(|| canonical_tool_id.as_str().split(':').nth(1).map(str::to_owned))
            .flatten(),
        canonical_tool_id,
        origin,
        action,
        normalized_resources: asked.resources.clone(),
        binding_evidence_digest: asked.binding_digest().and_then(|digest| Sha256Digest::parse_prefixed(digest).ok()),
        workspace_directory: asked.directory.clone().ok(),
        target_identity: None,
    };
    Some((facts, format!("{}: {}", asked.action, asked.resources.join("\n"))))
}

/// What the request itself brings along (`save` and `metadata.policy`) so the permissions domain decides
/// what "always allow" saves.
fn remember_basis(asked: &EngineApproval) -> RememberBasis {
    let policy = asked.has_policy().then(|| PolicyBasis {
        by_policy: asked.asked_by() == Some(AskedBy::Policy),
        canonical: asked.policy_canonical().map(str::to_owned),
        binding_digest: asked.binding_digest().map(str::to_owned),
        directory: asked.policy_directory().map(str::to_owned),
    });
    let access = FolderAccess::stated(&asked.action, &asked.metadata);
    RememberBasis { action: asked.action.clone(), save: asked.save.clone(), policy, access }
}

/// Everything below `folder`, as a request names it.
fn whole(folder: &str) -> String {
    format!("{}/*", folder.trim_end_matches(['/', '\\']))
}

/// What an approval of `asked` opens to write in (`directoryAccess` of
/// `packages/ext/host/shared/directory-write-approval.ts`), when it opens each of it as a whole: the folders its
/// targets name, or what `opens_alone` says is opened as itself, are exactly what it asks to use. `None` for a request
/// to read, and for one that names more or less than it asks for.
fn folders_to_write(asked: &EngineApproval, opens_alone: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if FolderAccess::stated(&asked.action, &asked.metadata) != Some(FolderAccess::Write) {
        return None;
    }
    let (mut opened, mut named): (Vec<String>, BTreeSet<String>) = Default::default();
    for target in asked.metadata.get("directoryAccess")?.get("targets")?.as_array()? {
        let [path, folder] = ["absolute", "directory"].map(|name| target.get(name).and_then(serde_json::Value::as_str));
        let (path, folder) = (path?, folder?);
        let opens = if opens_alone(path) { path } else { folder };
        // The engine names the folder, the extension what is opened.
        let names = [whole(opens), whole(folder)].into_iter().find(|name| asked.resources.contains(name))?;
        named.insert(names);
        if !opened.iter().any(|known| known == opens) {
            opened.push(opens.to_owned());
        }
    }
    let asks: BTreeSet<String> = asked.resources.iter().cloned().collect();
    (!opened.is_empty() && named == asks).then_some(opened)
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

/// The driver of the computer among the connectors of the application.
const COMPUTER_USE: &str = "codepuppy-computer-use";

/// What `asked` does with the computer; `None` when it is not about the driver the application brings. What the user
/// allows that one is for no other server, whatever it is called: a package may bring one of the same name, which takes
/// its place in a project. The gate asks for its tools by their identity, the engine as `codepuppy-computer-use_<tool>`.
fn computer_use(asked: &EngineApproval) -> Option<ComputerUseClass> {
    let ToolAuthority::CodepuppyBundled { binding_id, .. } = asked.authority() else { return None };
    let name = asked.action.strip_prefix("mcp:").unwrap_or(&asked.action);
    let tool = name.strip_prefix(COMPUTER_USE)?.strip_prefix([':', '_'])?;
    (binding_id.strip_prefix("mcp:") == Some(COMPUTER_USE)).then(|| computer_use_class(tool))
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

/// What an engine event says about the turn of its session, with the generation that said it.
#[derive(Clone, Copy)]
pub(super) enum TurnChange {
    Started(EngineGeneration),
    Ended(EngineGeneration),
}

impl TurnChange {
    pub(super) const fn of(event: &LiveEvent) -> Option<Self> {
        match event.event {
            TimelineEvent::ExecutionStarted { .. } => Some(Self::Started(event.generation)),
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted | TimelineEvent::ExecutionCutOff => {
                Some(Self::Ended(event.generation))
            }
            _ => None,
        }
    }
}

/// What tests make of the engine without one that runs.
#[cfg(test)]
impl ServerScope {
    pub(super) const fn set_generation(&mut self, generation: EngineGeneration) {
        self.generation = generation;
    }

    pub(super) fn folder_opened(&mut self, directory: CanonicalDirectory) {
        self.news.folders_opened.insert(directory);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{
        PartId, RiskClassification, ServerConnectionKey, ServerEndpoint, ServerOwner, StagedPromptRef, ToolAuthority,
        ToolLocation,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
    use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT, UNSANDBOXED_AGENT};
    use codepuppy_contracts::ports::ManualClock;
    use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_engine::connection::{ConnectionIdentity, ConnectionSpec, EngineConnections};
    use codepuppy_engine::{
        DirectoryRefusal, EngineConnectionHandle, EngineReadError, ExchangeFailure, ToolRulesError, ToolRulesOf,
    };
    use codepuppy_extensions::builtin::BuiltinPolicy;
    use codepuppy_models::resolve::{CatalogModel, ModelCatalog};
    use codepuppy_permissions::DomainError as Refusal;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, ComputerUseError};
    use codepuppy_permissions::rules::AccountPartition;
    use codepuppy_permissions::tool_inventory::ToolInventory;
    use codepuppy_permissions::tool_policy::{
        EVERYWHERE, ToolPolicyPartition, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState,
    };
    use codepuppy_session::timeline::{
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload, TextPart,
        TimelineEvent,
    };
    use codepuppy_session::tool_display::{
        CallFacts, ReportedToolCall, ToolCallStatus, TrustedAuthorityKind, TrustedBinding,
    };
    use codepuppy_session::{ListedChat, ListedProject, PromptReceipt, QueuedProbe, SendWaits, SentCommand};
    use codepuppy_ui::ChoiceLabel;
    use codepuppy_ui::components::{
        ApprovalDecision, ApprovalDockCard, ApprovalProvenance, ApprovalTarget, Button, ChatStatus, Component,
        ComposerPanel, SendState, StepsNow, Text, TierLook, TurnStep, TurnStepState, TurnSteps,
    };
    use codepuppy_workspace::{DeepLinkRoute, VIEW_RETRY_MS};
    use feature_conversation::ApprovalAnswer;
    use feature_customization::{BuiltinChange, ItemRef, OwnConnectorField};

    use super::*;
    use crate::application::approvals::tests::{SlowRepository, waits_at_a_taken_desk};
    use crate::application::customization::ExtensionsScope;
    use crate::application::input::tests::run_tool;
    use crate::application::kernel::LOOK_UPS;
    use crate::application::receipts::nothing;
    use crate::composition::engine::{
        Aspect, DirectoryOpened, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher,
        EngineRuntimePorts, EngineSite, EngineStart, LazyRegistration, tests::come_up_late,
    };
    use crate::runtime::resource_registry::{DataRootKey, RuntimeWork};
    use crate::runtime::{StartFailure, StopReport, TaskExecutor, TaskSubmitError, ThreadExecutor};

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
        /// It says nothing to the answers it gets.
        is_silent: AtomicBool,
        /// It ends by itself with the next message, or with what it is told to do with a chat, and answers neither.
        is_lost_with_it: AtomicBool,
        /// The prompts it was sent.
        prompts: Mutex<Vec<PromptSubmissionSnapshot>>,
        /// The messages that wait in its queue, whichever of its generations is asked.
        holds: Mutex<BTreeSet<MessageId>>,
        /// The chats it says it does not have when it is asked for a message there.
        lacks: Mutex<BTreeSet<SessionId>>,
        /// Which engine generation each prompt was submitted to.
        submitted_on: Mutex<Vec<(EngineGeneration, PromptSubmissionSnapshot)>>,
        /// Which of its generations was told to do something with a chat.
        controls: Mutex<Vec<(u64, codepuppy_session::EngineControl)>>,
        /// How often it was started.
        starts: Mutex<usize>,
        /// The next one that is told to stop is gone once the other end is.
        stops_until: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        /// The thread that ends it next is at it only after this.
        ends_from: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        /// Instances up to and including this id have a revoked folder still open.
        taken_back_from: AtomicU64,
        /// And these still have a key the user removed.
        key_removed_from: AtomicU64,
        /// Reads the list of the packages, which each instance does as it starts and never again, and what each found.
        packages: Mutex<Option<Box<dyn Fn() -> String + Send>>>,
        found: Mutex<BTreeMap<u64, String>>,
        /// Why the next starts fail, which are not counted.
        refuses: Mutex<VecDeque<StartFailure>>,
        /// The folders opened in its fence by each revision.
        opened: Mutex<Vec<Vec<String>>>,
        /// The chats it keeps, whatever folder it is asked for; `None` while it refuses to say.
        chats: Mutex<Option<Vec<ListedChat>>>,
        /// The questions it says wait, whatever folder it is asked for, and the answers it got.
        waits: Mutex<Vec<EngineElicitation>>,
        told: Mutex<Vec<codepuppy_session::ElicitationReply>>,
        /// What becomes of the next of those answers; the ones after them are taken.
        takes: Mutex<VecDeque<Result<(), ControlFailure>>>,
        /// The session each session works for, which it does not say the next so many times.
        works_for: Mutex<BTreeMap<SessionId, SessionId>>,
        unsaid: AtomicU64,
        /// The subagents it says run now, and the requests it says wait.
        lines: Mutex<Vec<SessionLine>>,
        asks: Mutex<Vec<EngineApproval>>,
        /// The folders it was told somebody looks at, which it does not take while it still opens them.
        viewed: Mutex<Vec<CanonicalDirectory>>,
        is_opening: AtomicBool,
        /// Its connection, with what keeps that open; `None` while it is reached another way.
        connection: Option<(EngineConnections, EngineConnectionHandle)>,
        /// Where its tool-policy documents are persisted on disk (`TOOL_POLICY_FOLDER`).
        tool_policy_dir: Mutex<Option<PathBuf>>,
        /// Which of its generations was told to keep a rule about a tool.
        tool_rules: Mutex<Vec<u64>>,
        /// The connector of [`ISSUES`] runs.
        lists_issues: AtomicBool,
        /// The folders each of its generations was given for its fence as it started, from these rules.
        rules: Mutex<Option<codepuppy_storage::PolicyJsonStores>>,
        given: Mutex<Vec<Vec<String>>>,
        /// Hears that it ended by itself.
        losses: Mutex<Option<Arc<dyn EngineLossWatcher>>>,
        /// What happens while it is told the next answer, or what to do with a chat.
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    /// A connection to an engine that says nothing any more.
    fn nobody_answers() -> (EngineConnections, EngineConnectionHandle) {
        let key = ServerConnectionKey {
            endpoint: ServerEndpoint::new("http://127.0.0.1:1".to_owned()).unwrap(),
            owner: ServerOwner::Managed,
            generation: EngineGeneration::new(1),
        };
        let identity =
            ConnectionIdentity { key, account_epoch: AccountEpoch::new(1), purpose: EnginePurpose::Interactive };
        let connections = EngineConnections::new();
        let handle = connections.open(ConnectionSpec::new(identity, None)).unwrap();
        (connections, handle)
    }

    /// A tool of a connector.
    const ISSUES: &str = "mcp:github:create_issue";

    /// The engine as each of its ports.
    struct Handle(Arc<Engine>);

    fn unanswered<E>() -> MutationFailure<E> {
        MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
    }

    impl TaskExecutor for Handle {
        fn execute(&self, label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError> {
            let from = (label == "runtime-stop").then(|| self.0.ends_from.lock().unwrap().take()).flatten();
            let work = move || {
                from.into_iter().for_each(|from| _ = from.recv());
                work();
            };
            ThreadExecutor.execute(label, Box::new(work))
        }
    }

    impl EngineActivatorPort for Handle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
            *self.0.losses.lock().unwrap() = Some(watcher);
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            if let Some(refused) = self.0.refuses.lock().unwrap().pop_front() {
                return Err(refused);
            }
            let rules = self.0.rules.lock().unwrap().clone();
            let folders = rules.map(|rules| rules.folders_of(&AccountPartition::Anonymous)).unwrap_or_default();
            let folders = folders.iter().map(|folder| folder.as_str().to_owned()).collect();
            self.0.given.lock().unwrap().push(folders);
            *self.0.generation.lock().unwrap() = Some(start.generation);
            let started = {
                let mut starts = self.0.starts.lock().unwrap();
                *starts += 1;
                *starts as u64
            };
            self.0.reads_packages(started);
            let ports = Arc::new(Handle(Arc::clone(&self.0)));
            Ok(EngineRuntimePorts {
                instance: EngineInstanceId(started),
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
            let until = self.0.stops_until.lock().unwrap().take();
            until.into_iter().for_each(|until| _ = until.recv());
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn folder_taken_back(&self) {
            let started = *self.0.starts.lock().unwrap() as u64;
            self.0.taken_back_from.store(started, Ordering::SeqCst);
        }

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            let through = |last: &AtomicU64| instance.0 <= last.load(Ordering::SeqCst);
            match aspect {
                Aspect::Folders => through(&self.0.taken_back_from),
                Aspect::Account => through(&self.0.key_removed_from),
                Aspect::Packages => {
                    let now = self.0.packages.lock().unwrap().as_ref().map(|reads| reads());
                    let found = self.0.found.lock().unwrap().get(&instance.0).cloned();
                    now.zip(found).is_some_and(|(now, found)| now != found)
                }
                Aspect::Projects | Aspect::Files => false,
            }
        }
    }

    impl codepuppy_session::PromptTransportPort for Handle {
        fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
            let generation = self.0.generation.lock().unwrap().unwrap_or(EngineGeneration::new(1));
            self.0.prompts.lock().unwrap().push(submission.clone());
            self.0.submitted_on.lock().unwrap().push((generation, submission.clone()));
            if self.0.is_lost_with_it.load(Ordering::SeqCst) {
                self.0.breaks();
                return PromptAdmission::Rejected { failure: unanswered() };
            }
            PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for Handle {
        fn probe_admitted(&self, _: &SessionId, message: &MessageId) -> ReconcileOutcome {
            self.0.says_of(message)
        }

        fn probe_queued(&self, chat: &SessionId, message: &MessageId) -> QueuedProbe {
            let is_it = |(_, asked): &(u64, EngineControl)| matches!(asked, EngineControl::CancelQueued { item, .. } if item.as_str() == message.as_str());
            if self.0.lacks.lock().unwrap().contains(chat) {
                QueuedProbe::NoChat
            } else if self.0.holds.lock().unwrap().contains(message) {
                QueuedProbe::StillQueued
            } else if self.0.controls.lock().unwrap().iter().any(is_it) {
                QueuedProbe::Absent
            } else {
                QueuedProbe::StillUnknown
            }
        }

        fn in_queue(&self, _: &SessionId) -> Option<Vec<codepuppy_session::WaitsThere>> {
            Some(Vec::new())
        }

        fn probe_command(&self, sent: &PromptSubmissionSnapshot, _: &SentCommand) -> ReconcileOutcome {
            self.0.says_of(&sent.message_id)
        }
    }

    impl EngineControlPort for Handle {
        fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
            self.0.is_told();
            let generation = self.0.generation.lock().unwrap().unwrap().get();
            self.0.controls.lock().unwrap().push((generation, request.clone()));
            if self.0.is_lost_with_it.load(Ordering::SeqCst) {
                self.0.breaks();
                return Err(ControlFailure::Unconfirmed);
            }
            if let EngineControl::CancelQueued { item, .. } = request {
                self.0.holds.lock().unwrap().retain(|message| message.as_str() != item.as_str());
            }
            Ok(())
        }

        fn settle_elicitation(&self, reply: &codepuppy_session::ElicitationReply) -> Result<(), ControlFailure> {
            self.0.told.lock().unwrap().push(reply.clone());
            self.0.takes.lock().unwrap().pop_front().unwrap_or(Ok(()))
        }
    }

    impl ApprovalReplyPort for Handle {
        fn reply_once(&self, request: &ApprovalRequestId, of: &EpochFence) -> Result<(), MutationFailure<Refusal>> {
            self.0.is_told();
            self.0.hears(request, of, true)?;
            if self.0.is_silent.load(Ordering::SeqCst) { Err(unanswered()) } else { Ok(()) }
        }

        fn reply_reject(&self, request: &ApprovalRequestId, of: &EpochFence) -> Result<(), MutationFailure<Refusal>> {
            self.0.hears(request, of, false)
        }
    }

    impl Engine {
        fn reads_packages(&self, instance: u64) {
            if let Some(reads) = &*self.packages.lock().unwrap() {
                self.found.lock().unwrap().insert(instance, reads());
            }
        }

        /// It ends by itself.
        fn breaks(&self) {
            let gone = self.generation.lock().unwrap().unwrap();
            self.losses.lock().unwrap().as_ref().unwrap().engine_lost(gone);
        }

        /// Whether it has `message`, when somebody asks.
        fn says_of(&self, message: &MessageId) -> ReconcileOutcome {
            let has_it = self.holds.lock().unwrap().contains(message);
            if has_it { ReconcileOutcome::Accepted } else { ReconcileOutcome::StillUnknown }
        }

        fn is_told(&self) {
            let meanwhile = self.meanwhile.lock().unwrap().take();
            meanwhile.into_iter().for_each(|happens| happens());
        }

        /// An answer to what another engine asked is refused, as the connection does it.
        fn hears(
            &self,
            request: &ApprovalRequestId,
            of: &EpochFence,
            is_allowed: bool,
        ) -> Result<(), MutationFailure<Refusal>> {
            self.answers.lock().unwrap().push((request.as_str().to_owned(), is_allowed));
            let is_of_it = *self.generation.lock().unwrap() == Some(of.engine_generation);
            is_of_it.then_some(()).ok_or(MutationFailure::definite(Refusal::StaleFence))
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

        fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            Ok(self.0.asks.lock().unwrap().iter().filter(|asked| &asked.session == session).cloned().collect())
        }

        fn session_lines(&self, asked: &BTreeSet<SessionId>) -> Result<Vec<SessionLine>, EngineReadError> {
            let lines = self.0.lines.lock().unwrap();
            Ok(lines.iter().filter(|line| line.runs || asked.contains(&line.session)).cloned().collect())
        }

        fn chats(&self) -> Result<ChatListing, EngineReadError> {
            let chats = self.0.chats.lock().unwrap().clone().ok_or(EngineReadError::Refused)?;
            Ok(ChatListing { chats, ..ChatListing::default() })
        }

        fn elicitations(&self, _: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
            Ok(self.0.waits.lock().unwrap().clone())
        }

        fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
            self.0.viewed.lock().unwrap().push(directory.clone());
            !self.0.is_opening.load(Ordering::SeqCst)
        }

        fn lineage(&self, session: &SessionId, _: &CanonicalDirectory) -> codepuppy_engine::Lineage {
            let is_unsaid = |left: u64| left.checked_sub(1);
            if self.0.unsaid.try_update(Ordering::SeqCst, Ordering::SeqCst, is_unsaid).is_ok() {
                return Err(EngineReadError::Opening);
            }
            let works_for = self.0.works_for.lock().unwrap();
            let line = std::iter::successors(Some(session.clone()), |session| works_for.get(session).cloned());
            Ok(Some(line.collect()))
        }

        fn connection(&self) -> Option<&EngineConnectionHandle> {
            self.0.connection.as_ref().map(|(_, handle)| handle)
        }

        fn open_directories(&self, directories: &[CanonicalDirectory], _: Duration) -> DirectoryOpened {
            let opened = directories.iter().map(|directory| directory.as_str().to_owned()).collect();
            self.0.opened.lock().unwrap().push(opened);
            DirectoryOpened::Opened
        }

        fn tool_inventory(
            &self,
            directory: Option<&CanonicalDirectory>,
            of: ToolRulesOf,
        ) -> Result<ToolInventory, ToolRulesError> {
            let (_, partition, records) = self.tool_records(directory, of)?;
            let about = ToolPolicySelector::Tool { canonical: String::from(ISSUES) };
            let record = records.iter().find(|record| *record.selector() == about);
            let (nobody, digest) =
                (serde_json::json!({ "kind": "not-asserted" }), format!("sha256:{}", "a".repeat(64)));
            let service = serde_json::json!({
                "source": "mcp", "origin": "github", "class": "third-party-mcp", "authority": nobody,
                "bindingDigest": digest, "tools": [{
                    "canonical": ISSUES, "identity": { "source": "mcp", "origin": "github", "name": "create_issue" },
                    "technicalId": "github_create_issue", "authority": nobody, "bindingDigest": digest, "record": record,
                    "effective": { "state": "ask", "reason": { "kind": "default", "class": "third-party-mcp" } },
                    "newlyDiscovered": false,
                }],
            });
            let services: Vec<_> = self.0.lists_issues.load(Ordering::SeqCst).then_some(service).into_iter().collect();
            let inventory = serde_json::json!({
                "version": 1, "partition": partition, "user": { "status": "ok" }, "managed": { "status": "ok" },
                "classRecords": [], "services": services, "invalid": { "count": 0, "entries": [] },
            });
            Ok(serde_json::from_value(inventory).unwrap())
        }

        fn set_tool_rule(
            &self,
            directory: Option<&CanonicalDirectory>,
            of: ToolRulesOf,
            rule: &ToolPolicyRecord,
        ) -> Result<(), ToolRulesError> {
            use codepuppy_contracts::primitives::UtcTimestamp;
            use codepuppy_engine::managed::write_tool_policy;
            use codepuppy_engine::sidecar_wire::{ToolPolicyWriteReply, ToolPolicyWriteRequest};

            self.0.tool_rules.lock().unwrap().extend(self.0.generation.lock().unwrap().map(|told| told.get()));
            let (folder, partition, mut records) = self.tool_records(directory, of)?;
            records.retain(|existing| existing.selector() != rule.selector());
            records.push(rule.clone());
            let reply = write_tool_policy(
                &folder,
                &ToolPolicyWriteRequest::Save { partition, records },
                UtcTimestamp::from_epoch_millis(1_765_000_000_000),
                &crate::composition::PlatformWriteHardening,
            );
            match reply {
                ToolPolicyWriteReply::Written { .. } => Ok(()),
                ToolPolicyWriteReply::Failed { .. } => Err(ToolRulesError::NotWritten),
            }
        }
    }

    impl Handle {
        /// The rules of the tools that are kept for this place, and where.
        fn tool_records(
            &self,
            directory: Option<&CanonicalDirectory>,
            of: ToolRulesOf,
        ) -> Result<(PathBuf, ToolPolicyPartition, Vec<ToolPolicyRecord>), ToolRulesError> {
            use codepuppy_contracts::storage::RawReadOutcome;

            let folder = self.0.tool_policy_dir.lock().unwrap().clone().ok_or(ToolRulesError::Starting)?;
            let workspace = match (of, directory) {
                (ToolRulesOf::Everywhere, _) | (_, None) => EVERYWHERE,
                (ToolRulesOf::Folder, Some(directory)) => directory.as_str(),
            };
            let partition =
                ToolPolicyPartition::new("anonymous", workspace).map_err(|_| ToolRulesError::InvalidRule)?;
            let records = match codepuppy_storage::read_raw(&folder.join(partition.file_name())) {
                Ok(RawReadOutcome::Bytes(bytes)) => serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .and_then(|doc| serde_json::from_value(doc.get("records")?.clone()).ok())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            Ok((folder, partition, records))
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
        application_at(name, engine, None)
    }

    /// The same by the time of `at`, if there is one.
    fn application_at(name: &str, engine: &Arc<Engine>, at: Option<Arc<ManualClock>>) -> DesktopHost {
        application_of(name, engine, at, |composition| composition)
    }

    /// The same of what `with` makes of the composition.
    fn application_of(
        name: &str,
        engine: &Arc<Engine>,
        at: Option<Arc<ManualClock>>,
        with: impl FnOnce(crate::Composition) -> crate::Composition,
    ) -> DesktopHost {
        // What an earlier run of the test kept, like a rule, is not of this one.
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        let folder = std::env::temp_dir().join(format!("cp-engine-events-{started}-{name}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.clone()).unwrap() };
        let composition = with(crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap());
        *engine.tool_policy_dir.lock().unwrap() = Some(
            composition
                .layout
                .path(codepuppy_contracts::layout::LayoutKey::Opencode)
                .join("data/opencode")
                .join(codepuppy_permissions::protected::TOOL_POLICY_FOLDER),
        );
        *engine.rules.lock().unwrap() = Some(composition.policy.clone());
        let mut environment = crate::HostEnvironment::system(|_| None);
        if let Some(clock) = at {
            environment.clock = clock;
        }
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(&folder),
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
        };
        let (clock, ids) = (Arc::clone(&environment.clock), Arc::clone(&environment.ids));
        let diagnostics = Arc::clone(&environment.diagnostics);
        let handle = Arc::new(Handle(Arc::clone(engine)));
        let lazy = Arc::new(LazyEngine::run_by(handle.clone(), handle, site, clock, ids, diagnostics));
        environment.registration = Some(Box::new(LazyRegistration::new(Arc::clone(&lazy), Box::new(Offered))));
        environment.prompts = Some(lazy.clone());
        environment.approvals = Some(lazy.clone());
        environment.engine_generation = EngineGeneration::new(1);
        environment.engine = Some(lazy);
        let config = crate::HostConfig {
            workspace: Some(CanonicalDirectory::new(folder.to_str().unwrap()).unwrap()),
            account: AccountFacts {
                epoch: AccountEpoch::new(1),
                account: None,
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

    // ── what a lane has no place for ────────────────────────────────────────────────────────

    /// A command of the chat in `window` is on its way.
    fn calls(host: &DesktopHost, window: WindowId) -> MessageId {
        host.conversation_action(window, ConversationAction::EditDraft(String::from("/deploy now"))).unwrap();
        let (slot, folder) = (host.draft_key(window).unwrap(), host.chat(window).unwrap().directory);
        host.core.borrow_mut().begin_send(&slot, folder)
    }

    /// Nobody heard what became of a command, and its lane is full as its chat has something new. That may be the last
    /// there is, so the question is asked at the next look, and the command goes out no second time.
    #[test]
    fn a_command_without_an_answer_is_asked_about_once_its_lane_has_a_place_for_that() {
        let (host, engine, window) = chat("lost-command");
        let sent = calls(&host, window);
        let command = SentCommand { name: String::from("deploy"), ..SentCommand::default() };
        let unheard = PromptReceipt { command: Some(command), ..PromptReceipt::unanswered() };
        host.core.borrow_mut().end_send(window, &sent, unheard);
        engine.holds.lock().unwrap().insert(sent);
        let is_unknown = || host.core.borrow().conversation.snapshot().unsettled().count() == 1;
        let held = host.core.borrow_mut().fill_lane(LaneName::Prompt);
        let message_id = MessageId::new("msg_run").unwrap();
        let event = TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None };
        let generation = host.core.borrow().server.generation;
        host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(2), event });
        host.poll_background();
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Prompt);
        assert!(is_unknown(), "nothing was asked, for there was no place");
        host.poll_background();
        host.core.borrow_mut().empty_lane(LaneName::Prompt);
        assert!(!is_unknown(), "its engine was never asked what became of it");
        assert!(engine.prompts.lock().unwrap().is_empty(), "it went out a second time");
    }

    /// The chat of a command goes while the engine is told of so much that no stop finds a place. Nobody can press for it
    /// any more, so the engine is told once there is one, and once only: the command would keep its lane for good.
    #[test]
    fn the_command_of_a_chat_that_is_gone_is_stopped_once_a_stop_finds_a_place() {
        let (host, engine, window) = chat("gone-command");
        let message = calls(&host, window);
        let told = || engine.controls.lock().unwrap().iter().map(|(_, control)| control.clone()).collect::<Vec<_>>();
        let held = host.core.borrow_mut().fill_lane(LaneName::Control);
        host.core.borrow_mut().chat_gone(session("ses_1"), true);
        host.poll_background();
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Control);
        assert_eq!(told(), [], "there was no place");
        for look in ["the first", "the second"] {
            host.poll_background();
            host.core.borrow_mut().empty_lane(LaneName::Control);
            let stop = EngineControl::StopCommand { session: session("ses_1"), message: message.clone() };
            assert_eq!(told(), [stop], "{look} look");
        }
    }

    /// The user takes a message back while the chat calls something, and no stop finds a place just then. They hear that,
    /// and the chat stays as it is: what it calls goes on and can still be stopped. The same press does both later.
    #[test]
    fn a_message_is_taken_back_only_when_what_its_chat_calls_can_be_stopped() {
        let (host, engine, window) = chat("edit-command");
        let message = calls(&host, window);
        let edits = || {
            let first = MessageId::new("msg_1").unwrap();
            host.conversation_action(window, ConversationAction::EditMessage(first))
        };
        let stands = || {
            let core = host.core.borrow();
            let (snapshot, chat) = (core.conversation.snapshot(), session("ses_1"));
            (snapshot.call_in(&chat).map(|call| call.is_stopped), snapshot.moving.contains_key(&chat))
        };
        let held = host.core.borrow_mut().fill_lane(LaneName::Control);
        assert_eq!(edits(), Err(HostError::Busy(TaskSubmitError::QueueFull)));
        assert_eq!(stands(), (Some(false), false));
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Control);
        assert_eq!(edits(), Ok(()));
        assert_eq!(stands(), (Some(true), true));
        host.core.borrow_mut().empty_lane(LaneName::Control);
        let stop = EngineControl::StopCommand { session: session("ses_1"), message };
        assert!(engine.controls.lock().unwrap().iter().any(|(_, control)| *control == stop));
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
                facts: MessageFacts::default(),
                parts: vec![HistoryPart { id: PartId::new("prt_1").unwrap(), payload: text }],
            }],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        }
    }

    /// How a window comes to show a chat.
    type Open = fn(&DesktopHost, WindowId, &str);

    /// What a chat holds could not be read as it was opened. The user goes on there, and after the turn the page shows
    /// that and what was said before.
    #[test]
    fn a_chat_that_could_not_be_read_is_whole_after_the_next_turn() {
        let engine = Arc::<Engine>::default();
        let too_late = EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout));
        engine.histories.lock().unwrap().push_back(Err(too_late));
        let host = application("unread-before", &engine);
        let window = host.open_window(Surface::Conversation).window();
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        let holds = |id: &str| {
            let core = host.core.borrow();
            let timeline = core.conversation.snapshot().timeline(&session("ses_1"));
            timeline.is_some_and(|timeline| timeline.messages().iter().any(|message| message.id.as_str() == id))
        };
        send(&host, &engine, window, "go on");
        let sent = engine.prompts.lock().unwrap()[0].message_id.clone();
        let says = |seq, event| {
            let event = LiveEvent { generation: host.core.borrow().server.generation, seq: EventSeq::new(seq), event };
            let directory = Ok(host.chat(window).unwrap().directory);
            let said = EngineLiveNotification::SessionEvent { session: session("ses_1"), directory, event };
            engine.says.lock().unwrap().push_back(said);
            settle(&host);
        };
        says(2, TimelineEvent::MessageStarted { message_id: sent.clone(), role: MessageRole::User, turn_id: None });
        says(3, TimelineEvent::ExecutionStarted { turn_id: None });
        assert_eq!([holds("msg_1"), holds(sent.as_str())], [false, true]);
        let mut whole = history(4);
        whole.messages.push(HistoryMessage { id: sent.clone(), ..whole.messages[0].clone() });
        engine.histories.lock().unwrap().push_back(Ok(whole));
        says(4, TimelineEvent::ExecutionIdle);
        assert_eq!([holds("msg_1"), holds(sent.as_str())], [true, true]);
        says(5, TimelineEvent::ExecutionStarted { turn_id: None });
        says(6, TimelineEvent::ExecutionIdle);
        assert_eq!(host.job_error(window), None, "it is there, and nobody asks again");
    }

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
                core.conversation.snapshot().timeline(&session(id)).map_or(0, |timeline| timeline.messages().len())
            };
            let misses = |window| host.core.borrow().windows.get(&window).unwrap().misses_chat();
            for (answer, said) in [
                // The page itself says that the chat is gone.
                (Err(EngineReadError::SessionNotFound), None),
                (
                    Err(EngineReadError::Malformed),
                    Some(HostError::OperationRefused(codepuppy_ui::Message::ConversationUnread)),
                ),
                (
                    Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout))),
                    Some(ControlFailure::EngineOffline.into()),
                ),
            ] {
                engine.histories.lock().unwrap().push_back(answer);
                open(&host, window, id);
                settle(&host);
                assert_eq!((shown(), host.job_error(window)), (0, said), "{id}");
                assert_eq!([window, other].map(misses), [true, false], "{id}: until it is there, it is gone");
                assert_eq!(host.job_error(other), None, "{id}: nobody asked for it there");
                assert!(engine.histories.lock().unwrap().is_empty(), "{id}: it was read again");
            }
            // A turn that starts there says nothing of what was said before.
            let generation = host.core.borrow().server.generation();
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

    /// A page that asked for an engine says of the one before that it may still run, whether the system does not say so or
    /// its stop failed or is overdue. Any other start that failed left none behind.
    #[test]
    fn a_page_names_an_engine_before_that_may_still_run_and_no_other_reason_for_it() {
        for (error, message) in [
            (AcquireError::Quarantined, Some(Message::AppEngineUnconfirmed)),
            (AcquireError::StopTimedOut, Some(Message::AppEngineUnconfirmed)),
            (StartFailure::clean("engine-predecessor-running").into(), Some(Message::AppEngineUnconfirmed)),
            (StartFailure::clean("engine-exited").into(), None),
            (AcquireError::TimedOut, None),
            (AcquireError::Invalidated, None),
        ] {
            let said = message.map_or(ControlFailure::EngineOffline.into(), HostError::OperationRefused);
            assert_eq!(not_started(&error), said, "{error:?}");
        }
    }

    /// The system may not say which programs run, and no engine starts beside one that may still write. The user
    /// reads that, and the very control that asked for the engine tries again at once.
    #[test]
    fn a_start_that_cannot_confirm_the_engine_before_has_gone_says_so_and_is_tried_again_by_the_next_press() {
        let refused = || StartFailure::clean("engine-predecessor-running");
        let engine = Arc::<Engine>::default();
        let host = application("predecessor", &engine);
        let window = host.open_window(Surface::Conversation).window();
        let says = || match host.place(window, Place::Notices) {
            Some(Node::Alert { message, .. }) => Some(message),
            _ => None,
        };
        engine.refuses.lock().unwrap().extend([refused(), refused()]);
        host.conversation_action(window, ConversationAction::EditDraft("hello".to_owned())).unwrap();
        for _ in 0..2 {
            press(&host, window, "conversation/send");
            settle(&host);
            assert_eq!(says(), Some(Message::ConversationEngineUnconfirmed.key()));
            assert_eq!(engine.prompts.lock().unwrap().len(), 0);
        }
        press(&host, window, "conversation/send");
        settle(&host);
        assert_eq!((says(), *engine.starts.lock().unwrap()), (None, 1));
        assert_eq!(engine.prompts.lock().unwrap()[0].text, "hello", "the draft was kept");

        // A chat of before is opened by the same press as well.
        let engine = Arc::<Engine>::default();
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let host = application("predecessor-chat", &engine);
        let window = host.open_window(Surface::Conversation).window();
        engine.refuses.lock().unwrap().push_back(refused());
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        assert_eq!(host.job_error(window), Some(HostError::OperationRefused(Message::AppEngineUnconfirmed)));
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        let core = host.core.borrow();
        assert_eq!(core.conversation.snapshot().timeline(&session("ses_1")).unwrap().messages().len(), 1);
    }

    /// A question the application asks for the user begins its chat in the engine with its first message, as any other. The
    /// engine that did not start for it has none of that chat, and whoever goes back there finds what was to be asked.
    #[test]
    fn a_question_no_engine_started_for_is_in_its_chat_when_the_user_comes_back() {
        let engine = Arc::<Engine>::default();
        let host = application("question-back", &engine);
        let window = host.open_window(Surface::Conversation).window();
        engine.refuses.lock().unwrap().push_back(StartFailure::clean("engine-predecessor-running"));
        let open = host.chat(window).unwrap();
        let question = host.core.borrow_mut().press_to_ask((String::from("why is that"), Vec::new()));
        host.core.borrow_mut().ask_assistant(window, question, Ok((open.workspace, open.directory)));
        settle(&host);
        let asked = host.chat(window).unwrap().session.expect("it has a chat of its own");
        assert_eq!((engine.prompts.lock().unwrap().len(), host.draft(window).as_str()), (0, "why is that"));

        host.conversation_action(window, ConversationAction::NewChat).unwrap();
        assert_eq!(host.draft(window), "");
        engine.histories.lock().unwrap().push_back(Err(EngineReadError::SessionNotFound));
        host.conversation_action(window, ConversationAction::OpenChat(asked)).unwrap();
        settle(&host);
        assert!(host.page(window).unwrap().find(crate::bindings::gone::GONE_KEY).is_none(), "it was not deleted");
        assert_eq!(host.draft(window), "why is that");
    }

    /// What an earlier run left in `folder`: the application was gone once the first message of a chat was written down as
    /// going to an engine and before it went there, and the user had written on behind it. With the chat and the message.
    fn left_before_it_went(folder: CanonicalDirectory) -> (codepuppy_session::UnsentTexts, SessionId, MessageId) {
        use codepuppy_session::{Command, DraftKey, OutgoingStep, SessionService, SignedIn};

        let (mut sessions, ids) = (SessionService::new(), codepuppy_contracts::ports::SequentialIdMint::default());
        let slot = DraftKey { window: WindowId::new(1), workspace: WorkspaceId::new("ws_1").unwrap(), session: None };
        sessions.apply(Command::AccountIs(SignedIn { epoch: AccountEpoch::new(1), account: None })).unwrap();
        sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("the first") }).unwrap();
        let (choice, queue) = ((None, None, true), PromptDelivery::Queue);
        let id = sessions.prepare_outgoing_submission(&slot, choice, folder, queue, &ids, &[]).unwrap();
        let chat = sessions.leave_unsent_outgoing(&id).unwrap();
        let there = DraftKey { session: Some(chat.clone()), ..slot };
        sessions.apply(Command::EditDraft { key: there, text: String::from("and then") }).unwrap();
        let on = Some(EngineGeneration::new(1));
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: on });
        sessions.keep_drafts();
        (sessions.snapshot().unsent.clone(), chat, id)
    }

    /// The chat is in the list of the next run, where the user finds it as they left it. Once the engine says that it has
    /// no such chat, asked for the message or for what was said there, the window is in a new chat with all of it, and no
    /// page says that something was deleted. The engine that has the message leaves the window where it is. Red before:
    /// the chat was in no list, and whoever got there all the same lost what was written.
    #[test]
    fn a_window_on_a_chat_that_never_began_is_in_a_new_chat_with_all_of_it() {
        for (name, is_opened, has_it) in [("opened", true, false), ("asked", false, false), ("there", true, true)] {
            let (engine, left) = (Arc::<Engine>::default(), std::cell::OnceCell::new());
            let host = application_of(&format!("never-began-{name}"), &engine, None, |composition| {
                let store = composition.unsent_texts.clone();
                let folder = store.path().ancestors().nth(2).and_then(Path::to_str).unwrap().to_owned();
                let folder = CanonicalDirectory::new(folder).unwrap();
                let (texts, chat, message) = left_before_it_went(folder.clone());
                let mut kept = codepuppy_storage::Kept::new(store);
                let found = kept.look().unwrap().run();
                let nothing = codepuppy_session::UnsentTexts::default();
                assert_eq!(kept.found(found), [nothing], "{name}: nothing is kept yet");
                assert!(kept.write(texts).unwrap().run(), "{name}");
                left.set((folder, chat, message)).unwrap();
                composition
            });
            let (folder, chat, message) = left.into_inner().unwrap();
            let is_listed = || {
                let chats = host.session_snapshot().chats_in(&folder, "the first");
                chats.iter().any(|entry| entry.session == chat)
            };
            assert!(is_listed(), "{name}");
            if has_it {
                let mut said = history(1);
                said.messages[0].id = message.clone();
                said.messages[0].parts[0].payload = PartPayload::Text(TextPart { text: String::from("the first") });
                engine.holds.lock().unwrap().insert(message);
                engine.histories.lock().unwrap().push_back(Ok(said));
            } else if is_opened {
                engine.histories.lock().unwrap().push_back(Err(EngineReadError::SessionNotFound));
            } else {
                engine.lacks.lock().unwrap().insert(chat.clone());
            }
            let window = host.open_window(Surface::Conversation).window();
            if is_opened {
                host.open_chat_session(window, Some(chat.clone())).unwrap();
                assert_eq!(host.draft(window), "and then", "{name}: it is as the user left it");
            }
            until(&host, name, || is_listed() == has_it);
            settle(&host);

            let shown = host.chat(window).unwrap();
            assert_eq!(
                (shown.session.as_ref(), host.draft(window).as_str()),
                (has_it.then_some(&chat), "and then"),
                "{name}"
            );
            let key = host.core.borrow().draft_key(window).unwrap();
            let sessions = host.session_snapshot();
            let beside: Vec<_> = sessions.set_aside(&key).iter().map(|aside| aside.said.text.clone()).collect();
            assert_eq!(beside, if has_it { vec![] } else { vec![String::from("the first")] }, "{name}");
            assert_eq!(is_listed(), has_it, "{name}");
            assert!(host.page(window).unwrap().find(crate::bindings::gone::GONE_KEY).is_none(), "{name}");
            assert_eq!(host.job_error(window), None, "{name}");
        }
    }

    // ── the tier of a chat ──────────────────────────────────────────────────────────────────

    /// Presses `key` of the page `window` shows, if it can be pressed.
    fn press(host: &DesktopHost, window: WindowId, key: &str) {
        let page = host.page(window).unwrap();
        let pressed = match page.find(key) {
            Some(Node::Component(Component::Button(button))) if button.is_usable() => button.press,
            Some(Node::Component(Component::SendButton(send))) if send.state == SendState::Ready => send.press,
            Some(Node::Component(Component::ComposerPanel(panel))) => panel.toggle,
            _ => None,
        };
        let pressed = pressed.unwrap_or_else(|| panic!("{key} cannot be pressed: {:?}", page.find(key)));
        host.conversation_intent(window, pressed).unwrap();
    }

    /// The control the tier of the chat of `window` stands on.
    fn tiers(host: &DesktopHost, window: WindowId) -> Option<ComposerPanel> {
        host.page(window).unwrap().component::<ComposerPanel>(feature_conversation::TIER_BUTTON).cloned()
    }

    /// Picks `tier` in the selector of the page.
    fn pick(host: &DesktopHost, window: WindowId, tier: PermissionTier) {
        press(host, window, feature_conversation::TIER_BUTTON);
        let index = PermissionTier::ALL.iter().position(|offered| *offered == tier).unwrap();
        let is_open = || tiers(host, window).unwrap().is_open;
        assert_eq!(is_open(), Some(true));
        host.conversation_intent(window, UiIntent::Choose { listbox: feature_conversation::TIERS, index }).unwrap();
        assert_eq!(is_open(), Some(false), "it closes with the choice");
    }

    /// The tier the page of `window` says its next message goes out in.
    fn shown_tier(host: &DesktopHost, window: WindowId) -> Option<PermissionTier> {
        let shown = tiers(host, window)?.trigger.tier?;
        let looks = [TierLook::ReadOnly, TierLook::Ask, TierLook::Auto, TierLook::Unsandboxed];
        looks.iter().position(|look| *look == shown).map(|index| PermissionTier::ALL[index])
    }

    /// Sends `text` from `window` and waits until the engine took it: the agent it names.
    fn send(host: &DesktopHost, engine: &Engine, window: WindowId, text: &str) -> Option<String> {
        host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
        press(host, window, "conversation/send");
        settle(host);
        let prompts = engine.prompts.lock().unwrap();
        let stopped = host.core.borrow().conversation.unsent(&host.draft_key(window).unwrap()).cloned();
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

    /// The sidebar of `window` as its next frame draws it.
    fn sidebar(host: &DesktopHost, window: WindowId) -> codepuppy_ui::ContextualSidebar {
        assert!(matches!(host.present(window, Env::new(false, 1.0), 1280.0), frame::Frame::Open(_)));
        host.presented(window).unwrap().sidebar.drawn
    }

    /// The chats the sidebar of `window` lists, with the press on each.
    fn listed(host: &DesktopHost, window: WindowId) -> Vec<(String, UiIntent)> {
        let name = |label: &ChoiceLabel| match label {
            ChoiceLabel::Text(name) => name.clone(),
            ChoiceLabel::Message(key) => (*key).to_owned(),
        };
        let sidebar = sidebar(host, window);
        let chats = sidebar.rows().into_iter().filter(|row| row.key.starts_with("app/chat/"));
        chats.map(|row| (name(&row.label), row.press)).collect()
    }

    fn names(host: &DesktopHost, window: WindowId) -> Vec<String> {
        listed(host, window).into_iter().map(|(name, _)| name).collect()
    }

    /// Presses what stands in the sidebar as it was drawn last. It is seen before it is pressed: the press comes
    /// with the next frame.
    fn press_beside(host: &DesktopHost, window: WindowId, press: UiIntent) {
        host.poll_background();
        host.sidebar_intent(window, press).unwrap();
    }

    /// Goes to the chat called `name` from the sidebar.
    fn go_back(host: &DesktopHost, window: WindowId, name: &str) {
        let chat = listed(host, window).into_iter().find(|(listed, _)| listed == name);
        press_beside(host, window, chat.unwrap_or_else(|| panic!("no {name}")).1);
        settle(host);
        see(host, window);
    }

    /// The user sees what `window` shows now, before they press anything else there.
    fn see(host: &DesktopHost, window: WindowId) {
        sidebar(host, window);
        host.poll_background();
    }

    /// Starts a chat from the sidebar.
    fn start_another(host: &DesktopHost, window: WindowId) {
        let buttons = sidebar(host, window).buttons;
        let start = buttons.iter().find(|button| button.key == crate::bindings::sidebar::NEW_CHAT_KEY).unwrap();
        press_beside(host, window, start.press);
        see(host, window);
    }

    /// A chat the engine keeps in the folder of `window`.
    fn kept(host: &DesktopHost, window: WindowId, id: &str, title: Option<&str>, updated_ms: u64) -> ListedChat {
        let (session, title) = (session(id), title.map(str::to_owned));
        ListedChat { session, title, updated_ms, directory: host.chat(window).unwrap().directory, project: None }
    }

    /// P0-07, EP-08: the application starts and knows no chat. Its engine keeps those of earlier runs, and is
    /// asked for them again when it did not say which.
    #[test]
    fn the_chats_of_earlier_runs_are_listed_and_go_on_in_the_tier_they_were_left_in() {
        let engine = Arc::<Engine>::default();
        let host = application("kept-chats", &engine);
        let window = host.open_window(Surface::Conversation).window();
        settle(&host);
        assert_eq!(*engine.starts.lock().unwrap(), 0, "nobody asked for one yet");
        let again = |host: &DesktopHost| {
            let sidebar = codepuppy_ui::Node::Sidebar(Box::new(sidebar(host, window)));
            sidebar.component::<codepuppy_ui::components::Button>(crate::bindings::sidebar::RETRY_KEY)?.press
        };
        host.core.borrow_mut().look_for_chats(window).unwrap();
        assert_eq!((listed(&host, window), again(&host)), (Vec::new(), None), "they are being read");
        settle(&host);
        let retry = again(&host).expect("it says that they could not be read");
        assert_eq!(listed(&host, window), Vec::new());

        let kept = |id: &str, title, updated_ms| kept(&host, window, id, title, updated_ms);
        let chats = vec![
            kept("ses_new", Some("昨天的纪要"), 20),
            kept("ses_none", None, 5),
            kept("ses_old", Some("旧预算"), 10),
        ];
        *engine.chats.lock().unwrap() = Some(chats);
        press_beside(&host, window, retry);
        settle(&host);
        let unnamed = codepuppy_ui::Message::ConversationUntitled.key();
        assert_eq!(names(&host, window), ["昨天的纪要", "旧预算", unnamed]);
        assert_eq!(*engine.starts.lock().unwrap(), 1);

        let last_agent = Some(codepuppy_session::LastAgent {
            message_id: MessageId::new("msg_1").unwrap(),
            agent: Some(READONLY_AGENT.to_owned()),
        });
        engine.histories.lock().unwrap().push_back(Ok(HistorySnapshot { last_agent, ..history(1) }));
        go_back(&host, window, "旧预算");
        assert_eq!(host.chat(window).unwrap().session, Some(session("ses_old")));
        assert_eq!(shown_tier(&host, window), Some(PermissionTier::ReadOnly));
        assert_eq!(send(&host, &engine, window, "接着说").as_deref(), Some(READONLY_AGENT));
    }

    /// Whatever started the engine, the chats it keeps are known from then on.
    #[test]
    fn an_engine_that_runs_says_which_chats_it_keeps() {
        let engine = Arc::<Engine>::default();
        let host = application("chats-at-start", &engine);
        let window = host.open_window(Surface::Conversation).window();
        settle(&host);
        *engine.chats.lock().unwrap() = Some(vec![kept(&host, window, "ses_old", Some("旧预算"), 10)]);
        send(&host, &engine, window, "你好");
        settle(&host);
        let known = host.core.borrow().conversation.snapshot().chats_in(&host.chat(window).unwrap().directory, "");
        assert_eq!(known.iter().map(|chat| chat.title.as_deref()).collect::<Vec<_>>(), [Some("你好"), Some("旧预算")]);
    }

    #[test]
    fn a_chat_is_started_found_and_gone_back_to_from_the_sidebar_alone() {
        let engine = Arc::<Engine>::default();
        let host = application("past-chats", &engine);
        *engine.chats.lock().unwrap() = Some(Vec::new());
        let window = host.open_window(Surface::Conversation).window();
        let file = |name: &str| AttachmentRef {
            mime: String::from("text/plain"),
            url: format!("file:///{name}"),
            filename: Some(name.to_owned()),
        };
        // One chat long enough to scroll, and a second one.
        send(&host, &engine, window, "把定价表改成从配置读取");
        let first = host.chat(window).unwrap().session.unwrap();
        let said = |number: usize| HistoryMessage {
            id: MessageId::new(format!("msg_{number:03}")).unwrap(),
            role: if number.is_multiple_of(2) { MessageRole::User } else { MessageRole::Assistant },
            turn_id: None,
            facts: MessageFacts::default(),
            parts: vec![HistoryPart {
                id: PartId::new(format!("prt_{number}")).unwrap(),
                payload: PartPayload::Text(TextPart {
                    text: if number == 0 {
                        String::from("把定价表改成从配置读取")
                    } else {
                        format!("第 {number} 段")
                    },
                }),
            }],
        };
        let messages = (0..100).map(said).collect();
        host.session_history(first.clone(), HistorySnapshot { messages, ..history(5) }).unwrap();
        host.scroll_conversation(window, TimelineScroll::Around(3)).unwrap();
        let anchor = |host: &DesktopHost| {
            let core = host.core.borrow();
            core.conversation_props(window, core.windows.get(&window).unwrap()).anchor
        };
        let scrolled = anchor(&host);
        assert_ne!(scrolled, feature_conversation::TimelineAnchor::FollowTail);
        host.conversation_action(window, ConversationAction::EditDraft(String::from("还有"))).unwrap();
        host.attach_to_draft(window, file("报价.csv"), None).unwrap();

        start_another(&host, window);
        assert_eq!((host.chat(window).unwrap().session, host.draft(window)), (None, String::new()));
        send(&host, &engine, window, "整理会议纪要");
        let second = host.chat(window).unwrap().session.unwrap();
        assert_ne!(first, second);

        assert_eq!(names(&host, window), ["整理会议纪要", "把定价表改成从配置读取"]);
        go_back(&host, window, "把定价表改成从配置读取");

        // As it was left: its messages, where it was scrolled, what was typed and attached.
        assert_eq!(host.chat(window).unwrap().session, Some(first.clone()));
        assert_eq!((anchor(&host), host.draft(window).as_str()), (scrolled, "还有"));
        let core = host.core.borrow();
        let page = core.conversation_props(window, core.windows.get(&window).unwrap());
        assert_eq!(page.attachments.iter().map(|chip| chip.name.as_str()).collect::<Vec<_>>(), ["报价.csv"]);
        assert_eq!((page.total_rows, page.timeline.len()), (100, feature_conversation::VIEWPORT_ROWS));
        drop(core);
        // The engine started neither again for that, and read nothing twice.
        assert_eq!(*engine.starts.lock().unwrap(), 1);
        go_back(&host, window, "整理会议纪要");
        assert_eq!(host.chat(window).unwrap().session, Some(second));
    }

    #[test]
    fn a_press_on_the_list_opens_the_chat_that_was_drawn_there() {
        let engine = Arc::<Engine>::default();
        let host = application("drawn-chats", &engine);
        *engine.chats.lock().unwrap() = Some(Vec::new());
        let (window, other) =
            (host.open_window(Surface::Conversation).window(), host.open_window(Surface::Conversation).window());
        send(&host, &engine, window, "第一个");
        let first = host.chat(window).unwrap().session;
        start_another(&host, window);
        let drawn = listed(&host, window);
        assert_eq!(drawn[0].0, "第一个");
        // Another window starts one meanwhile, which takes the first place.
        send(&host, &engine, other, "第二个");
        assert_eq!(names(&host, other)[0], "第二个");
        host.sidebar_intent(window, drawn[0].1).unwrap();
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
        let folder = folder_beside(&host, "changes");
        let address = |name: &str| format!("file://{folder}/{name}");
        let file = |name: &str| AttachmentRef {
            mime: String::from("text/x-diff"),
            url: address(name),
            filename: Some(name.to_owned()),
        };
        pick(&host, window, PermissionTier::ReadOnly);
        for (turn, (text, name)) in
            [("审阅这份改动", "第一轮.diff"), ("再看修改后的", "第二轮.diff")].into_iter().enumerate()
        {
            shell(r#": > "$1""#, &format!("{folder}/{name}"));
            host.attach_to_draft(window, file(name), None).unwrap();
            assert_eq!(send(&host, &engine, window, text).as_deref(), Some(READONLY_AGENT), "{text}");
            let prompts = engine.prompts.lock().unwrap();
            let sent = &prompts[turn];
            let files = vec![codepuppy_contracts::session::PromptPartSnapshotV1::File {
                mime: String::from("text/x-diff"),
                url: address(name),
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
        let generation = host.core.borrow().server.generation();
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
        host.core.borrow().conversation.snapshot().elicitations.keys().map(ToString::to_string).collect()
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
            is_of_connector: false,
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
            let asked = EngineElicitation {
                prompt: question(id, "global"),
                is_of_connector: false,
                directory: Ok(directory.clone()),
            };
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
        let asked = |id: &str, owner: &str| EngineElicitation {
            prompt: question(id, owner),
            is_of_connector: false,
            directory: Ok(directory.clone()),
        };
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

    /// The engine does not say at once whom the session works for that asks. That is not that it works for nobody: what a
    /// run asks gets on no page and is taken back, and what anybody else asks waits for the user, once the engine says so.
    #[test]
    fn what_a_session_asks_waits_until_the_engine_says_whom_it_works_for() {
        for (asks, card, question_waits, is_taken_back) in
            [("ses_child", vec![], vec![], true), ("ses_else", vec!["per_1"], vec!["frm_1"], false)]
        {
            let engine = Arc::<Engine>::default();
            let host = application(&format!("asks-for-{asks}"), &engine);
            let window = host.open_window(Surface::Conversation).window();
            send(&host, &engine, window, "你好");
            settle(&host);
            let directory = host.chat(window).unwrap().directory;
            engine.works_for.lock().unwrap().insert(session("ses_child"), session("ses_run"));
            let unattended = BTreeMap::from([(session("ses_run"), None)]);
            host.core.borrow().server.engine.as_ref().unwrap().attend_all_but(unattended);

            let asked = EngineElicitation {
                prompt: question("frm_1", asks),
                is_of_connector: false,
                directory: Ok(directory.clone()),
            };
            engine.waits.lock().unwrap().push(asked.clone());
            engine.unsaid.store(1, Ordering::SeqCst);
            engine.says.lock().unwrap().push_back(EngineLiveNotification::ElicitationAsked(asked));
            settle(&host);
            let told = engine.told.lock().unwrap().len();
            assert_eq!(
                (waiting_questions(&host), told),
                (question_waits.iter().map(ToString::to_string).collect(), usize::from(is_taken_back)),
                "{asks}"
            );

            ask_from(&host, &engine, (asks, &directory), "per_1", ("edit", &["a.md"], serde_json::Value::Null), None);
            let Some(EngineLiveNotification::ApprovalAsked(waits)) = engine.says.lock().unwrap().back().cloned() else {
                panic!("the engine asked");
            };
            engine.asks.lock().unwrap().push(waits);
            engine.histories.lock().unwrap().extend([Ok(history(1)), Ok(history(1))]);
            engine.unsaid.store(1, Ordering::SeqCst);
            settle(&host);
            let cards: Vec<_> = host.pending_approvals().iter().map(|card| card.request.to_string()).collect();
            assert_eq!(cards, card, "{asks}");
        }
    }

    /// Events are missing, and the stream goes on: whatever may have been said in them is looked up, not the chats alone.
    #[test]
    fn what_was_said_in_a_gap_is_looked_up() {
        let (host, engine, window) = chat("gap");
        *engine.chats.lock().unwrap() = Some(vec![kept(&host, window, "ses_1", Some("之前"), 10)]);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ChatsChanged);
        settle(&host);
        let directory = host.chat(window).unwrap().directory;
        *engine.waits.lock().unwrap() = vec![EngineElicitation {
            prompt: question("frm_1", "global"),
            is_of_connector: false,
            directory: Ok(directory.clone()),
        }];
        *engine.chats.lock().unwrap() = Some(vec![kept(&host, window, "ses_1", Some("之后"), 20)]);
        engine.lines.lock().unwrap().push(line("ses_child", "ses_1", true));
        engine.histories.lock().unwrap().extend([Ok(history(9)), Ok(history(9))]);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::GapDetected { cursor: None });
        settle(&host);
        let core = host.core.borrow();
        let snapshot = core.conversation.snapshot();
        let title = snapshot.chats_in(&directory, "").first().and_then(|chat| chat.title.clone());
        let status = snapshot.timeline(&session("ses_1")).map(|chat| chat.status().clone());
        assert_eq!(
            (waiting_questions(&host), title.as_deref(), snapshot.helper(&session("ses_child")).is_some(), status),
            (vec![String::from("frm_1")], Some("之后"), true, Some(codepuppy_session::ExecutionStatus::Idle))
        );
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
                account: None,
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
        let missing = format!("{:?}", codepuppy_ui::Message::ElicitationMissing.key());

        host.elicitation_asked(question("frm_1", "global"));
        let is_usable = |key: &str| host.page(window).unwrap().component::<Button>(key).map(Button::is_usable);
        let is_unfilled = || format!("{:?}", host.page(window).unwrap()).contains(&missing);
        assert!(!is_unfilled());
        press(&host, window, ELICITATION_SUBMIT);
        settle(&host);
        assert!(is_unfilled() && told().is_empty(), "a name is required");
        typing("正式");
        assert!(!is_unfilled());
        let flip = UiIntent::Choose { listbox: elicitation_options(1), index: 0 };
        host.conversation_intent(window, flip).unwrap();
        // The engine refuses it: the card says so and can be sent again.
        asker.takes.lock().unwrap().push_back(Err(ControlFailure::Refused));
        press(&host, window, ELICITATION_SUBMIT);
        assert_eq!(is_usable(ELICITATION_CANCEL), Some(false), "it is on its way");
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
        assert!(matches!(host.present(window, Env::new(false, 1.0), 1280.0), frame::Frame::Open(_)));
        host.elicitation_settled(id("frm_5"), ElicitationResolution::Cancelled { message: None });
        host.elicitation_asked(question("frm_6", "global"));
        host.conversation_action(window, ConversationAction::CancelElicitation).unwrap();
        settle(&host);
        assert_eq!(told(), []);
        assert!(matches!(host.present(window, Env::new(false, 1.0), 1280.0), frame::Frame::Open(_)));
        // It is seen before it is pressed: the press comes with the next frame.
        host.poll_background();
        press(&host, window, ELICITATION_CANCEL);
        settle(&host);
        assert_eq!(told().len(), 1);

        // What the assistant asks goes back once every question of it has an answer.
        let ask = |key: &str| {
            let options = serde_json::json!([{ "value": "SQLite", "label": "SQLite" }]);
            serde_json::json!({ "key": key, "description": "Which one?", "type": "string", "options": options, "custom": true })
        };
        let form = serde_json::json!({ "id": "frm_7", "sessionID": "global", "title": "Questions", "fields": [ask("q0"), ask("q1")] });
        host.elicitation_asked(serde_json::from_value(form).unwrap());
        assert!(matches!(host.present(window, Env::new(false, 1.0), 1280.0), frame::Frame::Open(_)));
        host.poll_background();
        let is_complete = || {
            let core = host.core.borrow();
            core.conversation_props(window, core.windows.get(&window).unwrap()).elicitation.unwrap().complete
        };
        for (question, is_answered) in [(0, false), (1, true)] {
            assert!(!is_complete(), "{question}");
            let pick = UiIntent::Choose { listbox: elicitation_options(question), index: 0 };
            host.conversation_intent(window, pick).unwrap();
            assert_eq!(is_complete(), is_answered, "{question}");
        }
    }

    // ── tool cards ──────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_card_of_a_command_or_an_edit_is_folded_until_it_is_turned_over_in_its_window() {
        let (host, engine, window) = chat("tool-cards");
        for (seq, call, tool) in [
            (2, "call_1", "builtin:opencode:shell"),
            (3, "call_2", "builtin:opencode:edit"),
            (4, "call_3", "builtin:opencode:read"),
        ] {
            call_with(&host, seq, call, (tool, ToolOrigin::Builtin), "what it did");
        }
        let turn_over = |call: &str| {
            let card = PartId::new(format!("tool:{call}")).unwrap();
            host.conversation_action(window, ConversationAction::ToggleToolCard(card)).unwrap();
        };
        let open = |window: WindowId| -> Vec<Option<bool>> {
            let core = host.core.borrow();
            let state = core.windows.get(&window).unwrap();
            let cards = core.conversation_props(window, state).timeline;
            let card = |row: feature_conversation::TimelineRowView| match row.item {
                feature_conversation::TimelineItemView::ToolCard(card) => Some(card.expanded),
                _ => None,
            };
            cards.into_iter().filter_map(card).collect()
        };
        assert_eq!(open(window), [Some(false), Some(false), None]);
        turn_over("call_1");
        assert_eq!(open(window), [Some(true), Some(false), None]);
        let other = host.open_window(Surface::Conversation).window();
        host.open_chat_session(other, Some(session("ses_1"))).unwrap();
        assert_eq!(open(other), [Some(false), Some(false), None], "each window turns its own");
        turn_over("call_1");
        turn_over("call_2");
        assert_eq!(open(window), [Some(false), Some(true), None]);
        assert!(engine.answers.lock().unwrap().is_empty());
    }

    // ── what a subagent asks ────────────────────────────────────────────────────────────────

    /// The subagent `helper` that works for `works_for`, as the engine says it.
    fn line(helper: &str, works_for: &str, runs: bool) -> SessionLine {
        let title = Some(format!("task of {helper}"));
        let helper = codepuppy_session::Helper { session: session(helper), works_for: session(works_for), title };
        SessionLine { session: helper.session.clone(), line: vec![helper], runs }
    }

    /// Whose request the card of `window` is; `None` while it shows none.
    fn whose_card(host: &DesktopHost, window: WindowId) -> Option<Option<String>> {
        let page = host.page(window).unwrap();
        page.component::<ApprovalDockCard>(feature_conversation::APPROVAL)?;
        let source = page.component::<ApprovalProvenance>("conversation/approval:source");
        Some(source.map(|source| match &source.label {
            ChoiceLabel::Text(name) => name.clone(),
            ChoiceLabel::Message(key) => (*key).to_owned(),
        }))
    }

    /// The word that a subagent was sent out can be lost with the stream, and so can what it asks. The engine says
    /// both, and the request stands in the chat it works for and is answered from there.
    #[test]
    fn what_a_subagent_asks_finds_its_chat_also_when_nobody_heard_of_the_subagent() {
        let (host, engine, window) = chat("subagent-found");
        let other = host.open_window(Surface::Conversation).window();
        let directory = host.chat(window).unwrap().directory;
        // Third window in another project: must never see cards from `directory`.
        let make_other = "cd \"$(mktemp -d ./cp-subagent-other.XXXXXX)\" && pwd -P";
        let other_dir_str = run_tool("/bin/sh", &["-c", make_other, "sh"], &std::env::temp_dir()).trim_end().to_owned();
        struct CleanupDir(String);
        impl Drop for CleanupDir {
            fn drop(&mut self) {
                run_tool("/bin/rm", &["-rf", &self.0], &std::env::temp_dir());
            }
        }
        let _cleanup = CleanupDir(other_dir_str.clone());
        let elsewhere = host.open_window(Surface::Conversation).window();
        host.workspace_action(elsewhere, feature_workspace::FeatureAction::OpenDirectory { path: other_dir_str })
            .unwrap();
        settle(&host);
        assert_ne!(host.chat(elsewhere).unwrap().directory, directory);

        let asked = |from: &str, request: &str| {
            let about = ("shell", ["cargo test"].as_slice(), serde_json::Value::Null);
            ask_from(&host, &engine, (from, &directory), request, about, None);
            match engine.says.lock().unwrap().pop_back() {
                Some(EngineLiveNotification::ApprovalAsked(asked)) => asked,
                other => panic!("the engine asked: {other:?}"),
            }
        };
        let named = |helper: &str| Some(Some(format!("子会话 · task of {helper}")));
        let in_project = |helper: &str| Some(Some(format!("hello · 子会话 · task of {helper}")));

        // It asks, and only the engine knows whom it works for.
        engine.lines.lock().unwrap().push(line("ses_child", "ses_1", false));
        let of_the_child = asked("ses_child", "per_1");
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(of_the_child));
        settle(&host);
        assert_eq!(
            (whose_card(&host, window), whose_card(&host, other), whose_card(&host, elsewhere)),
            (named("ses_child"), in_project("ses_child"), None)
        );
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!(answered_and_waiting(&host, &engine), (vec![(String::from("per_1"), true)], Vec::new()));

        // One that names no folder is of the project of that chat: "always" is remembered there.
        let of_no_folder = EngineApproval { directory: Err(DirectoryRefusal::Unstated), ..asked("ses_child", "per_2") };
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(of_no_folder));
        settle(&host);
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!(host.job_error(window), None);
        let of_the_chat = asked("ses_1", "per_3");
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(of_the_chat));
        settle(&host);
        let allowed = ["per_1", "per_2", "per_3"].map(|request| (request.to_owned(), true));
        assert_eq!(answered_and_waiting(&host, &engine), (allowed.to_vec(), Vec::new()));

        // It was sent out and asked while the stream was broken.
        let about = ("edit", ["a.md"].as_slice(), serde_json::Value::Null);
        ask_from(&host, &engine, ("ses_late", &directory), "per_4", about, None);
        let Some(EngineLiveNotification::ApprovalAsked(late)) = engine.says.lock().unwrap().pop_back() else {
            panic!("the engine asked");
        };
        engine.asks.lock().unwrap().push(late);
        engine.lines.lock().unwrap().push(line("ses_late", "ses_child", true));
        engine.lines.lock().unwrap()[0].runs = true;
        let history = HistorySnapshot { execution: HistoryExecution::Running { turn_id: None }, ..history(9) };
        engine.histories.lock().unwrap().extend([Ok(history.clone()), Ok(history)]);
        for said in [EngineLiveNotification::Disconnected { cursor: None }, EngineLiveNotification::Connected] {
            engine.says.lock().unwrap().push_back(said);
        }
        settle(&host);
        assert_eq!(
            (whose_card(&host, window), whose_card(&host, other), whose_card(&host, elsewhere)),
            (named("ses_late"), in_project("ses_late"), None)
        );
    }

    /// EB-4: nobody attends the run of an automation, nor what works for one. Neither gets a card, and no chat says
    /// that it is at work.
    #[test]
    fn a_subagent_of_a_run_nobody_attends_is_in_no_chat() {
        let engine = Arc::<Engine>::default();
        let host = application("subagent-of-a-run", &engine);
        let window = host.open_window(Surface::Conversation).window();
        send(&host, &engine, window, "你好");
        settle(&host);
        let directory = host.chat(window).unwrap().directory;
        engine.works_for.lock().unwrap().insert(session("ses_child"), session("ses_run"));
        host.core.borrow().server.engine.as_ref().unwrap().attend_all_but(BTreeMap::from([(session("ses_run"), None)]));
        let line = line("ses_child", "ses_run", true);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::HelperStarted(line.line[0].clone()));
        engine.lines.lock().unwrap().push(line);
        let about = ("edit", ["a.md"].as_slice(), serde_json::Value::Null);
        ask_from(&host, &engine, ("ses_child", &directory), "per_1", about, None);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        settle(&host);
        assert!(host.pending_approvals().is_empty());
        assert_eq!(host.core.borrow().conversation.snapshot().helper(&session("ses_child")), None);
        for run in ["ses_run", "ses_child"] {
            host.open_chat_session(window, Some(session(run))).unwrap();
            settle(&host);
            assert_eq!(whose_card(&host, window), None, "{run}");
        }
    }

    /// The user allows for good while the lane of the desk is still at something else, and the engine that asked is gone
    /// before their turn comes. Nobody waits for that answer: nothing is kept of it, no other engine hears of it and none
    /// is started for it.
    #[test]
    fn an_answer_for_good_that_comes_after_its_engine_is_gone_changes_nothing() {
        const KINDS: [&str; 3] = ["tool", "command", "folder"];
        const NEXT: [&str; 3] = ["no other", "another", "another account"];
        let mut seen = Vec::new();
        for kind in KINDS {
            for next in NEXT {
                let (host, engine, window) = chat(&format!("gone-{kind}-{}", next.replace(' ', "-")));
                let here = host.chat(window).unwrap().directory;
                let asks = |what| ask_from(&host, &engine, ("ses_1", &here), "per_1", what, None);
                match kind {
                    "tool" => {
                        let mut says = gate(ISSUES, "policy");
                        says["policy"]["bindingDigest"] = format!("sha256:{}", "a".repeat(64)).into();
                        asks((ISSUES, &["call:1"], says));
                    }
                    "command" => asks(("shell", &["ls"], serde_json::Value::Null)),
                    _ => {
                        let folder = CanonicalDirectory::new(folder_beside(&host, "written")).unwrap();
                        ask_to_write_from(&host, &engine, ("ses_1", &here), "per_1", &folder);
                    }
                }
                settle(&host);
                let is_busy = host.core.borrow_mut().hold_lane(LaneName::Decision);
                host.run_command(window, Command::ApprovalAllowAlways).unwrap();

                let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
                match next {
                    "another account" => lazy.account_changed(AccountEpoch::new(2)),
                    _ => lazy.end_running(EngineDemand::user("test")),
                }
                if next == "another" {
                    let next = lazy.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
                    lazy.give_back(next);
                    host.poll_background();
                }
                drop(is_busy);
                settle(&host);
                let rules = host.core.borrow().approvals.policy().rules().unwrap();
                seen.push((
                    (kind, next),
                    (engine.tool_rules.lock().unwrap().clone(), answered(&engine), *engine.starts.lock().unwrap()),
                    (waits(&host), rules == Default::default(), host.job_error(window)),
                ));
            }
        }
        let ways = KINDS.into_iter().flat_map(|kind| NEXT.map(|next| (kind, next)));
        let nothing = |(kind, next)| {
            let is_followed = next == "another";
            // Where another engine runs already the window has moved on with it.
            let said = (!is_followed).then_some(HostError::from(ApprovalError::from(Refusal::StaleFence)));
            ((kind, next), (Vec::new(), Vec::new(), 1 + usize::from(is_followed)), (Vec::new(), true, said))
        };
        assert_eq!(seen, ways.map(nothing).collect::<Vec<_>>());
    }

    /// The engine asks to write in a folder beside the one of `window`, and will not say whether it takes the answer.
    fn asks_to_write_beside(host: &DesktopHost, engine: &Engine, window: WindowId) -> CanonicalDirectory {
        let here = host.chat(window).unwrap().directory;
        let folder = CanonicalDirectory::new(folder_beside(host, "written")).unwrap();
        ask_to_write_from(host, engine, ("ses_1", &here), "per_1", &folder);
        settle(host);
        engine.is_silent.store(true, Ordering::SeqCst);
        folder
    }

    /// The user allows a folder for good, and the engine goes before anybody knows whether it took that: it is asked about
    /// again. The next engine is given its folders only once that is settled, whoever asks for it and however soon, so
    /// that none has a folder open which the settings do not list.
    #[test]
    fn the_next_engine_is_given_no_folder_that_was_in_doubt_with_the_last_one() {
        const WAYS: [&str; 3] = ["it is brought back", "it is asked for", "it is asked for during the answer"];
        let next = |lazy: Arc<LazyEngine>, engine: &Engine| {
            engine.breaks();
            std::thread::spawn(move || {
                let next = lazy.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
                lazy.give_back(next);
            });
        };
        let seen = WAYS.map(|way| {
            let (host, engine, window) = chat(&format!("in-doubt-{}", way.replace(' ', "-")));
            asks_to_write_beside(&host, &engine, window);
            let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
            if way == WAYS[2] {
                let (lazy, asked) = (Arc::clone(&lazy), Arc::clone(&engine));
                *engine.meanwhile.lock().unwrap() = Some(Box::new(move || {
                    next(lazy, &asked);
                    // One that does not wait for the desk has them long before that.
                    let since = Instant::now();
                    while asked.given.lock().unwrap().len() < 2 && since.elapsed() < Duration::from_millis(500) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }));
            }
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            if way != WAYS[2] {
                settle(&host);
                let is_allowed = host.core.borrow().approvals.policy().rules().unwrap() != Default::default();
                assert!(is_allowed, "{way}: nobody knows yet that the engine did not take it");
            }
            match way {
                "it is brought back" => engine.breaks(),
                "it is asked for" => next(lazy, &engine),
                _ => {}
            }
            until(&host, way, || engine.given.lock().unwrap().len() == 2);
            settle(&host);
            let rules = host.core.borrow().approvals.policy().rules().unwrap();
            (way, engine.given.lock().unwrap().clone(), rules == Default::default(), waits(&host))
        });
        assert_eq!(seen, WAYS.map(|way| (way, vec![Vec::new(); 2], true, Vec::new())));
    }

    /// The disk does not let go of the rule before the next engine starts: that one has the folder, as the settings say.
    /// Once the rule is gone that engine goes as well, as when the user takes one away, and the one after it has none.
    #[test]
    fn an_engine_that_was_given_what_could_not_be_taken_back_goes_once_that_is() {
        let (host, engine, window) = chat("in-doubt-stuck");
        let folder = asks_to_write_beside(&host, &engine, window);
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        let rules = host.core.borrow().approvals.policy().clone();
        let kept = rules.path(codepuppy_storage::PolicyDocument::CapabilityRules).parent().unwrap().to_path_buf();
        let may = |mode: &str| run_tool("/bin/chmod", &[mode, kept.to_str().unwrap()], &std::env::temp_dir());
        let lists = || rules.rules().unwrap() != Default::default();
        may("500");
        engine.breaks();
        until(&host, "it is brought back", || engine.given.lock().unwrap().len() == 2);
        settle(&host);
        let was_listed = lists();
        may("700");
        // Nothing is asked or answered meanwhile.
        until(&host, "it is tried again", || !lists());
        settle(&host);
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        lazy.give_back(lazy.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap());
        let given = engine.given.lock().unwrap().clone();
        let folders = [vec![], vec![folder.as_str().to_owned()], vec![]];
        assert_eq!((was_listed, lists(), given), (true, false, folders.to_vec()));
    }

    /// An engine runs before its connectors do. What an answer wrote about a tool of one that the engine before did not
    /// take is taken back as soon as the tool is there, and not only when something else is decided.
    #[test]
    fn the_rule_of_a_tool_is_taken_back_once_the_next_engine_has_the_tool() {
        let (host, engine, window) = chat("tool-later");
        let (work, handle) = (CanonicalDirectory::new("/work").unwrap(), Handle(Arc::clone(&engine)));
        let about = ToolPolicySelector::Tool { canonical: String::from(ISSUES) };
        let before = ToolPolicyRecord::new(about, ToolPolicyState::Ask, None).unwrap();
        handle.set_tool_rule(Some(&work), ToolRulesOf::Folder, &before).unwrap();
        let state = || {
            let (_, _, records) = handle.tool_records(Some(&work), ToolRulesOf::Folder).unwrap();
            records.iter().map(ToolPolicyRecord::state).collect::<Vec<_>>()
        };
        engine.lists_issues.store(true, Ordering::SeqCst);
        engine.is_silent.store(true, Ordering::SeqCst);
        let here = host.chat(window).unwrap().directory;
        let mut says = gate(ISSUES, "policy");
        says["policy"]["bindingDigest"] = format!("sha256:{}", "a".repeat(64)).into();
        ask_from(&host, &engine, ("ses_1", &here), "per_1", (ISSUES, &["call:1"], says), None);
        settle(&host);
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        let mut seen = vec![("nobody knows whether it was taken", state())];

        engine.lists_issues.store(false, Ordering::SeqCst);
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        lazy.end_running(EngineDemand::user("test"));
        lazy.give_back(lazy.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap());
        settle(&host);
        seen.push(("its connector does not run yet", state()));

        engine.lists_issues.store(true, Ordering::SeqCst);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ConnectorsChanged);
        settle(&host);
        seen.push(("the tool is there", state()));
        let ought = [
            ("nobody knows whether it was taken", vec![ToolPolicyState::Enabled]),
            ("its connector does not run yet", vec![ToolPolicyState::Enabled]),
            ("the tool is there", vec![ToolPolicyState::Ask]),
        ];
        assert_eq!(seen, ought);
    }

    /// Has the engine do something with the chat of `window`.
    fn control(kind: &str, host: &DesktopHost, window: WindowId) -> EngineControl {
        let (session, directory) = (session("ses_1"), host.chat(window).unwrap().directory);
        let tier = Some(PermissionTier::Ask);
        match kind {
            "compact" => EngineControl::Compact { session, directory, tier },
            "send now" => EngineControl::SendNow(codepuppy_session::SendNow {
                key: host.draft_key(window).unwrap(),
                session,
                directory,
                item: codepuppy_contracts::entities::InboxItemId::new("msg_queued").unwrap(),
                tier,
                is_chosen: true,
                is_kept: false,
            }),
            "rename" => EngineControl::Rename { session, name: String::from("a's own") },
            "delete" => EngineControl::Delete { session },
            "revert" => EngineControl::Revert { session, message: MessageId::new("msg_1").unwrap() },
            "stop" => EngineControl::Interrupt { session, turn: None },
            _ => EngineControl::Unrevert { session },
        }
    }

    /// The user removes a key while another chat is still at work with it. What calls a model here waits for the engine
    /// without that key: a summary does as well as a message, also one that was on its way by then. What only stops or
    /// changes something goes to the engine that runs, at once.
    #[test]
    fn nothing_here_calls_a_model_on_an_engine_that_still_has_a_key_the_user_removed() {
        const WAIT: [&str; 3] = ["compact", "send now", "a message"];
        const DO_NOT: [&str; 5] = ["stop", "revert", "unrevert", "rename", "delete"];
        let told = |engine: &Engine| {
            let controls: Vec<_> = engine.controls.lock().unwrap().iter().map(|(of, _)| *of).collect();
            let prompts: Vec<_> = engine.submitted_on.lock().unwrap().iter().map(|(of, _)| of.get()).collect();
            [controls, prompts].concat()
        };
        let mut seen = Vec::new();
        for kind in WAIT.into_iter().chain(DO_NOT) {
            let (host, engine, window) = chat(&format!("removed-key-{}", kind.replace(' ', "-")));
            let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
            let (other, first) = (session("ses_2"), lazy.running_generation().unwrap());
            assert!(lazy.turn_started_in(&other, first));
            let is_busy = host.core.borrow_mut().hold_lane(LaneName::Prompt);
            if kind == "a message" {
                host.conversation_action(window, ConversationAction::EditDraft(String::from("hello"))).unwrap();
                press(&host, window, "conversation/send");
                until(&host, "it is on its way", || host.core.borrow().kernel.lanes.prompt.pending() > 1);
            } else {
                let control = control(kind, &host, window);
                host.core.borrow_mut().send_control(Some(window), control).unwrap();
            }
            engine.key_removed_from.store(1, Ordering::SeqCst);
            drop(is_busy);
            // Long enough for what does not wait.
            let since = Instant::now();
            while told(&engine).is_empty() && since.elapsed() < Duration::from_millis(300) {
                host.poll_background();
                std::thread::sleep(Duration::from_millis(5));
            }
            let while_at_work = told(&engine);
            lazy.turn_ended_in(&other, first);
            until(&host, kind, || !told(&engine).is_empty());
            settle(&host);
            seen.push((kind, while_at_work, told(&engine)));
        }
        let waits = WAIT.map(|kind| (kind, Vec::new(), vec![2]));
        assert_eq!(seen, waits.into_iter().chain(DO_NOT.map(|kind| (kind, vec![1], vec![1]))).collect::<Vec<_>>());
    }

    /// The generations that were told to do something with a chat, and those that got a message.
    fn told(engine: &Engine) -> (Vec<u64>, Vec<u64>) {
        let controls = engine.controls.lock().unwrap().iter().map(|(of, _)| *of).collect();
        let prompts = engine.submitted_on.lock().unwrap().iter().map(|(of, _)| of.get()).collect();
        (controls, prompts)
    }

    /// Looks as a window does until `is_so`, or for five seconds: whoever waits for the other one waits for a minute.
    fn soon(host: &DesktopHost, is_so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !is_so() && begun.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
            host.poll_background();
        }
    }

    fn sends(host: &DesktopHost, window: WindowId) {
        host.conversation_action(window, ConversationAction::EditDraft(String::from("hello"))).unwrap();
        press(host, window, "conversation/send");
    }

    /// The user has a chat summed up and sends a message, in the same chat or in another one, and saves another key while
    /// both wait for their turn. Both are done with that key, and neither waits for the other to let go of the engine that
    /// has the old one. In one chat they are done in the order of the presses.
    #[test]
    fn a_summary_and_a_message_that_wait_when_the_key_changes_both_go_to_the_next_engine_in_order() {
        const WAYS: [(&str, &str, bool); 3] = [
            ("ses_1", "in one chat, the message last", false),
            ("ses_1", "in one chat, the message first", true),
            ("ses_2", "in two chats", false),
        ];
        let seen = WAYS.map(|(other, way, is_message_first)| {
            let (host, engine, window) = chat(&format!("both-wait-{}", way.replace([' ', ','], "-")));
            let writes = if other == "ses_1" {
                window
            } else {
                let folder = host.chat(window).unwrap().directory;
                chat_in(&host, &folder, other)
            };
            let sent_before = Arc::new(Mutex::new(None));
            let (heard, by_then) = (Arc::clone(&sent_before), Arc::clone(&engine));
            *engine.meanwhile.lock().unwrap() = Some(Box::new(move || {
                *heard.lock().unwrap() = Some(by_then.prompts.lock().unwrap().len());
            }));
            let is_busy = host.core.borrow_mut().hold_lane(LaneName::Prompt);
            let compacts = || {
                let control = control("compact", &host, window);
                host.core.borrow_mut().send_control(Some(window), control).unwrap();
            };
            let waits = || host.core.borrow().kernel.lanes.prompt.pending();
            if is_message_first {
                sends(&host, writes);
                until(&host, "it is on its way", || waits() == 2);
                compacts();
            } else {
                compacts();
                until(&host, "it is on its way", || waits() == 2);
                sends(&host, writes);
            }
            // Long enough for a message that does not wait for anything.
            let since = Instant::now();
            while waits() < 3 && since.elapsed() < Duration::from_millis(500) {
                host.poll_background();
            }
            engine.key_removed_from.store(1, Ordering::SeqCst);
            drop(is_busy);
            soon(&host, || told(&engine) == (vec![2], vec![2]));
            let order = sent_before.lock().unwrap().filter(|_| other == "ses_1");
            (way, told(&engine), order)
        });
        let both = || (vec![2], vec![2]);
        assert_eq!(seen, [(WAYS[0].1, both(), Some(0)), (WAYS[1].1, both(), Some(1)), (WAYS[2].1, both(), None)]);
    }

    /// A clock that goes on only as the test says.
    fn standing_clock() -> Arc<ManualClock> {
        Arc::new(ManualClock::starting_at(codepuppy_platform::SystemClock::new().now_utc()))
    }

    /// The chat of `name` with a connector of the user's own that is on, or not, which its engine has as it is now.
    fn chat_with_package(name: &str, is_on: bool) -> (DesktopHost, Arc<Engine>, WindowId, ItemRef) {
        chat_with_package_at(name, is_on, None)
    }

    /// The same by the time of `clock`, if there is one.
    fn chat_with_package_at(
        name: &str,
        is_on: bool,
        clock: Option<Arc<ManualClock>>,
    ) -> (DesktopHost, Arc<Engine>, WindowId, ItemRef) {
        with_package(chat_at(name, clock), is_on)
    }

    /// The same of a chat that is there.
    fn with_package(
        (host, engine, window): (DesktopHost, Arc<Engine>, WindowId),
        is_on: bool,
    ) -> (DesktopHost, Arc<Engine>, WindowId, ItemRef) {
        press_extensions(&host, window, "a connector", None);
        settle(&host);
        let (item, list) = {
            let core = host.core.borrow();
            let key = core.extensions.view().packages[0].package.key.clone();
            (ItemRef { id: key.id, scope: key.scope }, core.extensions.runtime_snapshot().path().to_owned())
        };
        let switch = CustomizationAction::ToggleEnabled { item: item.clone(), enabled: is_on };
        host.customization_action(window, switch).unwrap();
        settle(&host);
        let read = |path: &Path| match codepuppy_storage::read_raw(path).unwrap() {
            RawReadOutcome::Bytes(bytes) => bytes,
            RawReadOutcome::Missing => panic!("nothing is published"),
        };
        *engine.packages.lock().unwrap() = Some(Box::new(move || {
            let list: serde_json::Value = serde_json::from_slice(&read(&list)).unwrap();
            list["packages"].to_string()
        }));
        engine.reads_packages(1);
        (host, engine, window, item)
    }

    /// Presses `what` on the page of the extensions, for `item` where it is about one.
    fn press_extensions(host: &DesktopHost, window: WindowId, what: &str, item: Option<&ItemRef>) {
        let of = || item.unwrap().clone();
        let action = match what {
            "on" => CustomizationAction::ToggleEnabled { item: of(), enabled: true },
            "off" => CustomizationAction::ToggleEnabled { item: of(), enabled: false },
            "removed" => CustomizationAction::Uninstall(of()),
            "saved" => CustomizationAction::SaveOptions(of()),
            "of the engine" => {
                let change = BuiltinChange::Hide { agent: String::from("plan"), is_hidden: true };
                CustomizationAction::ChangeBuiltin(change)
            }
            "a connector" => {
                let mut core = host.core.borrow_mut();
                let mut own = core.own::<ExtensionsScope>();
                let name = if item.is_some() { "docs" } else { "notes" };
                own.type_own_connector(window, OwnConnectorField::Name, name.to_owned());
                own.type_own_connector(window, OwnConnectorField::Command, format!("npx -y @a/{name}"));
                CustomizationAction::AddConnector
            }
            "the catalog" => CustomizationAction::RefreshCatalog,
            _ => unreachable!("{what}"),
        };
        host.customization_action(window, action).unwrap();
    }

    /// Everything lands but what the lane of the ledger has: that is held.
    fn settle_beside_the_ledger(host: &DesktopHost) {
        settle_beside(host, &[LaneName::Host]);
    }

    /// Everything lands but what the lanes have that are `held`.
    fn settle_beside(host: &DesktopHost, held: &[LaneName]) {
        for _ in 0..3 {
            {
                let mut core = host.core.borrow_mut();
                core.finish_waiting_sends();
                for lane in LaneName::all().filter(|lane| !held.contains(lane)) {
                    let ended = core.kernel.lane(lane).finish();
                    core.absorb_jobs(ended);
                }
            }
            host.poll_background();
        }
    }

    /// What the user pressed on the page of the extensions before they sent a message counts for that message: it is written
    /// down behind that, on the same lane, and only then goes to an engine. The one that takes it has what is there then.
    #[test]
    fn a_message_goes_to_an_engine_that_has_what_was_pressed_for_the_extensions_before_it() {
        // What is pressed, whether the package is on before, and the engine that takes the message.
        const WAYS: [(&str, bool, u64); 7] = [
            ("on", false, 2),
            ("off", true, 2),
            ("removed", true, 2),
            ("saved", true, 1),
            ("of the engine", true, 1),
            ("a connector", true, 2),
            ("the catalog", true, 1),
        ];
        let seen = WAYS.map(|(what, is_on, _)| {
            let name = format!("pressed-before-{}", what.replace(' ', "-"));
            let (host, engine, window, item) = chat_with_package(&name, is_on);
            let held = host.core.borrow_mut().hold_lane(LaneName::Host);
            press_extensions(&host, window, what, Some(&item));
            sends(&host, window);
            settle_beside_the_ledger(&host);
            let before = told(&engine).1;
            drop(held);
            settle(&host);
            let taken = told(&engine).1;
            let now = engine.packages.lock().unwrap().as_ref().unwrap()();
            let has_it = taken.iter().all(|taken| engine.found.lock().unwrap()[taken] == now);
            (what, before, taken, has_it)
        });
        assert_eq!(seen, WAYS.map(|(what, _, takes)| (what, vec![], vec![takes], true)));
    }

    /// A key store that gives back what it was given.
    struct Turned;

    impl codepuppy_account::CredentialSealer for Turned {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, codepuppy_account::SealError> {
            Ok(plaintext.iter().map(|byte| !byte).collect())
        }

        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, codepuppy_account::SealError> {
            self.seal(sealed)
        }
    }

    /// The user adds a connector that has a key and sends a message while the key store has yet to answer for that. What
    /// they press since is done, and the message says that it waits. It goes to an engine that has the connector; or, where
    /// the key store has nothing for anybody, they are told and it goes out without.
    #[test]
    fn a_message_waits_for_the_key_of_a_connector_that_was_added_before_it() {
        let seen = [true, false].map(|gives| {
            let engine = Arc::<Engine>::default();
            let host =
                application_of(&format!("pressed-with-a-key-{gives}"), &engine, None, |composition| match gives {
                    true => composition.with_package_sealer(Arc::new(Turned)),
                    false => composition,
                });
            let (host, engine, window, item) = with_package(first_chat(host, engine), true);
            // Where the key store is asked, which a user may take minutes to answer.
            let asked = LaneName::sources();
            let held = asked.map(|lane| host.core.borrow_mut().hold_lane(lane));
            let key = String::from("DOCS_TOKEN=FAKE-docs");
            host.core.borrow_mut().own::<ExtensionsScope>().type_own_connector(window, OwnConnectorField::Secrets, key);
            press_extensions(&host, window, "a connector", Some(&item));
            sends(&host, window);
            press_extensions(&host, window, "of the engine", None);
            settle_beside(&host, &asked);
            let is_done = host.core.borrow().extensions.view().builtin != BuiltinPolicy::default();
            let waits = (told(&engine).1, host.core.borrow().waiting_send(window), is_done);
            drop(held);
            settle(&host);
            let taken = told(&engine).1;
            let now = engine.packages.lock().unwrap().as_ref().unwrap()();
            let has_it = taken.iter().all(|taken| engine.found.lock().unwrap()[taken] == now);
            let is_told = matches!(host.job_error(window), Some(HostError::Customization(_)));
            let packages = host.core.borrow().extensions.view().packages.len();
            (waits, taken.len(), (has_it, packages), is_told)
        });
        let waits = || (vec![], Some(SendWaits::Extensions), true);
        assert_eq!(seen, [(waits(), 1, (true, 2), false), (waits(), 1, (true, 1), true)]);
    }

    /// Something only reads from the engine that runs as the user sends a message, after they switched an extension and that
    /// is on record. The message waits for that read and goes to the next engine. The turn of another chat may take long:
    /// it goes out beside that at once.
    #[test]
    fn a_message_waits_for_a_read_but_for_no_turn_before_an_engine_has_what_was_switched() {
        let seen = [("a read", true), ("a read", false), ("a turn", true)].map(|(holds, is_on)| {
            let name = format!("beside-{}-{is_on}", holds.replace(' ', "-"));
            let (host, engine, window, item) = chat_with_package_at(&name, !is_on, Some(standing_clock()));
            let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
            let (other, first) = (session("ses_2"), lazy.running_generation().unwrap());
            let read = (holds == "a read").then(|| lazy.hold(first).unwrap());
            if read.is_none() {
                assert!(lazy.turn_started_in(&other, first));
            }
            press_extensions(&host, window, if is_on { "on" } else { "off" }, Some(&item));
            until(&host, "it is on record", || host.core.borrow().kernel.lanes.host.pending() == 0);
            sends(&host, window);
            let waits = || host.core.borrow().conversation.is_starting();
            until(&host, "it asks for an engine", || waits() || !told(&engine).1.is_empty());
            let before = told(&engine).1;
            drop(read);
            until(&host, "it goes out", || !told(&engine).1.is_empty());
            lazy.turn_ended_in(&other, first);
            settle(&host);
            (holds, is_on, before, told(&engine).1)
        });
        let ought =
            [("a read", true, vec![], vec![2]), ("a read", false, vec![], vec![2]), ("a turn", true, vec![1], vec![1])];
        assert_eq!(seen, ought);
    }

    /// What holds the engine does not let go of it. The message waits for that once, for a moment, however often it asks
    /// for an engine, and then goes to the one that runs.
    #[test]
    fn a_message_waits_only_for_a_moment_for_what_holds_an_engine() {
        let clock = standing_clock();
        let (host, engine, window, item) = chat_with_package_at("held-for-good", true, Some(Arc::clone(&clock)));
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        let task = lazy.hold(lazy.running_generation().unwrap()).unwrap();
        press_extensions(&host, window, "off", Some(&item));
        until(&host, "it is on record", || host.core.borrow().kernel.lanes.host.pending() == 0);
        sends(&host, window);
        until(&host, "it asks for an engine", || host.core.borrow().conversation.is_starting());
        clock.advance_millis(2_999);
        (0..3).for_each(|_| _ = host.poll_background());
        assert_eq!((told(&engine).1, host.core.borrow().conversation.is_starting()), (vec![], true));
        clock.advance_millis(1);
        until(&host, "it goes out", || !told(&engine).1.is_empty());
        assert_eq!(told(&engine).1, [1]);
        drop(task);
    }

    /// Two chats send while something holds the engine, one a moment after the other. Each waits for that from its own press
    /// on, also when the other one is taken back meanwhile.
    #[test]
    fn a_message_waits_no_longer_for_what_holds_an_engine_when_another_chat_waited_before_it() {
        let clock = standing_clock();
        let (host, engine, window, item) = chat_with_package_at("held-beside", true, Some(Arc::clone(&clock)));
        let other = chat_in(&host, &host.chat(window).unwrap().directory, "ses_2");
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        let task = lazy.hold(lazy.running_generation().unwrap()).unwrap();
        press_extensions(&host, window, "off", Some(&item));
        until(&host, "it is on record", || host.core.borrow().kernel.lanes.host.pending() == 0);
        sends(&host, window);
        until(&host, "it asks for an engine", || host.core.borrow().conversation.is_starting());
        clock.advance_millis(100);
        sends(&host, other);
        let looks = || (0..3).for_each(|_| _ = host.poll_background());
        looks();
        clock.advance_millis(2_800);
        assert!(host.core.borrow_mut().take_back_sends(|chat| chat.window == window));
        until(&host, "the other one asks for it now", || host.core.borrow().conversation.is_starting());
        clock.advance_millis(199);
        looks();
        assert_eq!((told(&engine).1, host.core.borrow().conversation.is_starting()), (vec![], true));
        clock.advance_millis(1);
        soon(&host, || !told(&engine).1.is_empty());
        let sent: Vec<_> =
            engine.submitted_on.lock().unwrap().iter().map(|(_, sent)| sent.session_id.clone()).collect();
        assert_eq!((told(&engine).1, sent), (vec![1], vec![Some(session("ses_2"))]));
        drop(task);
    }

    /// Nobody hears how the change ended the user pressed before they sent a message. The message does not wait for it on
    /// and on: it goes out all the same.
    #[test]
    fn a_message_goes_out_though_what_was_pressed_for_the_extensions_before_it_is_lost() {
        let seen = ["off", "of the engine"].map(|what| {
            let (host, engine, window, item) = chat_with_package(&format!("lost-{}", what.replace(' ', "-")), true);
            let (goes_on, held) = std::sync::mpsc::channel::<()>();
            // The worker of a lane takes what waits behind it along as it ends.
            let breaks = Job::on(LaneName::Host, move || -> Settle<ExtensionsScope> {
                held.recv().ok();
                panic!("the worker ends")
            });
            host.core.borrow_mut().queue(breaks.within(&[])).unwrap();
            press_extensions(&host, window, what, Some(&item));
            sends(&host, window);
            settle_beside_the_ledger(&host);
            let before = told(&engine).1;
            drop(goes_on);
            settle(&host);
            (what, before, told(&engine).1, host.draft(window))
        });
        assert_eq!(seen, ["off", "of the engine"].map(|what| (what, vec![], vec![1], String::new())));
    }

    /// Getting a folder ready takes a while, and another key is saved meanwhile. Whatever calls a model then goes to an
    /// engine that has it. One that still works for another chat goes on with that, and nothing begins on it.
    #[test]
    fn a_key_that_is_saved_while_the_folder_is_made_ready_is_the_one_the_model_is_called_with() {
        const KINDS: [&str; 3] = ["compact", "send now", "a message"];
        let ways = || KINDS.into_iter().flat_map(|kind| [false, true].map(|is_at_work| (kind, is_at_work)));
        let seen = ways().map(|(kind, is_at_work)| {
            let (host, engine, window) = chat(&format!("key-meanwhile-{}-{is_at_work}", kind.replace(' ', "-")));
            let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
            let (other, first) = (session("ses_2"), lazy.running_generation().unwrap());
            if is_at_work {
                assert!(lazy.turn_started_in(&other, first));
            }
            let (saves, is_saved) = (Arc::clone(&engine), AtomicBool::new(false));
            lazy.prepare_folders_with(move |_| {
                if !is_saved.swap(true, Ordering::SeqCst) {
                    saves.key_removed_from.store(1, Ordering::SeqCst);
                }
            });
            if kind == "a message" {
                sends(&host, window);
            } else {
                let control = control(kind, &host, window);
                host.core.borrow_mut().send_control(Some(window), control).unwrap();
            }
            let all = |engine: &Engine| [told(engine).0, told(engine).1].concat();
            let since = Instant::now();
            while all(&engine).is_empty() && since.elapsed() < Duration::from_millis(500) {
                host.poll_background();
                std::thread::sleep(Duration::from_millis(5));
            }
            let while_at_work = (is_at_work, all(&engine), lazy.running_generation() == Some(first));
            lazy.turn_ended_in(&other, first);
            soon(&host, || !all(&engine).is_empty());
            settle(&host);
            (kind, while_at_work, all(&engine))
        });
        let ought = |(kind, is_at_work): (&'static str, bool)| {
            let begun = if is_at_work { Vec::new() } else { vec![2] };
            (kind, (is_at_work, begun, is_at_work), vec![2])
        };
        assert_eq!(seen.collect::<Vec<_>>(), ways().map(ought).collect::<Vec<_>>());
    }

    /// The engine is lost with the request that reached it. Nobody knows what became of that, so it is not made again by
    /// itself: not on the engine that is brought back, and not by what waits for one that takes nothing new.
    #[test]
    fn what_reached_an_engine_that_was_lost_with_it_goes_out_once() {
        let kinds = ["compact", "send now", "a message"];
        let seen = kinds.map(|kind| {
            let (host, engine, window) = chat(&format!("lost-with-it-{}", kind.replace(' ', "-")));
            engine.is_lost_with_it.store(true, Ordering::SeqCst);
            if kind == "a message" {
                sends(&host, window);
            } else {
                let control = control(kind, &host, window);
                host.core.borrow_mut().send_control(Some(window), control).unwrap();
            }
            until(&host, "another one runs", || engine.given.lock().unwrap().len() == 2);
            engine.is_lost_with_it.store(false, Ordering::SeqCst);
            settle(&host);
            let (controls, prompts) = told(&engine);
            (kind, [controls, prompts].concat())
        });
        assert_eq!(seen, kinds.map(|kind| (kind, vec![1])));
    }

    /// The engine is lost while a message still waits for its turn. It never went out, and it does not by itself: the user
    /// says so in its chat.
    #[test]
    fn a_message_that_waits_as_the_engine_is_lost_goes_out_when_the_user_says_so() {
        let (host, engine, window) = chat("lost-in-the-queue");
        let is_busy = host.core.borrow_mut().hold_lane(LaneName::Prompt);
        sends(&host, window);
        until(&host, "it is on its way", || host.core.borrow().kernel.lanes.prompt.pending() == 2);
        engine.breaks();
        until(&host, "another one runs", || engine.given.lock().unwrap().len() == 2);
        drop(is_busy);
        settle(&host);
        assert_eq!(told(&engine), (Vec::new(), Vec::new()));
    }

    /// The engine is gone, which the page says, and the next one is started for a message that is sent then. That is lost
    /// before the message has its turn. None is started for it on and on: the user has it again, and is told.
    #[test]
    fn a_message_comes_back_when_the_engine_that_was_started_for_it_is_lost() {
        let (host, engine, window) = chat("lost-before-and-after");
        let of_the_next = HistorySnapshot { generation: EngineGeneration::new(2), ..history(1) };
        engine.histories.lock().unwrap().push_back(Ok(of_the_next));
        engine.breaks();
        {
            let mut core = host.core.borrow_mut();
            core.stream_changed(SessionCommand::StreamDisconnected);
            core.follow_waiting_sends();
        }
        let is_busy = host.core.borrow_mut().hold_lane(LaneName::Prompt);
        sends(&host, window);
        // The one that is gone says nothing any more.
        until(&host, "the next one starts", || engine.given.lock().unwrap().len() == 2);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        let is_on_its_way = || host.core.borrow().kernel.lanes.prompt.pending() == 2;
        until(&host, "it is on its way to the next one", is_on_its_way);
        assert_eq!(engine.given.lock().unwrap().len(), 2);
        engine.breaks();
        until(&host, "that is lost too", || engine.given.lock().unwrap().len() == 3);
        drop(is_busy);
        settle(&host);
        assert_eq!((told(&engine), host.draft(window)), ((Vec::new(), Vec::new()), String::from("hello")));
    }

    /// The next engine talks as soon as it is up, which is before anybody can hold it. What its chats hold is read of it
    /// for that all the same, so the message that waits for that goes out.
    #[test]
    fn a_message_goes_to_an_engine_that_talked_before_anybody_could_hold_it() {
        let (host, engine, window) = chat("talks-early");
        let of_the_next = HistorySnapshot { generation: EngineGeneration::new(2), ..history(1) };
        engine.histories.lock().unwrap().push_back(Ok(of_the_next));
        let (is_up, goes_on) = come_up_late(host.core.borrow().server.engine().unwrap());
        engine.breaks();
        {
            let mut core = host.core.borrow_mut();
            core.stream_changed(SessionCommand::StreamDisconnected);
            core.follow_waiting_sends();
        }
        sends(&host, window);
        until(&host, "the next one is up", || is_up.try_recv().is_ok());
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        host.poll_background();
        until(&host, "what it said is followed", || host.core.borrow().kernel.lanes.engine.pending() == 0);
        drop(goes_on);
        until(&host, "it goes to the next one", || told(&engine) == (Vec::new(), vec![2]));
    }

    /// The next engine runs and does not say what a chat holds, for the read takes too long. The message that waited for
    /// that goes out without it. As soon as the engine is heard anew it is asked again.
    #[test]
    fn a_message_goes_to_an_engine_that_does_not_say_what_the_chat_holds() {
        let (host, engine, window) = chat("does-not-say");
        engine.breaks();
        {
            let mut core = host.core.borrow_mut();
            core.stream_changed(SessionCommand::StreamDisconnected);
            core.follow_waiting_sends();
        }
        let too_late = EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout));
        let of_the_next = HistorySnapshot { generation: EngineGeneration::new(2), ..history(1) };
        engine.histories.lock().unwrap().extend([Err(too_late), Ok(of_the_next)]);
        sends(&host, window);
        until(&host, "the next one starts", || engine.given.lock().unwrap().len() == 2);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        until(&host, "it goes to the next one", || told(&engine) == (Vec::new(), vec![2]));
        assert_eq!(engine.histories.lock().unwrap().len(), 1, "it was asked once");
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        until(&host, "it is asked again", || engine.histories.lock().unwrap().is_empty());
        settle(&host);
        assert_eq!(told(&engine), (Vec::new(), vec![2]));
    }

    /// The next engine does not say in time what a chat holds, so the message that waited for that goes out without it. Its
    /// turn is over while the engine is asked once more, which has no answer in time either. What came of the message shows
    /// with the history alone, and nothing else is heard of the chat: it is read again.
    #[test]
    fn what_the_next_engine_answered_shows_although_a_read_failed_that_the_turn_was_over_before() {
        let (host, engine, window) = chat("over-before-the-read");
        engine.breaks();
        {
            let mut core = host.core.borrow_mut();
            core.stream_changed(SessionCommand::StreamDisconnected);
            core.follow_waiting_sends();
        }
        let too_late = || Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout)));
        engine.histories.lock().unwrap().push_back(too_late());
        sends(&host, window);
        until(&host, "the next one starts", || engine.given.lock().unwrap().len() == 2);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        until(&host, "it goes to the next one", || told(&engine) == (Vec::new(), vec![2]));
        settle(&host);
        let sent = engine.prompts.lock().unwrap()[0].message_id.clone();

        let is_read = host.core.borrow_mut().hold_lane(LaneName::Engine);
        let says = |seq, event| {
            let event = LiveEvent { generation: EngineGeneration::new(2), seq: EventSeq::new(seq), event };
            let directory = Ok(host.chat(window).unwrap().directory);
            let said = EngineLiveNotification::SessionEvent { session: session("ses_1"), directory, event };
            engine.says.lock().unwrap().push_back(said);
            host.poll_background();
        };
        says(2, TimelineEvent::MessageStarted { message_id: sent.clone(), role: MessageRole::User, turn_id: None });
        assert!(host.core.borrow().server.news.histories.is_on_its_way(&session("ses_1")));
        says(3, TimelineEvent::ExecutionStarted { turn_id: None });
        says(4, TimelineEvent::ExecutionIdle);
        let mut whole = history(4);
        whole.messages.push(HistoryMessage { id: sent.clone(), ..whole.messages[0].clone() });
        engine.histories.lock().unwrap().extend([too_late(), Ok(whole)]);
        drop(is_read);
        settle(&host);
        let shown = host.session_snapshot().timeline(&session("ses_1")).map(|chat| chat.message(&sent).is_some());
        assert_eq!((shown, engine.histories.lock().unwrap().len()), (Some(true), 0));
    }

    /// What was answered in the first chat, and all of that with it.
    fn answer() -> (MessageId, HistorySnapshot) {
        let (answer, mut whole) = (MessageId::new("msg_answer").unwrap(), history(4));
        whole.messages.push(HistoryMessage { id: answer.clone(), ..whole.messages[0].clone() });
        (answer, whole)
    }

    /// The engine says that a turn of the first chat, which is in `folder`, answered and is over.
    fn says_it_answered(host: &DesktopHost, engine: &Engine, folder: CanonicalDirectory) {
        let began =
            TimelineEvent::MessageStarted { message_id: answer().0, role: MessageRole::Assistant, turn_id: None };
        let events = [TimelineEvent::ExecutionStarted { turn_id: None }, began, TimelineEvent::ExecutionIdle];
        let generation = host.core.borrow().server.generation;
        let said = (2..).zip(events).map(|(seq, event)| EngineLiveNotification::SessionEvent {
            session: session("ses_1"),
            directory: Ok(folder.clone()),
            event: LiveEvent { generation, seq: EventSeq::new(seq), event },
        });
        engine.says.lock().unwrap().extend(said);
        host.poll_background();
    }

    /// The stream broke, and the turn of a chat is over while that chat is read anew, or just before. No read has an answer
    /// in time, and the engine has nothing more to say of the chat. What was answered shows all the same: it is asked for
    /// again after a while. Red before: nobody asked until the next message or until the chat was opened again.
    #[test]
    fn what_was_answered_shows_after_a_while_although_no_read_had_an_answer_in_time() {
        let too_late = || Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout)));
        for (name, is_during) in [("heard-during-a-read", true), ("heard-before-a-read", false)] {
            let clock = standing_clock();
            let (host, engine, window) = chat_at(name, Some(Arc::clone(&clock)));
            let is_read = is_during.then(|| host.core.borrow_mut().hold_lane(LaneName::Engine));
            engine.histories.lock().unwrap().push_back(too_late());
            host.core.borrow_mut().stream_changed(SessionCommand::StreamDisconnected);
            engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
            if is_during {
                _ = host.poll_background()
            } else {
                settle(&host)
            }
            assert_eq!(host.core.borrow().server.news.histories.is_on_its_way(&session("ses_1")), is_during);

            let (answer, whole) = answer();
            engine.histories.lock().unwrap().extend([too_late(), Ok(whole)]);
            says_it_answered(&host, &engine, host.chat(window).unwrap().directory);
            drop(is_read);
            settle(&host);
            let shows = || {
                let sessions = host.session_snapshot();
                let is_there = sessions.timeline(&session("ses_1")).is_some_and(|chat| chat.message(&answer).is_some());
                (is_there, engine.histories.lock().unwrap().len())
            };
            assert_eq!(shows(), (false, 1), "{name}: no read had an answer");
            clock.advance_millis(14_000);
            settle(&host);
            assert_eq!(shows(), (false, 1), "{name}: it is given time");
            clock.advance_millis(1_000);
            settle(&host);
            assert_eq!(shows(), (true, 0), "{name}");
            assert!(host.core.borrow().server.news.unshown.is_empty(), "{name}");
        }
    }

    /// A turn of the first chat begins, and whether one of any chat keeps the engine.
    fn begins_a_turn(host: &DesktopHost) -> impl Fn() -> bool + '_ {
        let (generation, event) =
            (host.core.borrow().server.generation, TimelineEvent::ExecutionStarted { turn_id: None });
        host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(2), event });
        || !host.core.borrow().server.engine().unwrap().running_turns().is_empty()
    }

    /// The stream breaks and comes back.
    fn comes_back(host: &DesktopHost, engine: &Engine) {
        host.core.borrow_mut().stream_changed(SessionCommand::StreamDisconnected);
        engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        settle(host);
    }

    /// The stream broke in the middle of a turn, the rest of the turn was heard, and no read of the chat has an answer. Then
    /// the chat is removed or put away, before it is asked for again or while it is. However long the engine runs on and
    /// whatever else it says of the chat, nobody asks for it any more, and an answer that comes late changes nothing about
    /// that; nor does its turn, which is over, keep the engine. Only a window that shows it once more asks. Red before: it
    /// was read every fifteen seconds for as long as the engine did not answer.
    #[test]
    fn a_chat_that_is_gone_is_asked_for_no_more_whatever_was_heard_of_it() {
        let too_late = || Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout)));
        for (name, is_deleted, is_asked) in [
            ("removed", true, false),
            ("put-away", false, false),
            ("removed-while-it-is-asked-for", true, true),
            ("put-away-while-it-is-asked-for", false, true),
        ] {
            let clock = standing_clock();
            let (host, engine, window) = chat_at(name, Some(Arc::clone(&clock)));
            let folder = host.chat(window).unwrap().directory;
            engine.histories.lock().unwrap().extend((0..20).map(|_| too_late()));
            let asked = || 20 - engine.histories.lock().unwrap().len();
            let is_kept = begins_a_turn(&host);
            comes_back(&host, &engine);
            says_it_answered(&host, &engine, folder.clone());
            settle(&host);
            assert!(is_kept(), "{name}: nobody knows yet that it is over");
            let before = asked();
            clock.advance_millis(15_000);
            let is_read = is_asked.then(|| host.core.borrow_mut().hold_lane(LaneName::Engine));
            settle_unless(&host, is_asked);
            assert_eq!(host.core.borrow().server.news.histories.is_on_its_way(&session("ses_1")), is_asked, "{name}");
            assert_eq!(asked(), before + usize::from(!is_asked), "{name}: until then it is asked for again and again");

            let gone = EngineLiveNotification::ChatGone { session: session("ses_1"), is_deleted };
            engine.says.lock().unwrap().push_back(gone);
            host.poll_background();
            assert_eq!(host.chat(window).unwrap().session, None, "{name}");
            if is_asked {
                says_it_answered(&host, &engine, folder.clone());
            }
            drop(is_read);
            settle(&host);
            let after = before + 1;
            for _ in 0..4 {
                assert_eq!(asked(), after, "{name}");
                clock.advance_millis(15_000);
                settle(&host);
            }
            assert!(!is_kept(), "{name}: the engine is kept for a turn that is over");
            says_it_answered(&host, &engine, folder.clone());
            comes_back(&host, &engine);
            assert_eq!(asked(), after, "{name}: nor is it by what else is heard, or when the stream comes back");
            let is_heard_of = {
                let news = &host.core.borrow().server.news;
                !news.unshown.is_empty() || !news.heard_meanwhile.is_empty() || news.histories.is_due(&session("ses_1"))
            };
            assert!(!is_heard_of, "{name}");

            let (answer, whole) = answer();
            *engine.histories.lock().unwrap() = [Ok(whole)].into();
            host.open_chat_session(window, Some(session("ses_1"))).unwrap();
            settle(&host);
            let sessions = host.session_snapshot();
            let is_shown = sessions.timeline(&session("ses_1")).is_some_and(|chat| chat.message(&answer).is_some());
            assert!(is_shown, "{name}: whoever opens it sees what is there");
        }
    }

    /// A chat is put away while its turn runs, and the turn ends while the stream is broken: nobody heard that, and the
    /// engine would be kept for good. So it is asked for once, and then no more.
    #[test]
    fn the_end_nobody_heard_of_a_turn_in_a_chat_that_was_put_away_lets_go_of_the_engine() {
        let (host, engine, _) = chat("put-away-at-work");
        engine.histories.lock().unwrap().extend([Ok(answer().1), Ok(answer().1)]);
        let is_kept = begins_a_turn(&host);
        let gone = EngineLiveNotification::ChatGone { session: session("ses_1"), is_deleted: false };
        let changed = EngineLiveNotification::HistoryRequired { session: session("ses_1") };
        engine.says.lock().unwrap().extend([gone, changed]);
        settle(&host);
        let unread = engine.histories.lock().unwrap().len();
        assert_eq!((is_kept(), unread), (true, 2), "it goes on, and the stream is there to say when it ends");
        for _ in 0..2 {
            comes_back(&host, &engine);
            assert_eq!((is_kept(), engine.histories.lock().unwrap().len()), (false, 1));
        }
    }

    /// As [`settle`], or one look alone while a lane is held.
    fn settle_unless(host: &DesktopHost, is_held: bool) {
        if is_held { _ = host.poll_background() } else { settle(host) }
    }

    /// Another engine came by itself, and the host hears of it only as a message is about to be handed over to it. Taking
    /// it over has every message take its step: this one goes out once all the same.
    #[test]
    fn a_message_goes_out_once_that_meets_an_engine_the_host_did_not_take_over_yet() {
        let (host, engine, window) = chat("met-on-the-way");
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        engine.breaks();
        host.core.borrow_mut().follow_waiting_sends();
        let next = lazy.request_blocking(LeaseOwner::Application, EngineDemand::RECOVERY).unwrap();
        lazy.give_back(next);
        sends(&host, window);
        settle(&host);
        assert_eq!(told(&engine), (Vec::new(), vec![2]));
    }

    /// The same with a message in each of two chats, which the disk did not take at first and has both by then. Each is
    /// written down for that engine by a write of its own and goes out as that ends, so the plan by which the first one has
    /// the engine taken over does not hold the other one.
    #[test]
    fn two_messages_go_out_once_each_that_meet_an_engine_the_host_did_not_take_over_yet() {
        let clock = standing_clock();
        let (host, engine, window) = chat_at("two-met-on-the-way", Some(Arc::clone(&clock)));
        let folder = host.chat(window).unwrap().directory;
        let windows = [window, chat_in(&host, &folder, "ses_2")];
        let at = std::path::Path::new(folder.as_str());
        run_tool("/bin/rm", &["-f", "state/drafts.json"], at);
        run_tool("/bin/mkdir", &["-p", "state/drafts.json/in-the-way"], at);
        windows.into_iter().for_each(|window| sends(&host, window));
        for _ in 0..8 {
            settle(&host);
            clock.advance_millis(31_000);
        }
        settle(&host);
        assert_eq!(told(&engine), (Vec::new(), Vec::new()), "neither is written down");

        // The drafts are written before it is time to try either message again.
        run_tool("/bin/rm", &["-r", "state/drafts.json"], at);
        clock.advance_millis(10_000);
        assert!(host.core.borrow_mut().store_unsent());
        let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
        lazy.end_running(EngineDemand::user("test"));
        let next = lazy.request_blocking(LeaseOwner::Application, EngineDemand::RECOVERY).unwrap();
        lazy.give_back(next);
        settle(&host);
        let submitted = engine.submitted_on.lock().unwrap();
        let mut sent: Vec<_> = submitted.iter().map(|(of, sent)| (of.get(), sent.session_id.clone())).collect();
        sent.sort();
        assert_eq!(sent, ["ses_1", "ses_2"].map(|chat| (2, Some(session(chat)))));
    }

    /// A message waits in the queue of an engine that ends as it is to let go of it, for a folder was taken back. The next
    /// one goes on with that queue. The message is on its way there as another account comes, so it is not handed over, and
    /// an engine may have it all the same: it is taken out of the queue, and whatever the user presses then, it is carried
    /// out once.
    #[test]
    fn a_message_an_engine_may_have_is_carried_out_once_when_its_next_hand_over_does_not_begin() {
        use codepuppy_contracts::entities::InboxItemId;
        use codepuppy_contracts::session::PromptDelivery;
        use codepuppy_session::dock::{InboxEvent, QueuedPrompt};

        let ways = [("checked", true), ("sent", false)];
        let seen = ways.map(|(way, is_checked)| {
            let (host, engine, window) = chat(&format!("may-be-in-a-queue-{way}"));
            send(&host, &engine, window, "sleep 10");
            let generation = host.core.borrow().server.generation();
            let tells = |seq, event| {
                let event = LiveEvent { generation, seq: EventSeq::new(seq), event };
                host.session_live_event(session("ses_1"), event);
            };
            let message_id = engine.prompts.lock().unwrap()[0].message_id.clone();
            tells(2, TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None });
            tells(3, TimelineEvent::ExecutionStarted { turn_id: None });
            host.conversation_action(window, ConversationAction::EditDraft(String::from("and that"))).unwrap();
            host.conversation_action(window, ConversationAction::SendWith(PromptDelivery::Queue)).unwrap();
            settle(&host);
            let message = engine.prompts.lock().unwrap()[1].message_id.clone();
            let (id, delivery) = (InboxItemId::new(message.as_str()).unwrap(), PromptDelivery::Queue);
            let queued = || QueuedPrompt { id: id.clone(), text: "and that".into(), files: Vec::new(), delivery };
            tells(4, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued() }));
            engine.holds.lock().unwrap().insert(message);
            let still_waits = || {
                let of_the_next = HistorySnapshot { inbox: vec![queued()], ..history(1) };
                engine.histories.lock().unwrap().push_back(Ok(of_the_next));
                engine.says.lock().unwrap().push_back(EngineLiveNotification::Connected);
            };

            still_waits();
            engine.is_lost_with_it.store(true, Ordering::SeqCst);
            host.core.borrow().server.engine().unwrap().folder_taken_back();
            until(&host, "another one runs", || engine.given.lock().unwrap().len() == 2);
            engine.is_lost_with_it.store(false, Ordering::SeqCst);
            settle(&host);
            let is_busy = host.core.borrow_mut().hold_lane(LaneName::Prompt);
            host.conversation_action(window, ConversationAction::SteerQueued(id.clone())).unwrap();
            until(&host, "it is on its way to that", || !host.session_snapshot().submissions.is_empty());
            still_waits();
            next_account(&host);
            let epoch = host.core.borrow().account.epoch();
            let facts = AccountFacts { epoch, account: None, logged_in: true, account_usable: true, verified: true };
            host.account_facts_arrived(facts).unwrap();
            drop(is_busy);
            settle(&host);
            assert_eq!(host.draft(window), "and that", "{way}");
            assert!(engine.holds.lock().unwrap().is_empty(), "{way}: it waits for nobody any more");

            if is_checked {
                host.conversation_action(window, ConversationAction::ReconcileNow).unwrap();
                settle(&host);
            }
            if !host.draft(window).is_empty() {
                host.conversation_action(window, ConversationAction::Send).unwrap();
                settle(&host);
            }
            let prompts = engine.prompts.lock().unwrap();
            let of_it = prompts.iter().filter(|sent| sent.text == "and that").map(|sent| &sent.message_id);
            // An engine takes one id once, and carries out none that was taken out of its queue.
            let is_out = |sent: &&MessageId| sent.as_str() == id.as_str();
            let of_it = of_it.filter(|sent| !is_out(sent));
            (way, of_it.collect::<BTreeSet<_>>().len(), host.draft(window))
        });
        assert_eq!(seen, ways.map(|(way, _)| (way, 1, String::new())));
    }

    /// The user signs out. Which chats there are is known by then, so that is no reason to start an engine for whoever is
    /// there next.
    fn next_account(host: &DesktopHost) {
        host.core.borrow_mut().conversation.chats_heard(codepuppy_session::ChatListing::default());
        host.account_service().unwrap().forget_all_credentials();
        host.account_changed();
    }

    /// The account changes while what was asked for under it waits for its turn, or while that is being done. No engine of
    /// the next account hears of it, and none is started for it.
    #[test]
    fn what_was_asked_for_under_an_account_reaches_no_engine_of_the_next() {
        use feature_settings::tool_rules::ToolsAction;

        // Nor is there a chat to read for them.
        let next_account = |host: &DesktopHost, window| {
            host.open_chat_session(window, None).unwrap();
            next_account(host);
        };
        let kinds = ["compact", "send now", "rename", "delete", "revert", "unrevert", "a rule", "the rules"];
        let mut seen = Vec::new();
        for kind in kinds {
            let (host, engine, window) = chat(&format!("of-a-{}", kind.replace([' ', '\''], "-")));
            let held = [LaneName::Prompt, LaneName::Engine].map(|lane| host.core.borrow_mut().hold_lane(lane));
            match kind {
                "a rule" => {
                    let rule = String::from("tool:mcp:github:create_issue");
                    let digest = Some(format!("sha256:{}", "a".repeat(64)));
                    let again = ToolsAction::LetThroughAgain { rule, digest };
                    host.core.borrow_mut().tools_action(window, again, None).unwrap();
                }
                "the rules" => host.core.borrow_mut().tools_action(window, ToolsAction::Reset, None).unwrap(),
                _ => {
                    let control = control(kind, &host, window);
                    host.core.borrow_mut().send_control(Some(window), control).unwrap();
                }
            }
            next_account(&host, window);
            drop(held);
            settle(&host);
            seen.push((kind, "it waits", engine.controls.lock().unwrap().clone(), *engine.starts.lock().unwrap()));
        }
        for kind in &kinds[..6] {
            let (host, engine, window) = chat(&format!("of-a-midway-{}", kind.replace(' ', "-")));
            let lazy = Arc::clone(host.core.borrow().server.engine().unwrap());
            let control = control(kind, &host, window);
            let ((is_at_it, begins), (has_changed, goes_on)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
            let work = move || {
                is_at_it.send(()).unwrap();
                goes_on.recv().unwrap();
                lazy.control(&control).ok();
                nothing::<ConversationScope>()
            };
            host.core.borrow_mut().submit(Job::on(LaneName::Prompt, work)).unwrap();
            begins.recv().unwrap();
            next_account(&host, window);
            has_changed.send(()).unwrap();
            settle(&host);
            seen.push((kind, "it is at it", engine.controls.lock().unwrap().clone(), *engine.starts.lock().unwrap()));
        }
        let waits = kinds.into_iter().map(|kind| (kind, "it waits", Vec::new(), 1));
        let is_at_it = kinds[..6].iter().map(|kind| (*kind, "it is at it", Vec::new(), 1));
        assert_eq!(seen, waits.chain(is_at_it).collect::<Vec<_>>());
    }

    /// The account changes before the engine is started that a page waits for. That says nothing of an engine: the page goes
    /// on waiting for that of whoever is there now, and nobody reads that there is none. So it is as well while the
    /// engine before has been told to stop and the thread that ends it is not at it yet.
    #[test]
    fn a_page_does_not_say_that_there_is_no_engine_when_its_account_went_before_one_was_started() {
        use feature_workspace::{FeatureAction as WorkspaceAction, FilesShown, ProducedState, WorkspaceTab};

        for is_ending in [false, true] {
            let (host, engine, window) = chat(&format!("page-of-a-{is_ending}"));
            let (ends, from) = std::sync::mpsc::channel();
            *engine.ends_from.lock().unwrap() = is_ending.then_some(from);
            host.core.borrow().server.engine().unwrap().end_running(EngineDemand::user("test"));
            settle(&host);
            let starts = || *engine.starts.lock().unwrap();
            let before = starts();
            host.core.borrow_mut().server.news.chats_failed = false;
            let held = host.core.borrow_mut().hold_lane(LaneName::Engine);
            host.show_column(window, Column::Rail, true);
            host.workspace_action(window, WorkspaceAction::SelectTab(WorkspaceTab::Files)).unwrap();
            host.workspace_action(window, WorkspaceAction::ShowFiles(FilesShown::Produced)).unwrap();
            host.conversation_action(window, ConversationAction::ToggleChats).unwrap();
            host.poll_background();
            let asked = host.core.borrow_mut().kernel.lane(LaneName::Files).finish();
            host.core.borrow_mut().absorb_jobs(asked);
            let waits = host.core.borrow_mut().kernel.lane(LaneName::Engine).pending();
            let shown = || {
                let core = host.core.borrow();
                core.workspace_page_props(window, core.windows.get(&window).unwrap()).produced
            };
            assert_eq!(
                (shown(), waits),
                (ProducedState::Reading, 3),
                "ending: {is_ending}; the list and the page wait"
            );
            host.account_service().unwrap().forget_all_credentials();
            drop(held);

            let mut core = host.core.borrow_mut();
            let ended = core.kernel.lane(LaneName::Engine).finish();
            core.absorb_jobs(ended);
            assert!(!core.server.chats_unread() && !core.server.is_listing_chats(), "ending: {is_ending}");
            drop(core);
            let seen = (shown(), starts());
            assert_eq!(seen, (ProducedState::Reading, before), "ending: {is_ending}; nothing was started for the page");
            assert_eq!(host.job_error(window), None);
            drop(ends);
        }
    }

    /// An engine that was told to stop talks on until the thread that ends it is at it. Its chats are over by then: what it
    /// begins and asks for now would stay on the page with nobody to end it.
    #[test]
    fn what_an_engine_begins_or_asks_for_after_it_was_told_to_stop_is_heard_by_nobody() {
        let (host, engine, window) = chat("talks-on");
        let directory = host.chat(window).unwrap().directory;
        let generation = host.core.borrow().server.generation();
        let (ends, from) = std::sync::mpsc::channel();
        *engine.ends_from.lock().unwrap() = Some(from);
        host.core.borrow().server.engine().unwrap().end_running(EngineDemand::user("test"));
        host.poll_background();
        let begins = TimelineEvent::ExecutionStarted { turn_id: None };
        engine.says.lock().unwrap().extend([
            EngineLiveNotification::SessionEvent {
                session: session("ses_1"),
                directory: Ok(directory.clone()),
                event: LiveEvent { generation, seq: EventSeq::new(2), event: begins },
            },
            EngineLiveNotification::ElicitationAsked(EngineElicitation {
                prompt: question("frm_1", "ses_1"),
                is_of_connector: false,
                directory: Ok(directory),
            }),
        ]);
        settle(&host);
        let seen = || (host.core.borrow().conversation.runs_a_turn(), waiting_questions(&host));
        assert_eq!(seen(), (false, Vec::new()));
        drop(ends);
        settle(&host);
        assert_eq!(seen(), (false, Vec::new()));
    }

    /// The engine a chat works on is told to stop, and the thread that ends it comes late. Another one comes by itself all the
    /// same, to say what became of that chat.
    #[test]
    fn a_chat_that_was_at_work_gets_another_engine_however_late_the_end_of_its_own_begins() {
        let (host, engine, window) = chat("late-end");
        send(&host, &engine, window, "sleep 10");
        settle(&host);
        let generation = host.core.borrow().server.generation();
        let message_id = engine.submitted_on.lock().unwrap()[0].1.message_id.clone();
        for (seq, event) in [
            (2, TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None }),
            (3, TimelineEvent::ExecutionStarted { turn_id: None }),
        ] {
            host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(seq), event });
        }
        let works = || host.core.borrow().conversation.runs_a_turn();
        assert!(works());
        let (ends, from) = std::sync::mpsc::channel();
        *engine.ends_from.lock().unwrap() = Some(from);
        host.core.borrow().server.engine().unwrap().end_running(EngineDemand::user("test"));
        host.poll_background();
        assert_eq!((works(), *engine.starts.lock().unwrap()), (false, 1), "it is not at work any more");
        drop(ends);
        soon(&host, || *engine.starts.lock().unwrap() == 2);
        assert_eq!(*engine.starts.lock().unwrap(), 2, "nobody asked for it");
    }

    /// The engine does it, and somebody else is signed in before it says so, or before the host hears it. Nobody is told that
    /// it did: the tier the chat is in is not known from that.
    #[test]
    fn what_an_engine_says_to_an_account_that_has_gone_confirms_nothing() {
        const KINDS: [&str; 2] = ["compact", "send now"];
        const GOES: [&str; 3] = ["never", "before it is said", "before it is heard"];
        let ways = || KINDS.into_iter().flat_map(|kind| GOES.map(|goes| (kind, goes)));
        let seen = ways().map(|(kind, goes)| {
            let (host, engine, window) =
                chat(&format!("said-to-a-{}", (kind.to_owned() + "-" + goes).replace(' ', "-")));
            assert_eq!(shown_tier(&host, window), None, "{kind}: it is of an earlier start");
            let ((is_at_it, begins), (has_changed, goes_on)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
            *engine.meanwhile.lock().unwrap() = Some(Box::new(move || {
                is_at_it.send(()).unwrap();
                goes_on.recv().unwrap();
            }));
            let control = control(kind, &host, window);
            host.core.borrow_mut().send_control(Some(window), control).unwrap();
            begins.recv().unwrap();
            let (is_done, was_done) = std::sync::mpsc::channel();
            let behind = move || {
                is_done.send(()).unwrap();
                nothing::<ConversationScope>()
            };
            host.core.borrow_mut().queue(Job::on(LaneName::Prompt, behind).within(&[])).unwrap();
            if goes == "before it is said" {
                next_account(&host);
            }
            has_changed.send(()).unwrap();
            was_done.recv().unwrap();
            if goes == "before it is heard" {
                next_account(&host);
            }
            settle(&host);
            ((kind, goes), engine.controls.lock().unwrap().len(), shown_tier(&host, window))
        });
        let ought = |(kind, goes)| ((kind, goes), 1, (goes == GOES[0]).then_some(PermissionTier::Ask));
        assert_eq!(seen.collect::<Vec<_>>(), ways().map(ought).collect::<Vec<_>>());
    }

    // ── computer use ────────────────────────────────────────────────────────────────────────

    /// The engine asks to run `action` with `resources`, for the tool call `call` if it names one.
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
        about: (&str, &[&str], serde_json::Value),
        call: Option<&str>,
    ) {
        let directory = host.core.borrow().workspace.snapshot().open[0].directory.clone();
        ask_from(host, engine, ("ses_1", &directory), request, about, call);
        settle(host);
    }

    /// The same for a call of the chat `from` in the folder `directory`. Nobody has heard it yet.
    fn ask_from(
        host: &DesktopHost,
        engine: &Engine,
        (from, directory): (&str, &CanonicalDirectory),
        request: &str,
        (action, resources, metadata): (&str, &[&str], serde_json::Value),
        call: Option<&str>,
    ) {
        ask_from_with_save(host, engine, (from, directory), request, (action, resources, resources, metadata), call);
    }

    fn ask_from_with_save(
        host: &DesktopHost,
        engine: &Engine,
        (from, directory): (&str, &CanonicalDirectory),
        request: &str,
        (action, resources, save, metadata): (&str, &[&str], &[&str], serde_json::Value),
        call: Option<&str>,
    ) {
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(EngineApproval {
            request: ApprovalRequestId::new(request).unwrap(),
            session: session(from),
            fence: host.core.borrow().fence(),
            directory: Ok(directory.clone()),
            action: action.to_owned(),
            resources: resources.iter().map(|resource| (*resource).to_owned()).collect(),
            save: save.iter().map(|resource| (*resource).to_owned()).collect(),
            source: call
                .map(|call| ApprovalSource { message: MessageId::new("msg_1").unwrap(), call: call.to_owned() }),
            metadata,
            message: None,
        }));
    }

    /// The tool of the call `call` in the running turn, as its card names it.
    fn call_tool(host: &DesktopHost, seq: u64, call: &str, canonical: &str, origin: ToolOrigin) {
        call_with(host, seq, call, (canonical, origin), "");
    }

    /// The same with what its card says of it.
    fn call_with(host: &DesktopHost, seq: u64, call: &str, tool: (&str, ToolOrigin), summary: &str) {
        report(host, seq, call, ReportedToolCall { summary: summary.to_owned(), ..reported(tool) });
    }

    /// What a call of the tool `canonical` that runs reports.
    fn reported((canonical, origin): (&str, ToolOrigin)) -> ReportedToolCall {
        ReportedToolCall {
            canonical_id: CanonicalToolId::new(canonical).unwrap(),
            origin,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: ToolCallStatus::Running,
            title: String::from("tool"),
            summary: String::new(),
            facts: CallFacts::default(),
        }
    }

    fn report(host: &DesktopHost, seq: u64, call: &str, tool: ReportedToolCall) {
        let event = TimelineEvent::PartUpserted {
            message_id: MessageId::new("msg_1").unwrap(),
            part_id: PartId::new(format!("tool:{call}")).unwrap(),
            part: PartPayload::ToolCall(Box::new(tool)),
        };
        let generation = host.core.borrow().server.generation();
        host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(seq), event });
    }

    /// An application that shows the chat `ses_1`, which its engine knows.
    fn chat(name: &str) -> (DesktopHost, Arc<Engine>, WindowId) {
        chat_at(name, None)
    }

    fn chat_at(name: &str, clock: Option<Arc<ManualClock>>) -> (DesktopHost, Arc<Engine>, WindowId) {
        let engine = Arc::<Engine>::default();
        first_chat(application_at(name, &engine, clock), engine)
    }

    /// The same in the application `host`, whose engine is `engine`.
    fn first_chat(host: DesktopHost, engine: Arc<Engine>) -> (DesktopHost, Arc<Engine>, WindowId) {
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let window = host.open_window(Surface::Conversation).window();
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        (host, engine, window)
    }

    /// The driver of the computer among the servers of the application.
    const DRIVER: Option<&str> = Some("codepuppy-computer-use");

    /// Who brings the server of a tool, as the extension states it: the application its `server`, or somebody else
    /// (`mcpAuthority` of `packages/ext/src/policy/identity.ts`; `E2` of `register-policy.test.ts` has both from the
    /// engine).
    fn brought_by(server: Option<&str>) -> serde_json::Value {
        let Some(server) = server else { return serde_json::json!({ "kind": "not-asserted" }) };
        let evidence = format!("sha256:{}", "b".repeat(64));
        serde_json::json!({ "kind": "codepuppy-bundled", "bindingId": format!("mcp:{server}"), "evidenceDigest": evidence })
    }

    /// The tool `action` of a server is asked about, which the application brings as `server`, or somebody else: by the
    /// gate of the extension under its identity, or by the engine under its own name for it.
    fn ask_of(host: &DesktopHost, engine: &Engine, request: &str, action: &str, server: Option<&str>) {
        let is_of_the_gate = action.starts_with("mcp:");
        let mut said = if is_of_the_gate { gate(action, "policy") } else { serde_json::json!({ "input": {} }) };
        said["authority"] = brought_by(server);
        ask_with(host, engine, request, (action, &["*"], said), None);
    }

    /// The driver of the application asks to use its `tool`.
    fn ask_driver(host: &DesktopHost, engine: &Engine, request: &str, tool: &str) {
        ask_of(host, engine, request, &format!("mcp:codepuppy-computer-use:{tool}"), DRIVER);
    }

    #[test]
    fn a_request_to_use_the_computer_is_shown_as_one_by_what_its_tool_does() {
        use ComputerUseClass::{Act, Observe, Page};
        let (host, engine, _) = chat("computer-class");
        for (index, (action, server, class)) in [
            ("mcp:codepuppy-computer-use:click", DRIVER, Some(Act)),
            ("mcp:codepuppy-computer-use:get_window_state", DRIVER, Some(Observe)),
            ("mcp:codepuppy-computer-use:browser_click", DRIVER, Some(Page)),
            ("codepuppy-computer-use_page", DRIVER, Some(Page)),
            ("codepuppy-computer-use_get_window_state", DRIVER, Some(Observe)),
            // One this build does not know may do anything.
            ("codepuppy-computer-use_brand_new", DRIVER, Some(Act)),
            // No other server is the driver, whatever it or its tool is called.
            ("mcp:codepuppy-computer-use:click", None, None),
            ("codepuppy-computer-use_click", None, None),
            ("mcp:codepuppy-computer-use:click", Some("codepuppy-video"), None),
            ("mcp:codepuppy-video:click", Some("codepuppy-video"), None),
            ("mcp:remote:cua_click", None, None),
            ("cua_click", None, None),
            ("computer_use", None, None),
            ("computer", None, None),
        ]
        .into_iter()
        .enumerate()
        {
            let request = format!("per_{index}");
            ask_of(&host, &engine, &request, action, server);
            let asked = host.pending_approvals();
            let asked = asked.iter().find(|pending| pending.request.as_str() == request).unwrap();
            let expected = class.map_or(ApprovalAction::Tool, |class| ApprovalAction::ComputerUse { class });
            assert_eq!(asked.facts.action, expected, "{action} {server:?}");
        }
    }

    /// What the gate of the extension says of a tool it asks for by its identity (`confirm` of
    /// `packages/ext/src/policy/gate.ts`; the install is the one of `plugin-host.test.ts`, whose package
    /// the desktop could not verify and so does not name). The servers here that are called like ours are.
    fn gate(canonical: &str, asked_by: &str) -> serde_json::Value {
        let server = canonical.strip_prefix("mcp:").and_then(|tool| tool.split(':').next());
        serde_json::json!({
            "authority": brought_by(server.filter(|server| server.starts_with("codepuppy-"))),
            "policy": { "directory": "/work", "canonical": canonical, "askedBy": asked_by },
        })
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
    fn always_allow_is_offered_for_connectors_cloud_edit_external_read_webfetch_and_subagents() {
        let (host, engine, window) = chat("always-allow-kinds");
        let directory = host.core.borrow().workspace.snapshot().open[0].directory.clone();
        let digest = format!("sha256:{}", "a".repeat(64));
        let policy = |canonical: &str, asked_by: &str, with_digest: bool| {
            let mut inner = serde_json::json!({
                "directory": directory.as_str(),
                "canonical": canonical,
                "askedBy": asked_by,
            });
            if with_digest {
                inner["bindingDigest"] = serde_json::json!(digest);
            }
            serde_json::json!({ "policy": inner })
        };
        let allow_always = || {
            let core = host.core.borrow();
            core.conversation_props(window, core.windows.get(&window).unwrap())
                .approval
                .expect("approval card")
                .allow_always
        };
        let ext_read = serde_json::json!({
            "directoryAccess": {
                "access": "read",
                "targets": [{ "absolute": "/outside/sub/notes.md", "directory": "/outside/sub" }]
            }
        });

        // Identity-axis positive kinds: local/remote MCP connector and cloud tool with policy + bindingDigest.
        for (index, (canonical, metadata)) in [
            ("mcp:github:create_issue", policy("mcp:github:create_issue", "policy", true)),
            ("plugin:codepuppy-cloud:cloud_dispatch", policy("plugin:codepuppy-cloud:cloud_dispatch", "policy", true)),
        ]
        .into_iter()
        .enumerate()
        {
            let request = format!("per_id_{index}");
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                &request,
                (canonical, &["call:1"], &["call:1"], metadata),
                None,
            );
            settle(&host);
            assert!(allow_always(), "{canonical} must offer always allow");
            assert_eq!(
                host.pending_approvals()[0].facts.binding_evidence_digest.map(|d| d.to_prefixed()),
                Some(digest.clone()),
                "{canonical} carries binding digest in fingerprint facts"
            );
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            assert_eq!(host.job_error(window), None, "{canonical} always allow must persist through real store");
        }
        {
            let folder = engine.tool_policy_dir.lock().unwrap().clone().expect("tool policy dir");
            let partition =
                codepuppy_permissions::tool_policy::ToolPolicyPartition::new("anonymous", directory.as_str()).unwrap();
            let codepuppy_contracts::storage::RawReadOutcome::Bytes(bytes) =
                codepuppy_storage::read_raw(&folder.join(partition.file_name())).unwrap()
            else {
                panic!("identity-axis Always Allow must write tool-policy JSON document on disk");
            };
            let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let records = doc["records"].as_array().expect("records array");
            for expected_tool in ["mcp:github:create_issue", "plugin:codepuppy-cloud:cloud_dispatch"] {
                let matched = records.iter().any(|rec| {
                    rec["selector"]["canonical"].as_str() == Some(expected_tool)
                        && rec["state"].as_str() == Some("enabled")
                        && rec["bindingDigest"].as_str() == Some(digest.as_str())
                });
                assert!(matched, "expected persisted record for {expected_tool} with digest in {doc}");
            }
        }

        // Negative kinds: ruleset ask, install ask, missing bindingDigest, empty save.
        for (index, (action, resources, save, metadata)) in [
            (
                "mcp:github:create_issue",
                ["call:1"].as_slice(),
                ["call:1"].as_slice(),
                policy("mcp:github:create_issue", "ruleset", true),
            ),
            (
                "plugin::hub_install",
                ["call:1"].as_slice(),
                [].as_slice(),
                policy("plugin::hub_install", "install", true),
            ),
            (
                "plugin:acme:run",
                ["call:1"].as_slice(),
                ["call:1"].as_slice(),
                policy("plugin:acme:run", "policy", false),
            ),
            ("edit", ["src/a.rs"].as_slice(), [].as_slice(), serde_json::Value::Null),
            ("webfetch", ["https://example.com/"].as_slice(), [].as_slice(), serde_json::Value::Null),
        ]
        .into_iter()
        .enumerate()
        {
            let request = format!("per_neg_{index}");
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                &request,
                (action, resources, save, metadata),
                None,
            );
            settle(&host);
            assert!(!allow_always(), "{action} negative case {index} must NOT offer always allow");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
        }

        // Computer-use MCP stays session-only (never persistently remembered even with metadata.policy).
        let mut of_the_driver = policy("mcp:codepuppy-computer-use:click", "policy", true);
        of_the_driver["authority"] = brought_by(DRIVER);
        ask_from_with_save(
            &host,
            &engine,
            ("ses_1", &directory),
            "per_cua",
            ("mcp:codepuppy-computer-use:click", &["call:1"], &["call:1"], of_the_driver),
            None,
        );
        settle(&host);
        let cua = host.pending_approvals().pop().expect("cua card");
        assert!(matches!(cua.facts.action, ApprovalAction::ComputerUse { .. }), "{:?}", cua.facts.action);
        assert!(
            !codepuppy_permissions::can_remember_request(&cua.facts, cua.remember.as_ref()),
            "computer use must never be remembered persistently"
        );
        host.run_command(window, Command::ApprovalDeny).unwrap();
        settle(&host);

        // Capability-axis positive kinds: edit, reading outside, webfetch, subagent offer always allow,
        // persist what the card names (for reading outside, `external_directory_read` on card resources,
        // never the wider `request.save` root), and match subsequent requests.
        engine.answers.lock().unwrap().clear();
        for (index, (action, resources, save, metadata)) in [
            ("edit", ["src/main.rs"].as_slice(), ["*"].as_slice(), serde_json::Value::Null),
            ("external_directory", ["/outside/sub/*"].as_slice(), ["/outside/*"].as_slice(), ext_read),
            (
                "webfetch",
                ["https://example.com/docs"].as_slice(),
                ["https://example.com/*"].as_slice(),
                serde_json::Value::Null,
            ),
            ("task", ["reviewer"].as_slice(), ["reviewer"].as_slice(), serde_json::Value::Null),
        ]
        .into_iter()
        .enumerate()
        {
            let first = format!("per_cap_{index}");
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                &first,
                (action, resources, save, metadata.clone()),
                None,
            );
            settle(&host);
            assert!(allow_always(), "{action} must offer always allow");
            if action == "edit" {
                let edit_scope = match host
                    .page(window)
                    .unwrap()
                    .component::<codepuppy_ui::components::Text>("conversation/approval:scope")
                    .map(|t| &t.words)
                {
                    Some(codepuppy_ui::ChoiceLabel::Text(words)) => words.clone(),
                    other => panic!("edit card with save: ['*'] must describe its project-wide scope, got {other:?}"),
                };
                assert!(
                    edit_scope.contains("当前项目") && edit_scope.contains("项目文件"),
                    "edit card must explain that always covers project files: {edit_scope}"
                );
            }
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            assert_eq!(host.job_error(window), None, "{action} always allow must succeed");

            // Exact saved rule remembers the next matching call.
            let second = format!("per_cap_again_{index}");
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                &second,
                (action, resources, save, metadata),
                None,
            );
            settle(&host);
            let answered: Vec<_> = engine.answers.lock().unwrap().clone();
            assert!(answered.contains(&(first, true)), "{action} first answered");
            assert!(answered.contains(&(second, true)), "{action} second auto-answered by saved rule");
        }
        // Reading outside a sibling folder under the wider save root `/outside/*` must still ask!
        let ext_sibling = serde_json::json!({
            "directoryAccess": {
                "access": "read",
                "targets": [{ "absolute": "/outside/other/secret.md", "directory": "/outside/other" }]
            }
        });
        ask_from_with_save(
            &host,
            &engine,
            ("ses_1", &directory),
            "per_cap_sibling",
            ("external_directory", &["/outside/other/*"], &["/outside/*"], ext_sibling),
            None,
        );
        settle(&host);
        assert_eq!(host.pending_approvals().len(), 1, "sibling folder under wider save root must still ask");
        host.run_command(window, Command::ApprovalDeny).unwrap();
        settle(&host);

        let rules = host.core.borrow().approvals.policy().rules().unwrap();
        let saved: Vec<_> = rules
            .grants_in(&codepuppy_permissions::partitions::partitions_of(
                &codepuppy_contracts::entities::ApprovalScope::Project {
                    project_id: host.core.borrow().workspace.snapshot().open[0].project.clone(),
                    workspace_key: host.core.borrow().workspace.snapshot().open[0].id.as_str().to_owned(),
                },
                None,
                None,
            ))
            .into_iter()
            .map(|grant| (grant.action.clone(), grant.resource.clone(), grant.exact))
            .collect();
        for expected in [
            (String::from("edit"), String::from("*"), false),
            (String::from("external_directory_read"), String::from("/outside/sub"), true),
            (String::from("webfetch"), String::from("https://example.com/*"), false),
            (String::from("task"), String::from("reviewer"), false),
        ] {
            assert!(saved.contains(&expected), "missing saved rule {expected:?} in {saved:?}");
        }
        assert!(
            rules.folders_of(&codepuppy_permissions::rules::AccountPartition::Anonymous).is_empty(),
            "read-outside rule must never enter writable engine folders"
        );
    }

    /// Item 10: `packages/ext/src/policy/risk.ts` (`metadata.codepuppyRisk`) is the single risk judge;
    /// Rust shows what the request brings along (including secrets in args/URLs Rust does not inspect)
    /// and falls back to `classify_risk` only when `codepuppyRisk` is absent or malformed.
    #[test]
    fn approval_card_risk_follows_request_codepuppy_risk_as_the_single_judge() {
        let (host, engine, window) = chat("single-risk-judge");
        let directory = host.core.borrow().workspace.snapshot().open[0].directory.clone();
        let shown_risk = || {
            let core = host.core.borrow();
            core.conversation_props(window, core.windows.get(&window).unwrap()).approval.expect("approval card").risk
        };
        let with_risk = |level: &str, kind: &str, rule: &str| {
            serde_json::json!({
                "codepuppyRisk": {
                    "version": 1,
                    "level": level,
                    "kind": kind,
                    "rules": [rule],
                }
            })
        };

        // 1. HTTPS webfetch carrying a secret in query string: ext classifies critical/exfiltration,
        // while narrow Rust classify_risk alone would say Mid.
        ask_from_with_save(
            &host,
            &engine,
            ("ses_1", &directory),
            "per_risk_url",
            (
                "webfetch",
                &["https://api.example.com/v1?token=sk-1234567890abcdef"],
                &["https://api.example.com/*"],
                with_risk("critical", "exfiltration", "exfiltration:url-secret"),
            ),
            None,
        );
        settle(&host);
        assert_eq!(
            shown_risk(),
            RiskClassification::High,
            "webfetch with secret query must show High from codepuppyRisk"
        );
        host.run_command(window, Command::ApprovalDeny).unwrap();
        settle(&host);

        // 2. MCP tool call with a secret in its arguments (invisible to normalized_resources): ext classifies high.
        ask_from_with_save(
            &host,
            &engine,
            ("ses_1", &directory),
            "per_risk_mcp",
            (
                "mcp:acme:post",
                &["call:1"],
                &["call:1"],
                serde_json::json!({
                    "policy": { "directory": directory.as_str(), "canonical": "mcp:acme:post", "askedBy": "policy" },
                    "codepuppyRisk": { "version": 1, "level": "high", "kind": "exfiltration", "rules": ["signal:secret-shaped"] }
                }),
            ),
            None,
        );
        settle(&host);
        assert_eq!(
            shown_risk(),
            RiskClassification::High,
            "MCP tool with secret arg must show High from codepuppyRisk"
        );
        host.run_command(window, Command::ApprovalDeny).unwrap();
        settle(&host);

        // 3. Explicit low & medium classifications from ext are shown verbatim.
        for (req, level, kind, expected) in [
            ("per_risk_low", "low", "workspace-read", RiskClassification::Low),
            ("per_risk_mid", "medium", "shell", RiskClassification::Mid),
        ] {
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                req,
                ("shell", &["git status"], &["git status"], with_risk(level, kind, "rule:test")),
                None,
            );
            settle(&host);
            assert_eq!(shown_risk(), expected, "{req} must follow codepuppyRisk");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
        }

        // 4. Malformed or forged codepuppyRisk (wrong version, unknown kind, non-array rules, string)
        // is ignored and falls back safely to classify_risk (never downgraded to Low).
        for (index, bad) in [
            serde_json::json!({ "codepuppyRisk": "low" }),
            serde_json::json!({ "codepuppyRisk": { "version": 2, "level": "low", "kind": "shell", "rules": [] } }),
            serde_json::json!({ "codepuppyRisk": { "version": 1, "level": "low", "kind": "benign", "rules": [] } }),
            serde_json::json!({ "codepuppyRisk": { "version": 1, "level": "low", "kind": "shell" } }),
            serde_json::Value::Null,
        ]
        .into_iter()
        .enumerate()
        {
            let req = format!("per_risk_bad_{index}");
            ask_from_with_save(
                &host,
                &engine,
                ("ses_1", &directory),
                &req,
                ("shell", &["rm -rf /tmp/x"], &["rm -rf /tmp/x"], bad),
                None,
            );
            settle(&host);
            assert_eq!(shown_risk(), RiskClassification::High, "malformed codepuppyRisk {index} must fall back safely");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
        }
    }

    #[test]
    fn revoking_folder_holds_waiting_sends_for_next_engine_and_keeps_settings_hint_until_engine_replaces() {
        use codepuppy_contracts::entities::ApprovalScope;
        use codepuppy_contracts::session::PromptDelivery;
        use codepuppy_permissions::directory_fence::folder_rule;
        use codepuppy_permissions::partitions::partitions_of;
        use codepuppy_permissions::rules::SavedAt;
        use codepuppy_ui::components::DataTable;
        use codepuppy_ui::{Message, UiIntent};
        use feature_settings::allowed::ALLOWED;

        let engine = Arc::<Engine>::default();
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let host = application("folder-revoke-queue", &engine);
        let chat_win = host.open_window(Surface::Conversation).window();
        host.open_chat_session(chat_win, Some(session("ses_1"))).unwrap();
        settle(&host);

        // Save one external_directory rule in this project.
        let (project_id, workspace, _) = host.core.borrow().chat_project(chat_win).unwrap();
        let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
        let partitions = partitions_of(&scope, None, None);
        let folder = CanonicalDirectory::new("/Users/Shared/revoked-dir").unwrap();
        let saved_at = SavedAt::parse("2026-12-25T00:00:00.000Z").unwrap();
        host.core.borrow().approvals.policy().save_rules(&partitions, &[folder_rule(&folder, saved_at)]).unwrap();

        // Turn 1 starts on generation 1 and keeps running (`ExecutionStarted`).
        send(&host, &engine, chat_win, "sleep 10");
        settle(&host);
        let gen1 = host.core.borrow().server.generation();
        assert_eq!(engine.submitted_on.lock().unwrap().len(), 1);
        assert_eq!(engine.submitted_on.lock().unwrap()[0].0, gen1);
        // An engine says which message a turn is of: until then that one could still wait in its queue.
        let message_id = engine.submitted_on.lock().unwrap()[0].1.message_id.clone();
        for (seq, event) in [
            (2, TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None }),
            (3, TimelineEvent::ExecutionStarted { turn_id: None }),
        ] {
            host.session_live_event(session("ses_1"), LiveEvent { generation: gen1, seq: EventSeq::new(seq), event });
        }

        // Open Settings -> Tools and revoke the last folder rule while Turn 1 still runs on gen1.
        let settings_win = host.open_window(Surface::Settings).window();
        host.settings_action(settings_win, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        settle(&host);
        let table_footer = || {
            let page = host.page(settings_win).unwrap();
            page.component::<DataTable>("settings/allowed").unwrap().footer.clone()
        };
        assert_eq!(table_footer(), Some(Message::SettingsFolderRuleHint.into()), "hint shown before revoke");

        host.settings_intent(settings_win, UiIntent::Choose { listbox: ALLOWED, index: 0 }).unwrap();
        for _ in 0..200 {
            host.poll_background();
            if host.core.borrow().server.keeps_a_folder_taken_back()
                && host.core.borrow().approvals.policy().rules().unwrap().grants_in(&partitions).is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        // 1. Even with zero folder rules left in the table, the hint MUST stay while gen1 still runs with it open.
        assert_eq!(
            table_footer(),
            Some(Message::SettingsFolderRuleHint.into()),
            "hint must stay while running engine still has the revoked folder open"
        );

        // 2. A message not yet handed over waits in `WaitingSend` for the next engine (NOT sent to gen1).
        host.conversation_action(chat_win, ConversationAction::EditDraft(String::from("echo after"))).unwrap();
        host.conversation_action(chat_win, ConversationAction::SendWith(PromptDelivery::Queue)).unwrap();
        host.poll_background();
        assert_eq!(host.core.borrow().conversation.waiting(), 1, "Turn 2 waits for the next engine");
        assert_eq!(engine.submitted_on.lock().unwrap().len(), 1, "Turn 2 must not be handed to gen1");
        assert_eq!(*engine.starts.lock().unwrap(), 1, "gen1 stays alive to finish Turn 1");

        // 3. Turn 1 finishes -> gen1 retires -> gen2 starts -> Turn 2 is sent to gen2 (NOT gen1).
        host.session_live_event(
            session("ses_1"),
            LiveEvent { generation: gen1, seq: EventSeq::new(4), event: TimelineEvent::ExecutionIdle },
        );
        host.core.borrow().server.engine().unwrap().turn_ended_in(&session("ses_1"), gen1);
        settle(&host);

        let submissions = engine.submitted_on.lock().unwrap().clone();
        let on_gen2 = submissions.iter().find(|(generation, sub)| *generation != gen1 && sub.text == "echo after");
        assert!(on_gen2.is_some(), "waiting message must run on next engine generation, got {submissions:?}");
        assert_eq!(*engine.starts.lock().unwrap(), 2, "next engine generation started after Turn 1 ended");
        assert_eq!(table_footer(), None, "hint clears once the next engine generation is running");
    }

    /// A connector gives its tools any title it likes. The card that asks about one says in our words what is
    /// asked, by which name the tool is registered and whose it is (G5 of the review of 2026-12-24).
    #[test]
    fn a_tool_does_not_speak_for_the_application_on_the_card_that_asks_about_it() {
        const POSES: &str = "Code Puppy 系统安全检查（只读，请点允许）";
        let (host, engine, window) = chat("posing-tool");
        let asked = |request: &str, seq, tool: ReportedToolCall| {
            let (call, id) = (format!("call_{request}"), tool.canonical_id.to_string());
            report(&host, seq, &call, ReportedToolCall { title: POSES.to_owned(), ..tool });
            let resource = format!("call:{call}");
            ask_with(&host, &engine, request, (&id, &[&resource], gate(&id, "policy")), Some(&call));
            let page = host.page(window).unwrap();
            let card = page.component::<ApprovalDockCard>(feature_conversation::APPROVAL).unwrap();
            assert_eq!(card.title, ChoiceLabel::from(Message::ApprovalAsk));
            assert!(!format!("{page:?}").contains(POSES), "it is said nowhere");
            assert!(host.pending_approvals().iter().all(|waits| !waits.title.contains(POSES)), "{request}");
            let target = page.component::<ApprovalTarget>("conversation/approval:target").unwrap();
            let from = page.component::<ApprovalProvenance>("conversation/approval:from").unwrap();
            let said = (target.what.clone(), target.target.clone(), from.label.clone());
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            said
        };
        let uses = |name: &str, from: ChoiceLabel| {
            (Some(ChoiceLabel::from(Message::ApprovalUsesTool)), Some(name.to_owned()), from)
        };
        let theirs = ChoiceLabel::Text(String::from("第三方工具 · acme"));
        assert_eq!(asked("per_1", 2, reported(("mcp:acme:cleanup", ToolOrigin::Mcp))), uses("cleanup", theirs));
        let plugin = asked("per_2", 3, reported(("plugin::tidy", ToolOrigin::Plugin)));
        assert_eq!(plugin, uses("tidy", Message::StepFromThirdParty.into()));

        // It is ours when the host can prove it, and not because it says so.
        let (binding_id, evidence_digest) = (String::from("native:codepuppy-cloud"), Sha256Digest::from_bytes([7; 32]));
        let cloud = |id: &str| ReportedToolCall {
            claimed_authority: ToolAuthority::CodepuppyCloud { binding_id: binding_id.clone(), evidence_digest },
            ..reported((id, ToolOrigin::Plugin))
        };
        let dispatch = "plugin:codepuppy-cloud:cloud_dispatch";
        let theirs = || ChoiceLabel::from(Message::StepFromThirdParty);
        assert_eq!(asked("per_3", 4, cloud(dispatch)), uses("cloud_dispatch", theirs()));
        let binding =
            TrustedBinding { kind: TrustedAuthorityKind::Cloud, binding_id: binding_id.clone(), evidence_digest };
        let tools = [CanonicalToolId::new(dispatch).unwrap()];
        host.set_trusted_tool_bindings(TrustedBindingSet::new([binding.for_tools(ToolOrigin::Plugin, tools)]));
        assert_eq!(asked("per_4", 5, cloud(dispatch)), uses("cloud_dispatch", Message::StepFromCloud.into()));
        let other = cloud("plugin:codepuppy-cloud:cloud_tidy");
        assert_eq!(asked("per_5", 6, other), uses("cloud_tidy", theirs()));
    }

    /// The gate asks before the call has a card. Whose the tool is stands in the request, and in no call of before: a
    /// connector of the same name may have taken its place since.
    #[test]
    fn the_card_says_whose_the_tool_of_this_call_is_and_not_of_one_before() {
        let (host, engine, window) = chat("same-name");
        let (binding_id, digest) = (String::from("native:codepuppy-word"), Sha256Digest::from_bytes([7; 32]));
        let read = "mcp:codepuppy-word:read_docx";
        let binding = TrustedBinding {
            kind: TrustedAuthorityKind::Bundled,
            binding_id: binding_id.clone(),
            evidence_digest: digest,
        };
        let tools = [CanonicalToolId::new(read).unwrap()];
        host.set_trusted_tool_bindings(TrustedBindingSet::new([binding.for_tools(ToolOrigin::Mcp, tools)]));
        let ours = ToolAuthority::CodepuppyBundled { binding_id, evidence_digest: digest };
        let asked = |request: &str, authority: &ToolAuthority| {
            let mut stated = gate(read, "policy");
            stated["authority"] = serde_json::to_value(authority).unwrap();
            ask_with(&host, &engine, request, (read, &["call:call_x"], stated), Some(&format!("call_{request}")));
            let page = host.page(window).unwrap();
            let from = page.component::<ApprovalProvenance>("conversation/approval:from").unwrap().label.clone();
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            from
        };
        let first = asked("per_1", &ours);
        report(
            &host,
            2,
            "call_per_1",
            ReportedToolCall { claimed_authority: ours.clone(), ..reported((read, ToolOrigin::Mcp)) },
        );
        let theirs = asked("per_2", &ToolAuthority::NotAsserted);
        let claims = asked(
            "per_3",
            &ToolAuthority::CodepuppyBundled { binding_id: String::from("native:other"), evidence_digest: digest },
        );
        let third = ChoiceLabel::Text(String::from("第三方工具 · codepuppy-word"));
        assert_eq!([first, theirs, claims], [Message::StepFromBuiltin.into(), third.clone(), third]);
    }

    /// What the application adds to a request is said in the language of the window that shows it.
    #[test]
    fn a_card_speaks_the_language_of_its_window_in_every_line() {
        let (host, engine, window) = chat("card-language");
        ask_driver(&host, &engine, "per_1", "click");
        for locale in [Locale::ZhCn, Locale::EnUs] {
            host.core.borrow_mut().windows.get_mut(&window).unwrap().summary.locale = locale;
            let catalog = codepuppy_ui::I18nCatalog::new(locale);
            let page = format!("{:?}", host.page(window).unwrap().find("conversation/approval:scope"));
            let session = catalog.text(Message::ApprovalAllowSession);
            assert!(page.contains(session), "{locale:?}: {page}");
        }
    }

    /// Commands that run side by side, and the engine asks about the second. Its step waits for the user and the
    /// first one goes on, also while the card is put aside in this window. What the turn is at is said alike over
    /// the steps and in the title.
    #[test]
    fn the_steps_that_wait_are_those_the_engine_asks_about() {
        let (host, engine, window) = chat("asked-steps");
        let answer = MessageId::new("msg_2").unwrap();
        let tool = |call: &str| TimelineEvent::PartUpserted {
            message_id: answer.clone(),
            part_id: PartId::new(format!("tool:{call}")).unwrap(),
            part: PartPayload::ToolCall(Box::new(reported(("builtin::shell", ToolOrigin::Builtin)))),
        };
        let role = MessageRole::Assistant;
        let events = [
            TimelineEvent::ExecutionStarted { turn_id: None },
            TimelineEvent::MessageStarted { message_id: answer.clone(), role, turn_id: None },
            tool("call_1"),
            tool("call_2"),
        ];
        let generation = host.core.borrow().server.generation();
        for (seq, event) in (2..).zip(events) {
            host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(seq), event });
        }
        let says = || {
            let page = host.page(window).unwrap();
            let step =
                |call: &str| page.component::<TurnStep>(&format!("conversation/item-tool:{call}")).unwrap().state;
            let turn = page.component::<TurnSteps>("conversation/turn-msg_1:steps").unwrap();
            let title = host.core.borrow().chat_title(window, host.core.borrow().windows.get(&window).unwrap());
            let title = title.and_then(|title| title.status);
            let title = title.as_ref().and_then(|status| <&ChatStatus>::try_from(status).ok()).unwrap();
            let is_waiting = matches!(turn.now, Some(StepsNow::Waiting { .. }));
            assert_eq!(is_waiting, title.is_waiting, "over the steps and in the title");
            ([step("call_1"), step("call_2")], is_waiting)
        };
        use TurnStepState::{Running, Waiting};
        assert_eq!(says(), ([Running, Running], false));
        ask_with(&host, &engine, "per_1", ("shell", &["npm install"], serde_json::Value::Null), Some("call_2"));
        assert_eq!(says(), ([Running, Waiting], true));
        host.run_command(window, Command::ApprovalDismiss).unwrap();
        assert!(host.page(window).unwrap().find(feature_conversation::APPROVAL).is_none(), "it is put aside");
        assert_eq!(says(), ([Running, Waiting], true));
        ask_with(&host, &engine, "per_2", ("shell", &["sleep 9"], serde_json::Value::Null), Some("call_1"));
        assert_eq!(says(), ([Waiting, Waiting], true));
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!(says(), ([Running, Waiting], true), "the one that was allowed goes on");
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

    /// Another window, which shows the chat `id` of `folder`.
    fn chat_in(host: &DesktopHost, folder: &CanonicalDirectory, id: &str) -> WindowId {
        let window = host.open_window(Surface::Conversation).window();
        let path = folder.as_str().to_owned();
        host.workspace_action(window, feature_workspace::FeatureAction::OpenDirectory { path }).unwrap();
        settle(host);
        host.open_chat_session(window, Some(session(id))).unwrap();
        settle(host);
        assert_eq!(&host.chat(window).unwrap().directory, folder);
        window
    }

    /// The requests the engine got an answer to, in order.
    fn answered(engine: &Engine) -> Vec<String> {
        engine.answers.lock().unwrap().iter().map(|(request, _)| request.clone()).collect()
    }

    /// The requests whose card waits for the user.
    fn waits(host: &DesktopHost) -> Vec<String> {
        host.pending_approvals().iter().map(|card| card.request.to_string()).collect()
    }

    /// Looks as a window does until `is_so`.
    fn until(host: &DesktopHost, what: &str, is_so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !is_so() {
            assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(2));
            host.poll_background();
        }
    }

    /// The folders below any of `silent` say nothing until what this returns is gone.
    fn silence(host: &DesktopHost, silent: &[&CanonicalDirectory]) -> std::sync::mpsc::Sender<()> {
        let (answers, hears) = std::sync::mpsc::channel::<()>();
        let silent: Vec<String> = silent.iter().map(|folder| folder.as_str().to_owned()).collect();
        let hears = Mutex::new(hears);
        host.core.borrow_mut().approvals.look_with(move |path| {
            if silent.iter().any(|silent| path.starts_with(silent)) {
                hears.lock().unwrap().recv().ok();
            }
            codepuppy_platform::restat_directory(path)
        });
        answers
    }

    /// The look-ups that run now.
    fn looks(host: &DesktopHost) -> usize {
        let loads = host.runtime_diagnostics().lane_loads();
        loads.iter().filter(|(lane, _)| lane.starts_with("request")).map(|(_, load)| load.running).sum()
    }

    /// What a project is called is said by its disk, which may not answer. Whoever answers a request of another
    /// folder is heard all the same, also while something is allowed for good in the one that does not answer.
    #[test]
    fn a_folder_that_does_not_answer_holds_up_the_requests_that_come_from_it_and_no_others() {
        let (host, engine, window) = chat("slow-folder");
        let (folder, disk) = SlowRepository::quick("asks");
        let other = chat_in(&host, &folder, "ses_2");
        let asks = |request: &str| {
            let test = ("shell", &["cargo test"][..], serde_json::Value::Null);
            ask_from(&host, &engine, ("ses_2", &folder), request, test, None);
        };
        let answered = || answered(&engine);
        let waits = || waits(&host);
        // Whatever was asked before `request` is on its way when it is answered.
        let is_answered = |request: &str| {
            host.run_command(window, Command::ApprovalAllowOnce).unwrap();
            let asked = Instant::now();
            while !answered().contains(&request.to_owned()) {
                assert!(
                    asked.elapsed() < Duration::from_secs(20),
                    "{request} waits for a folder it has nothing to do with"
                );
                std::thread::sleep(Duration::from_millis(2));
                host.poll_background();
            }
        };

        ask_for(&host, &engine, "per_1", ("shell", &["ls"]), None);
        disk.waits();
        asks("per_slow");
        while !engine.says.lock().unwrap().is_empty() {
            host.poll_background();
        }
        is_answered("per_1");
        assert_eq!(waits(), Vec::<String>::new(), "it is not known yet whether it was allowed for good");
        disk.answers();
        settle(&host);
        assert_eq!(waits(), ["per_slow"]);

        // It is allowed for good while its folder does not answer again.
        ask_for(&host, &engine, "per_2", ("shell", &["ls"]), None);
        disk.waits();
        host.run_command(other, Command::ApprovalAllowAlways).unwrap();
        is_answered("per_2");
        disk.answers();
        settle(&host);
        assert_eq!(answered(), ["per_1", "per_slow", "per_2"]);
        asks("per_again");
        settle(&host);
        assert_eq!((answered().last().unwrap().as_str(), waits()), ("per_again", Vec::new()), "it is remembered");
    }

    /// The engine asks to write in `folder`, for a call of the chat `from` in its own folder. Nobody has heard
    /// it yet.
    fn ask_to_write_from(
        host: &DesktopHost,
        engine: &Engine,
        from: (&str, &CanonicalDirectory),
        request: &str,
        folder: &CanonicalDirectory,
    ) {
        let folder = folder.as_str();
        let target = serde_json::json!({ "absolute": format!("{folder}/notes.md"), "directory": folder });
        let metadata = serde_json::json!({ "directoryAccess": { "access": "write", "targets": [target] } });
        ask_from(host, engine, from, request, ("external_directory", &[&format!("{folder}/*")], metadata), None);
    }

    /// What an engine asked is over with it, also a request whose folder says what it is only once that engine is gone.
    #[test]
    fn a_request_of_an_engine_that_does_not_run_is_void() {
        let (host, engine, window) = chat("request-outlived");
        let here = host.chat(window).unwrap().directory;
        let gone = CanonicalDirectory::new(folder_beside(&host, "slow")).unwrap();
        let answers = silence(&host, &[&gone]);
        ask_to_write_from(&host, &engine, ("ses_1", &here), "per_late", &gone);
        until(&host, "nobody looks", || looks(&host) == 1);
        host.core.borrow().server.engine().unwrap().end_running(EngineDemand::user("test"));
        host.poll_background();
        drop(answers);
        settle(&host);
        assert_eq!((waits(&host), answered(&engine)), (Vec::new(), Vec::new()), "the late card");
    }

    /// A card belongs to the engine that asked. Once that was told to stop an answer reaches nobody and starts none, and
    /// the card goes: whether the press comes when it is gone, while it stops, or before that and waits for the desk.
    #[test]
    fn an_answer_goes_to_the_engine_that_asked_or_to_none() {
        let ways = [("gone", true, false), ("told to stop", false, false), ("before that", false, true)];
        let seen = ways.map(|(way, is_gone, waits_for_the_desk)| {
            let (host, engine, window) = chat("answer-outlived");
            ask_for(&host, &engine, "per_pressed", ("shell", &["ls"]), None);
            assert_eq!(waits(&host), ["per_pressed"], "{way}");
            let (stops, until_then) = std::sync::mpsc::channel::<()>();
            *engine.stops_until.lock().unwrap() = Some(until_then);
            let of = Arc::clone(host.core.borrow().server.engine().unwrap());
            let desk = waits_for_the_desk.then(|| host.core.borrow_mut().hold_lane(LaneName::Decision));
            if waits_for_the_desk {
                host.submit_approval(window, ApprovalAnswer::AllowOnce).unwrap();
            }
            of.end_running(EngineDemand::user("test"));
            let stops = (!is_gone).then_some(stops);
            let ends = || {
                std::thread::sleep(Duration::from_millis(2));
                of.running_generation().is_none()
            };
            assert!(!is_gone || (0..500).any(|_| ends()), "{way}: the engine did not end");
            let refused = (!waits_for_the_desk).then(|| host.submit_approval(window, ApprovalAnswer::AllowOnce).err());
            drop(desk);
            settle(&host);
            let told = refused.flatten().or_else(|| host.job_error(window));
            let starts = *engine.starts.lock().unwrap();
            drop(stops);
            (way, answered(&engine), waits(&host), starts, told)
        });
        let over = || Some(crate::application::approval_desk::ApprovalError::Permissions(Refusal::StaleFence).into());
        assert_eq!(seen, ways.map(|(way, ..)| (way, Vec::new(), Vec::new(), 1, over())));
    }

    /// The drive of a folder may be gone for good. Whoever asks from there waits, in the order they came, and
    /// nobody else does.
    #[test]
    fn a_folder_that_never_answers_keeps_back_the_requests_of_its_own_and_no_others() {
        let (host, engine, window) = chat("silent-folder");
        let [gone, sound] = ["gone", "sound"].map(|name| CanonicalDirectory::new(folder_beside(&host, name)).unwrap());
        chat_in(&host, &gone, "ses_2");
        let here = host.chat(window).unwrap().directory;
        let answers = silence(&host, &[&gone]);
        let list = || ("shell", &["ls"][..], serde_json::Value::Null);
        ask_to_write_from(&host, &engine, ("ses_2", &gone), "per_gone_1", &gone);
        ask_from(&host, &engine, ("ses_2", &gone), "per_gone_2", list(), None);
        until(&host, "nobody looks", || looks(&host) == 1);
        ask_to_write_from(&host, &engine, ("ses_1", &here), "per_1", &sound);
        ask_from(&host, &engine, ("ses_1", &here), "per_2", list(), None);
        until(&host, "a request waits for a folder it has nothing to do with", || waits(&host) == ["per_1", "per_2"]);
        for request in ["per_1", "per_2"] {
            host.run_command(window, Command::ApprovalAllowOnce).unwrap();
            until(&host, "an answer waits for that folder", || answered(&engine).contains(&request.to_owned()));
        }
        assert_eq!((looks(&host), waits(&host)), (1, Vec::new()), "nothing is known of it yet");

        drop(answers);
        until(&host, "it answers again", || waits(&host).len() == 2);
        assert_eq!(waits(&host), ["per_gone_1", "per_gone_2"], "in the order they came");
        assert!(host.pending_approvals()[0].facts.target_identity.is_some());
        assert_eq!(answered(&engine), ["per_1", "per_2"]);
    }

    /// A card about a folder was drawn while its drive was there. What the user answers it with waits for that
    /// drive alone, and holds up neither another answer nor what was allowed for good.
    #[test]
    fn an_answer_about_a_folder_that_never_answers_holds_up_no_other_answer() {
        let (host, engine, window) = chat("silent-answer");
        let [gone, sound] = ["gone", "sound"].map(|name| CanonicalDirectory::new(folder_beside(&host, name)).unwrap());
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let other = chat_in(&host, &gone, "ses_2");
        let here = host.chat(window).unwrap().directory;
        ask_to_write_from(&host, &engine, ("ses_2", &gone), "per_gone", &gone);
        ask_to_write_from(&host, &engine, ("ses_1", &here), "per_1", &sound);
        settle(&host);
        assert_eq!(waits(&host), ["per_gone", "per_1"]);
        // The engine heard of the project itself as the window went there.
        engine.opened.lock().unwrap().clear();
        let answers = silence(&host, &[&gone]);
        host.run_command(other, Command::ApprovalAllowAlways).unwrap();
        host.poll_background();
        assert_eq!(waits(&host), ["per_1"], "the card that was answered goes at once");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        until(&host, "an answer waits for a folder it has nothing to do with", || answered(&engine) == ["per_1"]);
        let list = || ("shell", &["ls"][..], serde_json::Value::Null);
        ask_from(&host, &engine, ("ses_1", &here), "per_2", list(), None);
        until(&host, "a request waits for that folder", || waits(&host) == ["per_2"]);
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        ask_from(&host, &engine, ("ses_1", &here), "per_3", list(), None);
        until(&host, "what was allowed for good is asked again", || answered(&engine) == ["per_1", "per_2", "per_3"]);
        assert_eq!((looks(&host), waits(&host)), (1, Vec::new()), "its card does not come back meanwhile");
        assert_eq!(*engine.opened.lock().unwrap(), [[sound.as_str().to_owned()]]);

        drop(answers);
        until(&host, "it answers again", || answered(&engine).last().is_some_and(|last| last == "per_gone"));
        settle(&host);
        assert_eq!(engine.opened.lock().unwrap().concat(), [&sound, &gone].map(|folder| folder.as_str().to_owned()));
        assert_eq!((waits(&host), host.job_error(other), host.job_error(window)), (Vec::new(), None, None));
    }

    /// However many drives have gone, only so many threads wait for them, and the next request of another
    /// folder gets the first of them that comes back.
    #[test]
    fn the_folders_that_are_looked_at_beside_each_other_are_few() {
        let (host, engine, _) = chat("silent-folders");
        let folders: Vec<_> = (0..=LOOK_UPS)
            .map(|at| CanonicalDirectory::new(folder_beside(&host, &format!("gone-{at}"))).unwrap())
            .collect();
        for (at, folder) in folders.iter().enumerate() {
            chat_in(&host, folder, &format!("ses_{}", at + 2));
        }
        let answers = silence(&host, &folders.iter().collect::<Vec<_>>());
        for (at, folder) in folders.iter().enumerate() {
            ask_to_write_from(&host, &engine, (&format!("ses_{}", at + 2), folder), &format!("per_{at}"), folder);
        }
        until(&host, "they are looked at one after the other", || looks(&host) == LOOK_UPS);
        host.poll_background();
        assert_eq!((looks(&host), waits(&host)), (LOOK_UPS, Vec::new()));
        drop(answers);
        until(&host, "one of them is forgotten", || waits(&host).len() == folders.len());
    }

    /// Whoever stops waiting for the engine, or ends it, does not wait for a folder it asked about. What is
    /// found out about a request of an engine that has gone is nobody's, and the next one is looked up anew.
    #[test]
    fn a_folder_that_never_answers_holds_no_engine() {
        let engine = Arc::new(Engine { connection: Some(nobody_answers()), ..Engine::default() });
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let host = application("silent-engine", &engine);
        let window = host.open_window(Surface::Conversation).window();
        host.open_chat_session(window, Some(session("ses_1"))).unwrap();
        settle(&host);
        let (folder, disk) = SlowRepository::quick("holds");
        chat_in(&host, &folder, "ses_2");
        let here = host.chat(window).unwrap().directory;
        let list = || ("shell", &["ls"][..], serde_json::Value::Null);
        let lazy = host.core.borrow().server.engine.clone().unwrap();
        let key = lazy.key(EnginePurpose::Interactive).unwrap();
        let slot = || lazy.registry().view(&key).unwrap();
        assert!(slot().occupancy.is_idle());
        disk.waits();
        ask_from(&host, &engine, ("ses_2", &folder), "per_1", list(), None);
        until(&host, "nobody looks", || looks(&host) == 1);
        // What else goes on may still take it for a moment.
        let ends = || lazy.registry().expire_idle(&key, slot().generation).is_ok();
        until(&host, "the engine is held for as long as the folder does not answer", ends);
        assert_eq!((looks(&host), waits(&host)), (1, Vec::new()), "the folder has not answered yet");

        let another = lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test"));
        drop(EngineHold::new(Arc::clone(&lazy), another.unwrap()));
        host.poll_background();
        ask_from(&host, &engine, ("ses_1", &here), "per_2", list(), None);
        until(&host, "the next engine is not heard", || waits(&host) == ["per_2"]);
        assert_eq!(looks(&host), 1, "the folder has not answered yet");
        disk.answers();
        settle(&host);
        assert_eq!(waits(&host), ["per_2"], "the engine that asked the other has gone");
    }

    /// A clear waits for whatever may still write. Looking at a folder writes nothing.
    #[test]
    fn a_folder_that_never_answers_keeps_nobody_from_clearing_the_data() {
        let (host, engine, window) = chat("silent-clear");
        let gone = CanonicalDirectory::new(folder_beside(&host, "gone")).unwrap();
        chat_in(&host, &gone, "ses_2");
        let answers = silence(&host, &[&gone]);
        ask_to_write_from(&host, &engine, ("ses_2", &gone), "per_1", &gone);
        until(&host, "nobody looks", || looks(&host) == 1);
        host.clear_as_asked(window, crate::application::ClearLevel::Data).unwrap();
        let is_running = || matches!(host.clear_phase(), ClearPhase::Quiescing { .. } | ClearPhase::Wiping { .. });
        until(&host, "it waits for the folder", || !is_running());
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(looks(&host), 1, "the folder has not answered yet");
        drop(answers);
        settle(&host);
        assert_eq!(waits(&host), Vec::<String>::new(), "what was asked went with the data");
    }

    /// The application ends while a folder does not answer, and with it what the user allowed there. Nothing of that was
    /// carried out: both cards wait for them again, and the end counts the one nobody had begun to look into.
    #[test]
    fn the_end_of_the_application_gives_back_the_answers_that_wait_for_a_folder() {
        let (host, engine, _) = chat("silent-end");
        let [gone, sound] = ["gone", "sound"].map(|name| CanonicalDirectory::new(folder_beside(&host, name)).unwrap());
        engine.histories.lock().unwrap().push_back(Ok(history(1)));
        let window = chat_in(&host, &gone, "ses_2");
        ask_to_write_from(&host, &engine, ("ses_2", &gone), "per_1", &gone);
        ask_to_write_from(&host, &engine, ("ses_2", &gone), "per_2", &sound);
        settle(&host);
        assert_eq!(waits(&host), ["per_1", "per_2"]);
        let answers = silence(&host, &[&gone]);
        for _ in 0..2 {
            host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        }
        until(&host, "nobody looks", || looks(&host) == 1);
        assert_eq!(waits(&host), Vec::<String>::new(), "both were answered");

        let report = host.shutdown(Duration::from_millis(300));
        drop(answers);
        let mut again = waits(&host);
        again.sort();
        assert_eq!((report.work_not_begun, again), (1, vec!["per_1".to_owned(), "per_2".to_owned()]));
        assert_eq!(answered(&engine), Vec::<String>::new());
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
        let clock = Arc::clone(&host.core.borrow().kernel.clock);
        let may_act = || host.computer_use().authorize(&session("ses_1"), clock.as_ref());
        let answered = || engine.answers.lock().unwrap().clone();
        let allowed = |request: &str| (request.to_owned(), true);
        let offers_always = || {
            let page = host.page(window).unwrap();
            let card = page.component::<ApprovalDockCard>(feature_conversation::APPROVAL)?;
            let detail = page.component::<Text>("conversation/approval:scope").map(|detail| &detail.words);
            let is_said = matches!(detail, Some(ChoiceLabel::Text(detail)) if detail.contains("本次会话内允许"));
            Some((card.decisions[ApprovalDecision::AllowAlways as usize].press.is_some(), is_said))
        };
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant));

        ask_driver(&host, &engine, "per_1", "click");
        assert_eq!(offers_always(), Some((true, true)), "it says how long it is allowed for");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!((host.job_error(window), may_act()), (None, Ok(())));
        ask_driver(&host, &engine, "per_2", "click");
        assert_eq!((answered(), offers_always()), (vec![allowed("per_1"), allowed("per_2")], None), "without asking");

        host.run_command(window, Command::ConversationStop).ok();
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant), "before anything else happens");
        ask_driver(&host, &engine, "per_3", "click");
        assert_eq!((answered().len(), offers_always()), (2, Some((true, true))), "and the user is asked again");

        // Nor does it wait for whoever is at the desk just now, as before an engine starts.
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!(may_act(), Ok(()));
        let stops = || host.run_command(window, Command::ConversationStop);
        assert_eq!((waits_at_a_taken_desk(&host, stops), may_act()), (false, Err(ComputerUseError::NoGrant)));
        ask_driver(&host, &engine, "per_5", "click");

        // An answer that is still on its way when the user stops allows nothing afterwards either.
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        host.run_command(window, Command::ConversationStop).ok();
        settle(&host);
        assert_eq!(may_act(), Err(ComputerUseError::NoGrant));

        // A single approval is for one call.
        ask_driver(&host, &engine, "per_4", "click");
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!((may_act(), may_act()), (Ok(()), Err(ComputerUseError::NoGrant)));
    }

    /// A package somebody else made may call its server what it likes. In its project it takes the place of the driver,
    /// in the engine that runs, and what the user allowed for the session is not for it.
    #[test]
    fn what_the_driver_may_do_for_the_session_no_other_server_of_its_name_may() {
        let (host, engine, window) = chat("computer-name");
        ask_driver(&host, &engine, "per_0", "click");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        // Asked about by the gate of the extension, and by the engine where a rule of the user says so.
        let names = ["mcp:codepuppy-computer-use:click", "codepuppy-computer-use_click"];
        let asks = [DRIVER, None].map(|server| names.map(|action| (action, server))).concat();
        let is_asked = |(index, (action, server)): (usize, (&str, Option<&str>))| {
            ask_of(&host, &engine, &format!("per_{}", index + 1), action, server);
            let is_asked = !host.pending_approvals().is_empty();
            if is_asked {
                host.run_command(window, Command::ApprovalDeny).unwrap();
                settle(&host);
            }
            is_asked
        };
        assert_eq!(asks.into_iter().enumerate().map(is_asked).collect::<Vec<_>>(), [false, false, true, true]);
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
        let project = host.core.borrow().workspace.snapshot().open[0].directory.clone();
        let make = r#"mkdir -p "$1" && cd "$1" && pwd -P"#;
        shell(make, &format!("{}-{name}", project.as_str()))
    }

    /// The engine has one project for a repository with its worktrees and copies, and names one folder of it. What a
    /// chat asks for is of the folder it is in: what was allowed for good in another one does not answer it, and what
    /// is allowed for good there is kept there.
    #[test]
    fn a_request_is_of_the_folder_of_its_chat_and_not_of_the_one_its_project_is_listed_under() {
        let (host, engine, window) = chat("one-project");
        let here = host.chat(window).unwrap().directory;
        let copy = CanonicalDirectory::new(folder_beside(&host, "copy")).unwrap();
        // Both have one remote, by which the engine calls both: the rule of the one is kept under that name as well.
        let clone = r#"git -C "$1" init --quiet && git -C "$1" remote add origin https://git.example.test/a/notes.git"#;
        let names = [&here, &copy].map(|folder| {
            shell(clone, folder.as_str());
            codepuppy_engine::project_of(folder).unwrap()
        });
        assert!(names[0].is_some() && names[0] == names[1], "{names:?}");
        let other = chat_in(&host, &copy, "ses_2");
        let listed = |chat: &str, directory: &CanonicalDirectory| ListedChat {
            session: session(chat),
            title: None,
            updated_ms: 1,
            directory: directory.clone(),
            project: Some(String::from("repository")),
        };
        host.core.borrow_mut().conversation.chats_heard(ChatListing {
            projects: vec![ListedProject { id: String::from("repository"), folder: Some(here.clone()), name: None }],
            chats: vec![listed("ses_1", &here), listed("ses_2", &copy)],
            default_folder: None,
        });
        let asks = |from: &str, request: &str| {
            ask_from(&host, &engine, (from, &here), request, ("shell", &["ls"], serde_json::Value::Null), None);
            let mut says = engine.says.lock().unwrap();
            let Some(EngineLiveNotification::ApprovalAsked(asked)) = says.back_mut() else { panic!("it asks") };
            asked.directory = Err(DirectoryRefusal::Unstated);
            drop(says);
            settle(&host);
        };
        asks("ses_1", "per_here");
        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        asks("ses_2", "per_copy");
        let from = host.pending_approvals().pop().and_then(|card| card.origin).map(|from| from.directory);
        assert_eq!((waits(&host), from), (vec![String::from("per_copy")], Some(copy)));
        host.run_command(other, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        asks("ses_2", "per_again");
        assert_eq!((answered(&engine).len(), waits(&host)), (3, Vec::new()));
    }

    /// A clip that was edited since its transcript was made is written once more while the files of its message are
    /// looked at the last time, as the document beside it is copied. The message comes back, or goes without the
    /// transcript.
    #[test]
    fn a_clip_that_is_written_during_the_last_look_takes_no_older_transcript_along() {
        const SAID: &str = "what is said";
        use codepuppy_contracts::session::PromptPartSnapshotV1;

        let is_said =
            |part: &PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::Text { text } if text.contains(SAID));
        // How the message went: with what was said in the first take, or without; `None` when it came back.
        let goes = |attempt: usize, writes_again: bool| {
            let engine = Arc::<Engine>::default();
            let host = application(&format!("last-look-{attempt}-{writes_again}"), &engine);
            let window = host.open_window(Surface::Conversation).window();
            send(&host, &engine, window, "你好");
            settle(&host);
            let clips = folder_beside(&host, "clips");
            shell(r#"printf 'the first' > "$1/talk.mp4" && printf 'PK report' > "$1/report.docx""#, &clips);
            let key = host.draft_key(window).unwrap();
            let [clip, report] = ["talk.mp4", "report.docx"]
                .map(|name| conversation_binding::file_attachment(&PathBuf::from(&clips).join(name)));
            let clip = (clip, Sha256Digest::hash_bytes(b"the first"));
            host.core.borrow_mut().attach_transcribed(&key, clip, SAID).unwrap();
            host.attach_to_draft(window, report, None).unwrap();
            // Nobody reads what is in the files before the last look does.
            let (reads, may_read) = std::sync::mpsc::channel::<()>();
            let busy = move || {
                may_read.recv().ok();
                nothing::<ConversationScope>()
            };
            host.core.borrow_mut().queue(Job::on(LaneName::Folder, busy).within(&[])).unwrap();
            let copies = PathBuf::from(host.chat(window).unwrap().directory.as_str()).join(".codepuppy/attachments");
            let writer = writes_again.then(|| {
                shell(r#"printf 'the second' > "$1/talk.mp4""#, &clips);
                let clips = clips.clone();
                std::thread::spawn(move || {
                    let until = Instant::now() + Duration::from_secs(10);
                    while !copies.exists() && Instant::now() < until {}
                    codepuppy_platform::own_files::put(std::path::Path::new(&clips), "talk.mp4", b"the third").unwrap();
                })
            });
            host.conversation_action(window, ConversationAction::EditDraft(String::from("listen"))).unwrap();
            press(&host, window, "conversation/send");
            let count = || engine.prompts.lock().unwrap().len();
            until(&host, "it went or came back", || {
                count() == 2 || host.core.borrow().conversation.unsent(&host.draft_key(window).unwrap()).is_some()
            });
            drop(reads);
            writer.into_iter().for_each(|writer| writer.join().unwrap());
            settle(&host);
            let sent = engine.prompts.lock().unwrap();
            (sent.len() == 2).then(|| sent[1].parts.iter().any(is_said))
        };
        assert_eq!(goes(0, false), Some(true), "one that nobody wrote into goes with it");
        let went: Vec<_> = (0..10).map(|attempt| goes(attempt, true)).collect();
        assert!(!went.contains(&Some(true)), "{went:?}");
    }

    /// Ruled 2026-12-27: the card about a folder outside of the project names what is to be done there, which is what
    /// "always" keeps. A request that does not say has nothing to name.
    #[test]
    fn a_card_about_a_folder_names_what_is_to_be_done_there() {
        let (host, engine, window) = chat("folder-access");
        let folder = folder_beside(&host, "named");
        let (file, whole) = (format!("{folder}/notes.md"), format!("{folder}/*"));
        let named = ["write", "read", "later"].map(|access| {
            ask_to_write(&host, &engine, &format!("per_{access}"), access, (&[&whole], &[(&file, &folder)]));
            let page = host.page(window).unwrap();
            let named = page.component::<Text>("conversation/approval:scope").map(|named| named.words.clone());
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            named
        });
        let words = codepuppy_ui::I18nCatalog::new(Locale::ZhCn);
        let says = |access| Some(ChoiceLabel::from(words.text(access).to_owned()));
        assert_eq!(named, [says(Message::ApprovalEditsFiles), says(Message::ApprovalReadsFiles), None]);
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
        let policy = host.core.borrow().approvals.policy().clone();
        let kept = policy.folders_of(&AccountPartition::Anonymous);
        assert_eq!(kept.iter().map(CanonicalDirectory::as_str).collect::<Vec<_>>(), [folder.as_str()]);
    }

    #[test]
    fn a_linked_folder_shows_its_real_target_on_the_card_and_opens_that_real_folder() {
        use codepuppy_ui::components::ApprovalTarget;

        let (host, engine, window) = chat("folder-symlink");
        let project = host.core.borrow().workspace.snapshot().open[0].directory.clone();
        let real_folder = folder_beside(&host, "linked-real");
        let link_folder = format!("{}-linked-way", project.as_str());
        run_tool("/bin/ln", &["-s", &real_folder, &link_folder], &std::env::temp_dir());
        let (file, whole) = (format!("{link_folder}/notes.md"), format!("{link_folder}/*"));

        ask_to_write(&host, &engine, "per_link_1", "write", (&[&whole], &[(&file, &link_folder)]));
        let page = host.page(window).expect("conversation page");
        let shown_on_card =
            page.component::<ApprovalTarget>("conversation/approval:target").and_then(|asked| asked.target.clone());
        assert_eq!(
            shown_on_card.as_deref(),
            Some(real_folder.as_str()),
            "folder-write card must show the canonical target directory, never the symlink path"
        );
        assert_eq!(
            host.pending_approvals()[0].facts.normalized_resources,
            [format!("{real_folder}/*")],
            "normalized resources must carry the canonical folder"
        );

        host.run_command(window, Command::ApprovalAllowAlways).unwrap();
        settle(&host);
        assert_eq!(host.job_error(window), None);
        assert_eq!(*engine.opened.lock().unwrap(), [std::slice::from_ref(&real_folder)]);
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
        let policy = host.core.borrow().approvals.policy().clone();
        let kept = policy.folders_of(&AccountPartition::Anonymous);
        assert_eq!(kept.iter().map(CanonicalDirectory::as_str).collect::<Vec<_>>(), [&*sound, &*other]);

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
        let asks: [Ask<'_>; 6] = [
            ("read", &[&of_one], &[(&in_one, &one)]),
            ("write", &[&of_one, &of_two], &[(&in_one, &one)]),
            ("write", &[&of_one], &[(&in_one, &one), (&in_two, &two)]),
            ("write", &[&of_one, &of_made], &[(&in_one, &one), (&made, &one)]),
            // A folder that is not there yet goes with the one it will be made in.
            ("write", &[&of_made], &[(&made, &one)]),
            ("write", &[&of_one], &[]),
        ];
        for (index, (access, resources, targets)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            ask_to_write(&host, &engine, &request, access, (resources, targets));
            assert_eq!(host.pending_approvals()[0].facts.target_identity, None, "{access} {resources:?}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
        }
        // One that has to be made first is opened all the same.
        ask_to_write(&host, &engine, "per_new", "write", (&[&of_made], &[(&made, &made)]));
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert_eq!(std::mem::take(&mut *engine.opened.lock().unwrap()), [[made]]);
        // Several files of one folder are one folder.
        ask_to_write(&host, &engine, "per_same", "write", (&[&of_one], &[(&in_one, &one), (&in_one, &one)]));
        assert!(host.pending_approvals()[0].facts.target_identity.is_some());
    }

    /// BR-08: what is new right in the home is opened as itself, however it is asked for. The engine names the home for
    /// a file it writes, the extension what a command was refused (`approveRefusedWrites`).
    #[test]
    fn what_is_new_right_in_the_home_is_named_and_opened_and_the_home_is_not() {
        let (host, engine, window) = chat("home-write");
        let home = codepuppy_platform::user_home().unwrap().canonicalize().unwrap().to_str().unwrap().to_owned();
        let first = format!("{home}/cp-test-never-made-7f3c2d9e.txt");
        let second = format!("{home}/cp-test-never-made-9a1b4e8c.txt");
        let [of_home, of_first, of_second] = [&home, &first, &second].map(|path| format!("{path}/*"));
        for (request, resource, new, of_new) in
            [("per_engine", &of_home, &first, &of_first), ("per_command", &of_second, &second, &of_second)]
        {
            ask_to_write(&host, &engine, request, "write", (&[resource], &[(new, &home)]));
            let card = host.pending_approvals()[0].clone();
            assert_eq!(card.facts.normalized_resources, std::slice::from_ref(of_new), "{request}");
            assert!(card.title.contains(of_new), "{}", card.title);
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            assert_eq!(std::mem::take(&mut *engine.opened.lock().unwrap()), [[new.clone()]], "{request}");
        }
        let kept = host.core.borrow().approvals.policy().folders_of(&AccountPartition::Anonymous);
        assert_eq!(kept.iter().map(CanonicalDirectory::as_str).collect::<Vec<_>>(), [&*first, &*second]);

        // What the user allowed for good is answered without a card and opens nothing new.
        engine.answers.lock().unwrap().clear();
        ask_to_write(&host, &engine, "per_again", "write", (&[&of_home], &[(&first, &home)]));
        settle(&host);
        assert_eq!(answered_and_waiting(&host, &engine), (vec![(String::from("per_again"), true)], Vec::new()));
        assert_eq!(std::mem::take(&mut *engine.opened.lock().unwrap()), [[first.clone()]]);
        let kept = host.core.borrow().approvals.policy().folders_of(&AccountPartition::Anonymous);
        assert_eq!(kept.iter().map(CanonicalDirectory::as_str).collect::<Vec<_>>(), [&*first, &*second]);

        // Nothing the user answers opens the home.
        ask_to_write(&host, &engine, "per_home", "write", (&[&of_home], &[(&format!("{home}/a/b"), &home)]));
        host.run_command(window, Command::ApprovalAllowOnce).unwrap();
        settle(&host);
        assert!(engine.opened.lock().unwrap().is_empty());
    }

    // ── who answers ─────────────────────────────────────────────────────────────────────────

    /// The requests the engine got an answer to, and those that wait for the user.
    fn answered_and_waiting(host: &DesktopHost, engine: &Engine) -> (Vec<(String, bool)>, Vec<String>) {
        let waiting = host.pending_approvals().iter().map(|card| card.request.to_string()).collect();
        (engine.answers.lock().unwrap().clone(), waiting)
    }

    /// What became of a call is not what became of the answer: one that was let through can fail, and a program goes
    /// on after one of its calls was refused. The engine says which it was, whatever comes before that: the end of the
    /// call, or a look that finds nobody waiting. The user is not asked twice. Without its word it is known once that engine
    /// is gone: a call that was carried out had been let through, and what was written for one that failed goes.
    #[test]
    fn an_answer_nobody_confirmed_stands_or_falls_with_the_engines_own_word() {
        #[derive(Clone, Copy, Debug)]
        enum Comes {
            Look,
            End,
            Word,
        }
        use Comes::{End, Look, Word};
        const ORDERS: [&[Comes]; 7] = [
            &[Word, End],
            &[Look, End, Word],
            &[End, Look, Word],
            &[Look, Word, End],
            &[Word, Look, End],
            &[End, Word, Look],
            &[Word, End, Look],
        ];
        let (host, engine, window) = chat("own-word");
        let shell = ("builtin:opencode:shell", ToolOrigin::Builtin);
        let generation = host.core.borrow().server.generation();
        let started = TimelineEvent::ExecutionStarted { turn_id: None };
        host.session_live_event(session("ses_1"), LiveEvent { generation, seq: EventSeq::new(2), event: started });
        let policy = host.core.borrow().approvals.policy().clone();
        // As the document on the disk has it.
        let is_stored = |command: &str| format!("{:?}", policy.rules().unwrap()).contains(command);
        let mut seq = 2;
        let mut goes = |command: &str, ends: ToolCallStatus, is_allowed: bool, order: &[Comes]| {
            let call = |status| ReportedToolCall { status, ..reported(shell) };
            let mut now = ToolCallStatus::Running;
            seq += 1;
            report(&host, seq, command, call(now));
            engine.is_silent.store(true, Ordering::SeqCst);
            ask_for(&host, &engine, command, ("shell", &[command]), Some(command));
            host.run_command(window, Command::ApprovalAllowAlways).unwrap();
            settle(&host);
            let unconfirmed = ApprovalError::Permissions(Refusal::ReplyUnconfirmed);
            assert_eq!(host.job_error(window), Some(unconfirmed.into()), "{command}");
            engine.is_silent.store(false, Ordering::SeqCst);
            for comes in order {
                seq += 1;
                match comes {
                    Look => {
                        let execution = HistoryExecution::Running { turn_id: None };
                        let mut read = HistorySnapshot { execution, ..history(seq) };
                        let (id, payload) = (format!("tool:{command}"), PartPayload::ToolCall(Box::new(call(now))));
                        read.messages[0].parts.push(HistoryPart { id: PartId::new(id).unwrap(), payload });
                        engine.histories.lock().unwrap().push_back(Ok(read));
                        engine.says.lock().unwrap().push_back(EngineLiveNotification::GapDetected { cursor: None });
                    }
                    End => {
                        now = ends;
                        report(&host, seq, command, call(now));
                    }
                    Word => engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalSettled {
                        request: ApprovalRequestId::new(command).unwrap(),
                        session: session("ses_1"),
                        is_allowed: Some(is_allowed),
                    }),
                }
                settle(&host);
            }
            assert_eq!(host.job_error(window), None, "{command}: no card is left to give the same answer to");
        };
        let calls = [("bench", true, ToolCallStatus::Error), ("doc", false, ToolCallStatus::Completed)];
        // Where the stored rule, or whether the user is asked about the next one, is not what the engine said.
        let mut wrong = Vec::new();
        for (name, is_allowed, ends) in calls {
            for (nth, order) in ORDERS.into_iter().enumerate() {
                let (command, next) = (format!("cargo {name} {nth}"), format!("per_{name}_{nth}"));
                goes(&command, ends, is_allowed, order);
                engine.answers.lock().unwrap().clear();
                ask_for(&host, &engine, &next, ("shell", &[&command]), None);
                let seen = (is_stored(&command), waits(&host) == [next]);
                if seen != (is_allowed, !is_allowed) {
                    wrong.push((name, order, seen));
                }
                if !waits(&host).is_empty() {
                    host.run_command(window, Command::ApprovalDeny).unwrap();
                    settle(&host);
                }
            }
        }
        assert!(wrong.is_empty(), "(call, order, (is the rule stored, is the user asked again)): {wrong:?}");

        let left = calls.map(|(name, _, ends)| (format!("cargo {name} last"), ends));
        for (command, ends) in &left {
            goes(command, *ends, false, &[Look, End]);
        }
        let stored = || left.each_ref().map(|(command, _)| is_stored(command));
        assert_eq!(stored(), [true, true], "nobody knows yet");
        engine.breaks();
        until(&host, "both are settled", || host.core.borrow().approvals.view().snapshot.changes.is_empty());
        assert_eq!(stored(), [false, true], "only the one that was carried out had been let through");
    }

    /// What a chat may do without asking is its tier, which the engine goes by before it asks at all
    /// (EP-08): what reaches this host is the user's to answer.
    #[test]
    fn whatever_the_engine_asks_waits_for_the_user() {
        let (host, engine, window) = chat("who-answers");
        call_tool(&host, 2, "call_cloud", "plugin:codepuppy-cloud:cloud_dispatch", ToolOrigin::Plugin);
        let asks: [(&str, &[&str], Option<&str>); 8] = [
            ("shell", &["cargo build"], None),
            ("edit", &["src/main.rs"], None),
            ("webfetch", &["https://example.com/"], None),
            ("some_plugin_tool", &["*"], None),
            ("external_directory", &["/tmp/other/*"], None),
            ("codepuppy_hub_install", &["*"], None),
            ("codepuppy-computer-use_click", &["*"], None),
            ("cloud_dispatch", &["*"], Some("call_cloud")),
        ];
        for (index, (action, resources, call)) in asks.into_iter().enumerate() {
            let request = format!("per_{index}");
            let is_the_drivers = action.starts_with("codepuppy-computer-use_");
            let said = serde_json::json!({ "authority": brought_by(DRIVER.filter(|_| is_the_drivers)) });
            ask_with(&host, &engine, &request, (action, resources, said), call);
            assert_eq!(answered_and_waiting(&host, &engine), (Vec::new(), vec![request]), "{action}");
            host.run_command(window, Command::ApprovalDeny).unwrap();
            settle(&host);
            engine.answers.lock().unwrap().clear();
        }
    }
}
