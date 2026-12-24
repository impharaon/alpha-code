//! Approval use cases: the desk takes engine requests and decides presses on the background lane. The
//! connections the egress proxy holds get their cards here, and what the user allowed for good is listed
//! and taken back here (EP-11).

use codepuppy_contracts::entities::ApprovalScope;
use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
use codepuppy_permissions::partitions::{partition_of, partitions_of};
use codepuppy_permissions::rules::{CapabilityGrant, CapabilityRulesDocument, PolicyPartition};
use codepuppy_ui::{ApprovalEscapeOutcome, handle_approval_escape};
use feature_settings::SavedRuleView;

use super::approval_desk::{ApprovalAsker, CLOUD_DISPATCH, ComputerUse, EgressDesk};
use super::background::HostApply;
use super::*;
use crate::composition::local::{EngineProjects, ProjectDirectoryApprovals, protected_for_user};
use crate::windows::SavedRules;

/// What the approval desk held after its last change.
#[derive(Clone, Debug, Default)]
pub(super) struct ApprovalsView {
    pub(super) pending: Vec<PendingApproval>,
    pub(super) snapshot: codepuppy_permissions::Snapshot,
}

impl ApprovalsView {
    pub(super) fn of(desk: &ApprovalDesk) -> Self {
        Self { pending: desk.pending().to_vec(), snapshot: desk.service().snapshot().clone() }
    }

    /// The card a window shows: the oldest request of its chat that it has not collapsed.
    pub(super) fn shown_in(&self, state: &WindowState) -> Option<&PendingApproval> {
        let session = state.chat.as_ref()?.session.as_ref()?;
        let mut waiting = self.pending.iter().filter(|pending| &pending.session == session);
        waiting.find(|pending| !state.collapsed_approvals.contains(&pending.request))
    }
}

/// The approval desk of the permissions domain and the stores its decisions write.
pub(super) struct ApprovalHost {
    /// Its decisions run on the background lane.
    pub(super) desk: Arc<Mutex<ApprovalDesk>>,
    /// What the desk held after its last change, for pages and readers.
    pub(super) view: ApprovalsView,
    pub(super) journal: ApprovalDecisionJournalStore,
    pub(super) replies: Option<Arc<dyn ApprovalReplyPort>>,
    pub(super) policy: codepuppy_storage::PolicyJsonStores,
    /// Names the locations no directory-write approval may reach, as they are when one is decided.
    pub(super) protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    /// A fence advance the background lane has not accepted yet; offered again on the next poll.
    pub(super) fence_due: Option<EpochFence>,
}

/// What `document` allows in any of `partitions`, as the settings page lists it.
fn listed_rules(document: &CapabilityRulesDocument, partitions: &[PolicyPartition]) -> Vec<SavedRuleView> {
    let view =
        |grant: &CapabilityGrant| SavedRuleView { action: grant.action.clone(), resource: grant.resource.clone() };
    document.grants_in(partitions).into_iter().map(view).collect()
}

impl HostCore {
    pub(super) fn desk(&self) -> MutexGuard<'_, ApprovalDesk> {
        self.approvals.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes what the desk holds now. The worker is idle whenever this runs on the UI thread.
    pub(super) fn publish_approvals(&mut self) {
        let view = ApprovalsView::of(&self.desk());
        self.approvals.view = view;
    }

    /// Advances the desk's fence on the decision lane, after every decision queued before it, and has the
    /// other ledgers looked at again on theirs. Nothing shown under the earlier identity can be decided any
    /// more, so the published requests go at once. A lane that cannot take the advance now gets it again on
    /// the next poll.
    pub(super) fn advance_approval_fence(&mut self, fence: EpochFence) {
        // Computer use ends now, not after the decisions queued before. While one of them holds the
        // desk, the advance that follows it ends what is left.
        if let Ok(desk) = self.approvals.desk.try_lock() {
            desk.computer_use().fence_changed(&fence);
        }
        self.approvals.view.pending.clear();
        self.approvals.fence_due = Some(fence);
        self.submit_due_fence();
        self.outdate_ledgers();
    }

