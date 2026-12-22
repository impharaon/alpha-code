//! Approval use cases: the desk takes engine requests and decides presses on the background lane.

use codepuppy_permissions::fingerprint::ApprovalFacts;

use super::*;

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
    pub(super) fn submit_due_fence(&mut self) {
        if self.approvals.fence_due.is_none() {
            return;
        }
        let advance = self.fence_advance();
        // The job is tagged with the fence it advances to, which is the current one.
        let work = move || HostOutcome::FenceAdvanced(Box::new(advance()));
        if self.submit_job(None, HostJob::FenceAdvance, work).is_ok() {
            self.approvals.fence_due = None;
        }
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
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
        let target = match core.windows.get(&window).and_then(|state| state.presented.as_ref()) {
            Some(presented) => presented.approval.clone().ok_or(ApprovalError::Unknown)?,
            None => {
                core.approvals.view.first_for(&session).map(PendingApproval::presented).ok_or(ApprovalError::Unknown)?
            }
        };
        // A card drawn under an identity that has gone decides nothing, wherever the desk is by now.
        if !target.fence.admits(&core.fence()) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        let choice = match answer {
            ApprovalAnswer::AllowOnce => ApprovalChoice::Once,
            ApprovalAnswer::Deny => ApprovalChoice::Deny,
            ApprovalAnswer::AllowAlways => {
                let (project, workspace) = core.remembered_in(window, &session, &target)?;
                ApprovalChoice::Always { project, workspace_key: workspace.as_str().to_owned() }
            }
        };
        let account = core.account.host.as_ref().and_then(|account| account.service.snapshot().account.clone());
        core.mark(StartupMilestone::InputReady);
        let desk = Arc::clone(&core.approvals.desk);
        let policy = core.approvals.policy.clone();
        let replies = core.approvals.replies.clone();
        let protected = Arc::clone(&core.approvals.protected);
        let (clock, ids) = (Arc::clone(&core.clock), Arc::clone(&core.ids));
        let request = target.request.clone();
        core.submit_job(Some(window), HostJob::Approval, move || {
            let protected = protected();
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            let directory = LocalDirectoryApprovals { stores: &policy, account: account.clone() };
            let context = DecisionContext { account };
            let stores = DecisionStores {
                policy: &policy,
                replies: replies.as_ref(),
                directory: &directory,
                protected: &protected,
            };
            let result = desk.decide(&target, choice, &context, &stores, clock.as_ref(), ids.as_ref());
            HostOutcome::Approval { result, view: Box::new(ApprovalsView::of(&desk)) }
        })?;
        // Accepted: the card goes at once and the lane's view replaces this one when the decision
        // settled. A refused press keeps the card, so the user can answer it again.
        core.approvals.view.pending.retain(|pending| pending.request != request);
        if let Some(state) = core.windows.get_mut(&window) {
            state.approval_outcome = None;
        }
        core.generation += 1;
        Ok(())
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
