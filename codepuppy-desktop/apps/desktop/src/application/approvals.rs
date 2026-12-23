//! Approval use cases: the desk takes engine requests and decides presses on the background lane. The
//! connections the egress proxy holds get their cards here.

use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
use codepuppy_ui::{ApprovalEscapeOutcome, handle_approval_escape};

use super::approval_desk::{ApprovalAsker, CLOUD_DISPATCH, ComputerUse, EgressDesk};
use super::*;
use crate::composition::local::{ProjectDirectoryApprovals, protected_for_user};

impl HostCore {
    pub(super) fn desk(&self) -> MutexGuard<'_, ApprovalDesk> {
        self.approvals.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes what the desk holds now. The worker is idle whenever this runs on the UI thread.
    pub(super) fn publish_approvals(&mut self) {
        let view = ApprovalsView::of(&self.desk());
        self.approvals.view = view;
    }

    /// Advances the desk's fence on the background lane, after every decision queued before it.
    /// Nothing shown under the earlier identity can be decided any more, so the published requests
    /// go at once. A lane that cannot take the advance now gets it again on the next poll.
    pub(super) fn advance_approval_fence(&mut self, fence: EpochFence) {
        // Computer use ends now, not after the decisions queued before. While one of them holds the
        // desk, the advance that follows it ends what is left.
        if let Ok(desk) = self.approvals.desk.try_lock() {
            desk.computer_use().fence_changed(&fence);
        }
        self.approvals.view.pending.clear();
        self.approvals.fence_due = Some(fence);
        self.submit_due_fence();
    }

    /// The pending fence advance as work: the desk moves on to the current fence and everything the
    /// lane changes is read again.
    pub(super) fn fence_advance(&self) -> Box<dyn FnOnce() -> HostViews + Send> {
        let fence = self.approvals.fence_due.clone().unwrap_or_else(|| self.fence());
        let (desk, automations) = (Arc::clone(&self.approvals.desk), Arc::clone(&self.automation.host));
        let extensions = Arc::clone(&self.extensions.host);
        let clock = Arc::clone(&self.clock);
        Box::new(move || {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.fence_advanced(fence, clock.as_ref());
            let automation = automations.lock().unwrap_or_else(PoisonError::into_inner).view();
            let extensions = extensions.lock().unwrap_or_else(PoisonError::into_inner).view();
            HostViews { approvals: ApprovalsView::of(&desk), automation, extensions }
        })
    }

    /// Hands the pending fence advance to the background lane, if there is one and the lane takes it.
    /// Without one the desk is current, so its cards are brought up to date.
    pub(super) fn submit_due_fence(&mut self) {
        // Every poll begins here, before it hears what became of the prompts on their way.
        self.note_sends();
        self.follow_transcripts();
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
    /// of those that no longer wait, and answers what the user allowed for longer already or has
    /// approved automatically. While a decision is on its way the desk is its own: the next poll looks
    /// again.
    fn follow_desk(&mut self) {
        if self.tasks.pending() > 0 {
            return;
        }
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref());
        let shown: BTreeSet<SessionId> = chats.filter_map(|chat| chat.session.clone()).collect();
        let (fence, clock) = (self.fence(), Arc::clone(&self.clock));
        let auto_approve = auto_approves(&self.settings);
        let (changed, answered) = {
            let mut desk = self.desk();
            (desk.follow_held(&shown, &fence, clock.as_ref()), desk.answered_before(auto_approve, clock.as_ref()))
        };
        if changed {
            self.publish_approvals();
            self.generation += 1;
        }
        if let Some((target, choice)) = answered {
            // A lane that cannot take it now leaves the card, and the next poll tries again.
            self.submit_decision(None, target, choice).ok();
        }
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
        self.generation += 1;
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
        if self.tasks.pending() > 0 {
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
        let (clock, ids) = (Arc::clone(&self.clock), Arc::clone(&self.ids));
        let request = target.request.clone();
        let (cloud, epoch) = (Arc::clone(&self.cloud), target.fence.account_epoch);
        let agrees = !matches!(choice, ApprovalChoice::Deny | ApprovalChoice::UnderAutoApproval);
        let agreed = self.dispatched_project(&target).filter(|_| agrees);
        let settings = Arc::clone(&self.settings);
        let engine = self.server.engine.clone();
        self.submit_job(window, HostJob::Approval, move || {
            let protected = protected_for_user(protected());
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            if choice == ApprovalChoice::UnderAutoApproval && !auto_approves(&settings) {
                // Turned off on the way here: the card is back, as if nothing had been about to answer it.
                return HostOutcome::Approval { result: Ok(None), view: Box::new(ApprovalsView::of(&desk)) };
            }
            let directory = ProjectDirectoryApprovals {
                local: LocalDirectoryApprovals { stores: &policy, account: account.clone() },
                project: target.origin.as_ref().map(|origin| origin.directory.clone()),
                engine,
            };
            let context = DecisionContext { account };
            let stores = DecisionStores {
                policy: &policy,
                replies: replies.as_ref(),
                directory: &directory,
                protected: &protected,
            };
            let result = desk.decide(&target, choice, &context, &stores, clock.as_ref(), ids.as_ref());
            if let (Ok(_), Some(project)) = (&result, agreed) {
                cloud.allow_project(epoch, project);
            }
            HostOutcome::Approval { result, view: Box::new(ApprovalsView::of(&desk)) }
        })?;
        // Accepted: the card goes at once and the lane's view replaces this one when the decision
        // settled. A refused press keeps the card, so the user can answer it again.
        self.approvals.view.pending.retain(|pending| pending.request != request);
        if let Some(state) = window.and_then(|window| self.windows.get_mut(&window)) {
            state.approval_outcome = None;
        }
        self.generation += 1;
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

/// Whether the user has permissions approved automatically, as saved. Settings that cannot be read
/// approve nothing.
fn auto_approves(settings: &DesktopSettings) -> bool {
    settings.shared_snapshot().ui.as_ref().is_some_and(|ui| ui.value.permissions.auto_approve)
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
        core.finish_jobs();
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
        core.finish_jobs();
        let fence = core.fence();
        let clock = Arc::clone(&core.clock);
        let origin = core.approval_origin(&session, facts.workspace_directory.as_ref());
        {
            let mut desk = core.desk();
            desk.ask(request.clone(), session, facts, title.to_owned(), fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
        }
        core.publish_approvals();
        core.generation += 1;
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
    use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_ui::host::{Mods, Runtime};

    use super::*;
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
}