    /// The pending fence advance as work: the desk moves on to the current fence and is read again.
    pub(super) fn fence_advance(&self) -> Box<dyn FnOnce() -> ApprovalsView + Send> {
        let fence = self.approvals.fence_due.clone().unwrap_or_else(|| self.fence());
        let (desk, clock) = (Arc::clone(&self.approvals.desk), Arc::clone(&self.kernel.clock));
        Box::new(move || {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.fence_advanced(fence, clock.as_ref());
            ApprovalsView::of(&desk)
        })
    }

    /// Hands the pending fence advance to the decision lane, if there is one and the lane takes it.
    /// Without one the desk is current, so its cards are brought up to date.
    pub(super) fn submit_due_fence(&mut self) {
        // Every poll begins here, before it hears what became of the prompts on their way.
        self.note_sends();
        self.follow_transcripts();
        self.follow_saved_rules(false);
        if self.approvals.fence_due.is_none() {
            return self.follow_desk();
        }
        let advance = self.fence_advance();
        // The job is tagged with the fence it advances to, which is the current one.
        let work = move || HostOutcome::FenceAdvanced(Box::new(advance()));
        if self.submit_job(None, HostJob::FenceAdvance, work).is_ok() {
            self.approvals.fence_due = None;
        }
    }

    /// Shows the connections the egress proxy holds now in every chat on screen, takes back the cards
    /// of those that no longer wait, and answers what the user allowed for longer already. While a decision
    /// is on its way the desk is its own: the next poll looks again.
    fn follow_desk(&mut self) {
        if self.kernel.lanes.decision.pending() > 0 {
            return;
        }
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref());
        let shown: BTreeSet<SessionId> = chats.filter_map(|chat| chat.session.clone()).collect();
        let (fence, clock) = (self.fence(), Arc::clone(&self.kernel.clock));
        let (changed, answered) = {
            let mut desk = self.desk();
            (desk.follow_held(&shown, &fence, clock.as_ref()), desk.answered_before(clock.as_ref()))
        };
        if changed {
            self.publish_approvals();
            self.kernel.generation += 1;
        }
        if let Some((target, choice)) = answered {
            // A lane that cannot take it now leaves the card, and the next poll tries again.
            self.submit_decision(None, target, choice).ok();
        }
    }

    /// Where the rules `window` lists and takes back are saved: under both names of the project its chat is
    /// in, and those for every project. The lookup may ask the engine or git, so it runs off the frame.
    fn rule_partitions(&self, window: WindowId) -> impl FnOnce() -> Vec<PolicyPartition> + Send + 'static {
        let account = self.account.host.as_ref().and_then(|account| account.service.snapshot().account.clone());
        let (project, projects) = (self.chat_project(window), EngineProjects::new(self.server.engine.clone()));
        move || {
            let of_project = project.map(|(project_id, workspace, directory)| {
                let workspace_key = workspace.as_str().to_owned();
                let scope = ApprovalScope::Project { project_id, workspace_key };
                partitions_of(&scope, account.as_ref(), projects.name(&directory))
            });
            of_project.into_iter().flatten().chain(partition_of(&ApprovalScope::User, account.as_ref())).collect()
        }
    }

    /// What the rules `window` lists now would have to be read for.
    fn rules_wanted(&self, state: &WindowState) -> (AccountEpoch, Option<WorkspaceId>) {
        (self.fence().account_epoch, state.chat.as_ref().map(|chat| chat.workspace.clone()))
    }

    /// The saved rules the settings page of `state` lists. What was read for another account or another
    /// project is not shown.
    pub(super) fn saved_rules_of(&self, state: &WindowState) -> Vec<SavedRuleView> {
        let (account_epoch, workspace) = self.rules_wanted(state);
        let current = state.saved_rules.as_ref();
        let current = current.filter(|saved| (saved.account_epoch, &saved.workspace) == (account_epoch, &workspace));
        current.map(|saved| saved.rules.clone()).unwrap_or_default()
    }

    /// Reads the rules `window` lists, after every decision queued before. A lane that is full leaves what
    /// is shown; the next poll asks again.
    pub(super) fn observe_saved_rules(&mut self, window: WindowId) {
        let Some(state) = self.windows.get(&window) else { return };
        let (account_epoch, workspace) = self.rules_wanted(state);
        let shown = self.saved_rules_of(state);
        let asked = (account_epoch, workspace.clone());
        let (partitions, policy) = (self.rule_partitions(window), self.approvals.policy.clone());
        let read = move || -> HostApply {
            let rules = policy.rules().map(|document| listed_rules(&document, &partitions()));
            Box::new(move |core, _, _| {
                core.rules_read(window, &asked, rules.unwrap_or_default());
                None
            })
        };
        if self.submit_lane_work(None, LaneName::Decision, read).is_ok()
            && let Some(state) = self.windows.get_mut(&window)
        {
            state.saved_rules = Some(SavedRules { account_epoch, workspace, rules: shown });
        }
    }

    /// The rules `window` asked for are here. Those of an account or a project it has left are dropped.
    fn rules_read(&mut self, window: WindowId, of: &(AccountEpoch, Option<WorkspaceId>), rules: Vec<SavedRuleView>) {
        let saved = self.windows.get_mut(&window).and_then(|state| state.saved_rules.as_mut());
        if let Some(saved) = saved.filter(|saved| (saved.account_epoch, &saved.workspace) == (of.0, &of.1)) {
            saved.rules = rules;
            self.kernel.generation += 1;
        }
    }

    /// Reads the rules again for every window that lists them, or only for those whose list is of another
    /// account or project than it is of now.
    fn follow_saved_rules(&mut self, changed: bool) {
        let lists = |state: &WindowState| {
            state.summary.surface == Surface::Settings
                && state.parts.settings().section() == SettingsSectionTab::Permissions
        };
        let due = |core: &HostCore, state: &WindowState| {
            let read = state.saved_rules.as_ref().map(|saved| (saved.account_epoch, saved.workspace.clone()));
            lists(state) && (changed || read != Some(core.rules_wanted(state)))
        };
        let mut windows = self.windows.ids();
        windows.retain(|window| self.windows.get(window).is_some_and(|state| due(self, state)));
        windows.into_iter().for_each(|window| self.observe_saved_rules(window));
    }

    /// Takes back what the user allowed for good, wherever the page of `window` lists it from. It counts
    /// from the next call on, in the engine that runs too.
    pub(super) fn revoke_rule(&mut self, window: WindowId, rule: SavedRuleView) -> Result<(), HostError> {
        let asked = self.rules_wanted(self.windows.get(&window).ok_or(HostError::UnknownWindow)?);
        let (partitions, policy) = (self.rule_partitions(window), self.approvals.policy.clone());
        let work = move || -> HostApply {
            let partitions = partitions();
            let left = policy.take_back_rule(&partitions, &rule.action, &rule.resource);
            let left = left.map(|document| listed_rules(&document, &partitions));
            Box::new(move |core, _, _| match left {
                Ok(rules) => {
                    core.rules_read(window, &asked, rules);
                    core.follow_saved_rules(true);
                    None
                }
                // It is not known to be gone.
                Err(_) => {
                    let refused = codepuppy_ui::Message::settings_error(SettingsWriteError::WriteFailed);
                    Some(HostError::OperationRefused(refused))
                }
            })
        };
        Ok(self.submit_lane_work(Some(window), LaneName::Decision, work)?)
    }

    /// The card `window` drew, or the oldest request of its chat when it never drew one, and the chat.
    fn presented_card(&self, window: WindowId) -> Result<(SessionId, PresentedApproval), HostError> {
        let session = self.chat_session(window).ok_or(HostError::NoChatSession)?;
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let target = match &state.presented {
            Some(presented) => presented.approval.clone(),
            None => self.approvals.view.shown_in(state).map(PendingApproval::presented),
        }
        .ok_or(ApprovalError::Unknown)?;
        // A card drawn under an identity that has gone decides nothing, wherever the desk is by now.
        if !target.fence.admits(&self.fence()) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        Ok((session, target))
    }

    /// The video whose upload the card on screen in `window` asks about. A page that showed no such
    /// card, or asked about another file, answers nothing.
    fn presented_upload(&self, window: WindowId) -> Option<PrefetchKey> {
        let state = self.windows.get(&window)?;
        let (key, card) = self.upload_card(window)?;
        let shown = match &state.presented {
            Some(presented) => match presented.page.find("conversation/approval") {
                Some(Node::ApprovalBanner { title, scope_detail, .. }) => {
                    (title, scope_detail) == (&card.title, &card.scope_detail)
                }
                _ => false,
            },
            None => self.approvals.view.shown_in(state).is_none(),
        };
        shown.then_some(key)
    }

    /// Collapses the approval card `window` shows, or shows what it collapsed again when it shows
    /// none. Every request keeps waiting for its answer, and other windows keep their cards. A video
    /// that waits only for this answer is sent as it is instead.
    pub(super) fn collapse_approval(&mut self, window: WindowId) -> Result<(), HostError> {
        if let Some(video) = self.presented_upload(window) {
            self.answer_upload(&video, false);
            return Ok(());
        }
        let state = self.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        let view = &self.approvals.view;
        state.collapsed_approvals.retain(|request| view.pending.iter().any(|pending| &pending.request == request));
        match view.shown_in(state).map(|card| card.request.clone()) {
            Some(shown) => {
                state.collapsed_approvals.insert(shown);
            }
            None if state.collapsed_approvals.is_empty() => return Err(ApprovalError::Unknown.into()),
            None => state.collapsed_approvals.clear(),
        }
        self.kernel.generation += 1;
        Ok(())
    }

    /// Whether `target` asks to use the computer.
    fn asks_for_computer(&self, target: &PresentedApproval) -> bool {
        self.approvals.view.pending.iter().any(|pending| {
            pending.request == target.request && matches!(pending.facts.action, ApprovalAction::ComputerUse { .. })
        })
    }

    /// Ends everything the user allowed computer use, at once: there is one screen, so stopping one
    /// chat stops the driver for all of them. An answer that is still on its way may allow it again,
    /// so the desk is told once more after that one.
    pub(super) fn stop_computer_use(&mut self) {
        if let Ok(desk) = self.approvals.desk.try_lock() {
            desk.computer_use().stop();
        }
        if self.kernel.lanes.decision.pending() > 0 {
            self.server.news.computer_stopped();
            self.tell_desk();
        }
    }

    /// The project whose task `target` asks to run in the cloud. Letting that through is the user's
    /// consent for the project (ADR-021#data).
    fn dispatched_project(&self, target: &PresentedApproval) -> Option<ProjectId> {
        let asked = self.approvals.view.pending.iter().find(|pending| pending.request == target.request)?;
        let dispatches = asked.facts.canonical_tool_id.as_str() == CLOUD_DISPATCH;
        target.origin.as_ref().filter(|_| dispatches).map(|origin| origin.project.clone())
    }

    /// Queues the decision `choice` about `target` on the background lane.
    pub(super) fn submit_decision(
        &mut self,
        window: Option<WindowId>,
        target: PresentedApproval,
        choice: ApprovalChoice,
    ) -> Result<(), HostError> {
        let account = self.account.host.as_ref().and_then(|account| account.service.snapshot().account.clone());
        let desk = Arc::clone(&self.approvals.desk);
        let policy = self.approvals.policy.clone();
        let replies = self.approvals.replies.clone();
        let protected = Arc::clone(&self.approvals.protected);
        let (clock, ids) = (Arc::clone(&self.kernel.clock), Arc::clone(&self.kernel.ids));
        let request = target.request.clone();
        let remembers = matches!(choice, ApprovalChoice::Always { .. } | ApprovalChoice::AlwaysEverywhere);
        let (cloud, epoch) = (Arc::clone(&self.cloud.host), target.fence.account_epoch);
        let agrees = choice != ApprovalChoice::Deny;
        let agreed = self.dispatched_project(&target).filter(|_| agrees);
        let engine = self.server.engine.clone();
        self.submit_job(window, HostJob::Approval, move || {
            let protected = protected_for_user(protected());
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            let directory = ProjectDirectoryApprovals {
                local: LocalDirectoryApprovals { stores: &policy, account: account.clone() },
                project: target.origin.as_ref().map(|origin| origin.directory.clone()),
                engine: engine.clone(),
            };
            let projects = EngineProjects::new(engine);
            let context = DecisionContext { account };
            let stores = DecisionStores {
                policy: &policy,
                replies: replies.as_ref(),
                directory: &directory,
                protected: &protected,
                projects: &projects,
            };
            let result = desk.decide(&target, choice, &context, &stores, clock.as_ref(), ids.as_ref());
            if let (Ok(_), Some(project)) = (&result, agreed) {
                cloud.allow_project(epoch, project);
            }
            HostOutcome::Approval { result, view: Box::new(ApprovalsView::of(&desk)) }
        })?;
        if remembers {
            self.follow_saved_rules(true);
        }
        // Accepted: the card goes at once and the lane's view replaces this one when the decision
        // settled. A refused press keeps the card, so the user can answer it again.
        self.approvals.view.pending.retain(|pending| pending.request != request);
        if let Some(state) = window.and_then(|window| self.windows.get_mut(&window)) {
            state.approval_outcome = None;
        }
        self.kernel.generation += 1;
        Ok(())
    }

    /// Whether a request with `facts` from the engine of `source` can be decided here: that engine is
    /// the current one and the workspace the request names is open.
    pub(super) fn admit_request(&self, source: EngineGeneration, facts: &ApprovalFacts) -> Result<(), HostError> {
        let elsewhere = |directory| !self.workspace.roots.is_open(directory);
        if source != self.server.engine_generation || facts.workspace_directory.as_ref().is_some_and(elsewhere) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        Ok(())
    }

    /// The open workspace a request of `session` came from: the one its facts name, else the one
    /// every window showing the session agrees on.
    pub(super) fn approval_origin(
        &self,
        session: &SessionId,
        directory: Option<&CanonicalDirectory>,
    ) -> Option<ApprovalOrigin> {
        let open = self.workspace.service.snapshot().open;
        let from = match directory {
            Some(directory) => open.into_iter().find(|open| &open.directory == directory),
            None => {
                let mut shown = self
                    .windows
                    .values()
                    .filter_map(|state| state.chat.as_ref())
                    .filter(|chat| chat.session.as_ref() == Some(session))
                    .map(|chat| &chat.workspace);
                let workspace = shown.next()?;
                if shown.any(|other| other != workspace) {
                    return None;
                }
                open.into_iter().find(|open| &open.id == workspace)
            }
        }?;
        Some(ApprovalOrigin { project: from.project, workspace: from.id, directory: from.directory })
    }

    /// The project and workspace an "always" answer to `target` is remembered for: the ones the
    /// request came from, as long as that workspace is open. Only a request that names none is
    /// remembered for the chat answering it, which must be the chat of its own session.
    fn remembered_in(
        &self,
        window: WindowId,
        session: &SessionId,
        target: &PresentedApproval,
    ) -> Result<(ProjectId, WorkspaceId), HostError> {
        let Some(origin) = &target.origin else {
            let pending = self.approvals.view.pending.iter().find(|pending| pending.request == target.request);
            if pending.ok_or(ApprovalError::Unknown)?.session != *session {
                return Err(ApprovalError::Unknown.into());
            }
            let (project, workspace, _) = self.chat_project(window).ok_or(HostError::NoWorkspace)?;
            return Ok((project, workspace));
        };
        let open = self.workspace.service.snapshot().open;
        let still_open = open.iter().any(|open| open.id == origin.workspace && open.project == origin.project);
        if !still_open {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        Ok((origin.project.clone(), origin.workspace.clone()))
    }
}

impl DesktopHost {
    /// Answers the oldest approval request of the chat `window` shows and waits for the decision.
    /// "Always" is remembered for the project the request came from, saved before the single `once`
    /// reply. Never from a press handler: a press queues the same decision instead.
    pub fn answer_approval(
        &self,
        window: WindowId,
        answer: ApprovalAnswer,
    ) -> Result<Option<ApprovalReceipt>, HostError> {
        self.submit_approval(window, answer)?;
        let mut core = self.core.borrow_mut();
        core.finish_decisions();
        let state = core.windows.get_mut(&window).ok_or(ApprovalError::Unknown)?;
        // The caller is told how the decision ended; the window has nothing left to show.
        let failure = state.job_error.take();
        match state.approval_outcome.take() {
            Some(result) => Ok(result?),
            None => Err(failure.unwrap_or_else(|| ApprovalError::Unknown.into())),
        }
    }

    /// Queues the decision of `window`'s approval card on the background lane; a lane that cannot take
    /// it refuses the press and the card stays. The press decides
    /// the card this window drew; a window that never drew one decides the oldest request of its
    /// chat. A card that has gone decides nothing.
    pub(super) fn submit_approval(&self, window: WindowId, answer: ApprovalAnswer) -> Result<(), HostError> {
        let core = &mut *self.core.borrow_mut();
        if let Some(video) = core.presented_upload(window) {
            core.mark(StartupMilestone::InputReady);
            core.answer_upload(&video, answer != ApprovalAnswer::Deny);
            return Ok(());
        }
        let (session, target) = core.presented_card(window)?;
        let choice = match answer {
            ApprovalAnswer::AllowOnce => ApprovalChoice::Once,
            ApprovalAnswer::Deny => ApprovalChoice::Deny,
            // A held connection belongs to no project: its site is allowed wherever the user works.
            ApprovalAnswer::AllowAlways if target.asker == ApprovalAsker::Egress => ApprovalChoice::AlwaysEverywhere,
            // The computer is never anybody's for good.
            ApprovalAnswer::AllowAlways if core.asks_for_computer(&target) => ApprovalChoice::Session,
            ApprovalAnswer::AllowAlways => {
                let (project, workspace) = core.remembered_in(window, &session, &target)?;
                ApprovalChoice::Always { project, workspace_key: workspace.as_str().to_owned() }
            }
        };
        core.mark(StartupMilestone::InputReady);
        core.submit_decision(Some(window), target, choice)
    }

    /// Allows computer use for the chat `window` shows, answering its computer-use card: later requests
    /// of that chat are answered without asking, until it is stopped ([`Self::computer_use`]), an hour
    /// has passed, the screen is locked, or the account or engine changes. Queued like a press.
    pub fn allow_computer_use_session(&self, window: WindowId) -> Result<(), HostError> {
        let core = &mut *self.core.borrow_mut();
        let (_, target) = core.presented_card(window)?;
        if !core.asks_for_computer(&target) {
            return Err(ApprovalError::Unknown.into());
        }
        core.submit_decision(Some(window), target, ApprovalChoice::Session)
    }

    /// What Escape does in `window` while it shows an approval card, with `focused` holding the
    /// focus; `None` when it shows none.
    pub(crate) fn approval_escape(&self, window: WindowId, focused: Option<&str>) -> Option<ApprovalEscapeOutcome> {
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        if state.summary.surface != Surface::Conversation {
            return None;
        }
        if core.approvals.view.shown_in(state).is_none() {
            core.upload_card(window)?;
        }
        Some(handle_approval_escape(focused == Some(feature_conversation::COMPOSER)))
    }

    /// What the user allowed the computer-use driver. The driver asks it before every call, and
    /// stopping it takes effect at once. Take the handle once: it waits for no decision.
    pub fn computer_use(&self) -> ComputerUse {
        self.core.borrow().desk().computer_use().clone()
    }

    /// Asks about the connections `egress` holds in the chats on screen.
    pub fn serve_egress(&self, egress: Arc<EgressDesk>) {
        self.core.borrow().desk().serve_egress(egress);
    }

    /// The engine asked for approval of a tool call in `session`. The card shows these facts, in a
    /// bar that never blocks the timeline, the tabs or the composer (#1478).
    pub fn approval_asked(
        &self,
        request: ApprovalRequestId,
        session: SessionId,
        facts: ApprovalFacts,
        title: &str,
    ) -> Result<(), HostError> {
        let generation = self.core.borrow().server.engine_generation;
        self.approval_asked_from(generation, request, session, facts, title)
    }

    /// An approval request from the engine of `source`. A request from an engine generation that
    /// has been replaced, or for a workspace that is not open, is refused: it cannot be decided
    /// under the current fence.
    pub fn approval_asked_from(
        &self,
        source: EngineGeneration,
        request: ApprovalRequestId,
        session: SessionId,
        facts: ApprovalFacts,
        title: &str,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.admit_request(source, &facts)?;
        // Every queued decision lands before the desk takes a new request.
        core.finish_decisions();
        let fence = core.fence();
        let clock = Arc::clone(&core.kernel.clock);
        let origin = core.approval_origin(&session, facts.workspace_directory.as_ref());
        {
            let mut desk = core.desk();
            desk.ask(request.clone(), session, facts, title.to_owned(), fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
        }
        core.publish_approvals();
        core.kernel.generation += 1;
        Ok(())
    }

    /// Approval requests waiting for the user, oldest first.
    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.core.borrow().approvals.view.pending.clone()
    }

    /// The approval receipts and pending requests of the permissions domain.
    pub fn permissions_snapshot(&self) -> codepuppy_permissions::Snapshot {
        self.core.borrow().approvals.view.snapshot.clone()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;

    use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_permissions::rules::{CapabilityRule, SavedAt};
    use codepuppy_storage::PolicyDocument;
    use codepuppy_ui::host::{Mods, Runtime};

    use super::*;
    use crate::application::input::tests::run_tool;
    use crate::shell::WindowShell;
    use crate::windows::ChatSlot;

    const CARD: &str = "conversation/approval";

    /// A conversation window of `host` that shows the chat `session`.
    fn chat_window(host: &DesktopHost, session: &SessionId) -> Runtime<WindowShell> {
        let shell = host.open_window(Surface::Conversation);
        host.core.borrow_mut().windows.get_mut(&shell.window()).unwrap().chat = Some(ChatSlot {
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/project").unwrap(),
            session: Some(session.clone()),
        });
        shell.headless((960.0, 800.0), Env::new(false, 1.0))
    }

    fn ask(host: &DesktopHost, session: &SessionId, request: &str) {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin:shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: String::from("cargo") },
            normalized_resources: vec![String::from("cargo")],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        };
        host.approval_asked(ApprovalRequestId::new(request).unwrap(), session.clone(), facts, request).unwrap();
    }

    /// The title of the approval card on screen.
    fn card(rt: &mut Runtime<WindowShell>) -> Option<String> {
        rt.invalidate();
        rt.frame(0.0);
        match rt.state.host().page(rt.state.window()).unwrap().find(CARD) {
            Some(Node::ApprovalBanner { title, .. }) => Some(title.clone()),
            _ => None,
        }
    }

    fn escape(rt: &mut Runtime<WindowShell>) {
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
        rt.frame(0.0);
    }

    #[test]
    fn a_collapsed_card_leaves_that_window_only_and_its_request_keeps_waiting() {
        let root = std::env::temp_dir().join("cp-approval-collapse");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        let session = SessionId::new("ses_1").unwrap();
        let (mut rt, mut other) = (chat_window(&host, &session), chat_window(&host, &session));
        let window = rt.state.window();
        let collapse = || host.run_command(window, Command::ApprovalDismiss);
        assert_eq!(collapse(), Err(ApprovalError::Unknown.into()), "nothing to collapse");

        ask(&host, &session, "apr_1");
        ask(&host, &session, "apr_2");
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));

        // Escape first returns to the composer; from there it collapses the card, then the next one.
        escape(&mut rt);
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));
        assert!(rt.elements().iter().any(|info| info.focused && info.key.as_deref() == Some("conversation/composer")));
        escape(&mut rt);
        assert_eq!(card(&mut rt).as_deref(), Some("apr_2"));
        collapse().unwrap();
        assert_eq!(card(&mut rt), None);
        assert_eq!(host.pending_approvals().len(), 2, "both requests still wait");
        assert_eq!(card(&mut other).as_deref(), Some("apr_1"), "another window keeps its card");
        assert_eq!(host.submit_approval(window, ApprovalAnswer::Deny), Err(ApprovalError::Unknown.into()));

        // The same command, or coming back to the page, shows them again.
        collapse().unwrap();
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));
        collapse().unwrap();
        host.set_surface(window, Surface::Models);
        host.set_surface(window, Surface::Conversation);
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));
        assert_eq!(host.job_error(window), None);
    }

    // ── what was allowed for good ───────────────────────────────────────────────────────────

    /// A project folder that is a repository, so that the engine has a name of its own for it.
    fn repository(name: &str) -> CanonicalDirectory {
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        let folder = std::env::temp_dir().join(format!("cp-saved-rules-{started}-{name}"));
        let make = r#"mkdir -p "$1/.hg" && printf %s "$2" > "$1/.hg/opencode" && cd "$1" && pwd -P"#;
        let (path, id) = (folder.to_str().unwrap(), format!("project-{name}"));
        let made = run_tool("/bin/sh", &["-c", make, "sh", path, &id], &std::env::temp_dir());
        CanonicalDirectory::new(made.trim_end()).unwrap()
    }

    fn grant(action: &str, resource: &str) -> CapabilityRule {
        let saved_at = SavedAt::parse("2026-12-01").unwrap();
        CapabilityRule::from(CapabilityGrant {
            action: action.to_owned(),
            resource: resource.to_owned(),
            exact: action == "shell",
            saved_at,
        })
    }

    /// The rules the settings page of `window` lists.
    fn listed(host: &DesktopHost, window: WindowId) -> Vec<String> {
        match host.page(window).unwrap().find(feature_settings::SAVED_RULES) {
            Some(Node::ActionList { entries, .. }) => entries.clone(),
            _ => Vec::new(),
        }
    }

    fn revoke(host: &DesktopHost, window: WindowId, index: usize) {
        let listbox = feature_settings::SAVED_RULES;
        host.settings_intent(window, UiIntent::Choose { listbox, index }).unwrap();
        host.flush_background();
    }

    #[test]
    fn a_rule_that_is_taken_back_is_gone_under_every_name_of_the_project_at_once() {
        let folder = repository("mine");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let (project_id, workspace, directory) = host.core.borrow().chat_project(window).unwrap();
        let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
        let mine = partitions_of(&scope, None, EngineProjects::default().name(&directory));
        let user = partition_of(&ApprovalScope::User, None).unwrap();
        let elsewhere = partitions_of(&scope, None, EngineProjects::default().name(&repository("other")))[1].clone();
        assert_eq!(mine.len(), 2, "the desktop's name of the project and the engine's");
        let policy = host.core.borrow().approvals.policy.clone();
        let both = vec![grant("shell", "cargo test"), grant("external_directory", "/work/other/*")];
        policy.save_rules(&mine, &both).unwrap();
        // Saved by the extension alone, and for every project.
        policy.save_rules(&mine[1..], &[grant("shell", "ls")]).unwrap();
        policy.save_rules(&[user.clone(), elsewhere.clone()], &[grant("shell", "cargo test")]).unwrap();

        assert_eq!(listed(&host, window), Vec::<String>::new());
        let permissions = SettingsAction::SelectSection(SettingsSectionTab::Permissions);
        host.settings_action(window, permissions.clone()).unwrap();
        host.flush_background();
        assert_eq!(listed(&host, window), ["cargo test", "/work/other", "ls"]);

        let other = host.open_window(Surface::Settings).window();
        host.settings_action(other, permissions).unwrap();
        host.flush_background();
        revoke(&host, window, 0);
        for window in [window, other] {
            assert_eq!(listed(&host, window), ["/work/other", "ls"], "every window says so");
        }
        let resources = |partition: &PolicyPartition| -> Vec<String> {
            let document = policy.rules().unwrap();
            document.grants_for(partition).iter().map(|grant| grant.resource.clone()).collect()
        };
        assert_eq!(resources(&mine[0]), ["/work/other/*"]);
        assert_eq!(resources(&mine[1]), ["/work/other/*", "ls"]);
        assert_eq!(resources(&user), Vec::<String>::new());
        assert_eq!(resources(&elsewhere), ["cargo test"], "another project keeps its own");

        revoke(&host, window, 1);
        revoke(&host, window, 0);
        assert_eq!((listed(&host, window), host.job_error(window)), (Vec::new(), None));
        assert!(mine.iter().all(|partition| resources(partition).is_empty()));
    }

    #[test]
    fn a_rules_document_this_build_cannot_read_is_left_as_it_is_and_the_window_says_so() {
        let folder = repository("unreadable");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let policy = host.core.borrow().approvals.policy.clone();
        let user = partition_of(&ApprovalScope::User, None).unwrap();
        policy.save_rules(&[user], &[grant("shell", "ls")]).unwrap();
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Permissions)).unwrap();
        host.flush_background();
        assert_eq!(listed(&host, window), ["ls"]);
        policy.commit(PolicyDocument::CapabilityRules, b"{ \"version\": 99 }").unwrap();
        revoke(&host, window, 0);
        assert!(host.job_error(window).is_some());
        let kept = policy.read(PolicyDocument::CapabilityRules);
        assert_eq!(kept, Ok(RawReadOutcome::Bytes(b"{ \"version\": 99 }".to_vec())));
    }
}
