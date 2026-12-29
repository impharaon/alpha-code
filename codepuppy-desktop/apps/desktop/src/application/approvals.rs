//! Approval use cases: the desk takes engine requests and decides presses on the background lane. The
//! connections the egress proxy holds get their cards here, and what the user allowed for good is listed
//! and taken back here (EP-11). What the engine calls the project of a page is looked up on the lane of the
//! folders, and the folders of an answered card are looked at before the desk decides it, so no decision
//! waits for a disk that does not answer.

use std::sync::TryLockError;

use codepuppy_contracts::entities::{AccountId, ApprovalScope, McpAppViewId, PartId};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_permissions::directory_fence::{
    DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, FenceGrantFailure,
};
use codepuppy_permissions::fingerprint::ApprovalFacts;
use codepuppy_permissions::is_persistent;
use codepuppy_permissions::partitions::{RulePartitions, account_partition, partition_of, partitions_of};
use codepuppy_permissions::rules::{CapabilityRulesDocument, EXTERNAL_DIRECTORY_ACTION, SavedAt};
use codepuppy_platform::{Unanswered, plan_directory};
use codepuppy_session::projects::folder_name;
use codepuppy_ui::{ApprovalEscapeOutcome, I18nCatalog, handle_approval_escape};
use feature_conversation::WaitsFor;
use feature_settings::SavedRuleView;
use feature_settings::allowed::AllowedView;

use super::approval_desk::{ApprovalAsker, CLOUD_DISPATCH, ComputerUse};
use super::customization::later;
use super::look_ups::LookUpOf;
use super::tool_rules::ToolRulesEffect;
use super::*;
use crate::bindings::{allowed, status};
use crate::composition::engine::{AllowedInstallGrant, EngineToolRules};
use crate::composition::local::{EngineProjects, ProjectDirectoryApprovals, protected_for_user};
use crate::windows::ChatSlot;

/// What the desk reads and writes, for a job of the decision lane.
struct DeskStores {
    policy: codepuppy_storage::PolicyJsonStores,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    account: Option<AccountId>,
    /// The account and the engine that counted as the job was queued.
    fence: EpochFence,
    engine: Option<Arc<LazyEngine>>,
}

impl DeskStores {
    /// `work` with them: for an answer to `target`, whose folders were `found` before, or for what is left of others.
    fn with<T>(
        &self,
        target: Option<&PresentedApproval>,
        found: FoldersFound,
        work: impl FnOnce(&DecisionStores<'_>) -> T,
    ) -> T {
        let project = ProjectDirectoryApprovals { engine: self.engine.clone() };
        let fence = target.map_or(&self.fence, |target| &target.fence);
        let account = account_partition(self.account.as_ref());
        let tools = self.engine.as_deref().map(|engine| EngineToolRules { engine, fence, account });
        work(&DecisionStores {
            policy: &self.policy,
            tools: tools.as_ref().map(|rules| rules as _),
            replies: self.replies.as_ref(),
            directory: &LookedAt { project, found },
            protected: &protected_for_user((self.protected)()),
        })
    }

    /// Has `desk` take back what was changed for requests that ended without an answer. Whether anything was.
    fn settle(&self, desk: &mut ApprovalDesk) -> bool {
        let is_any = desk.service().snapshot().has_leftovers();
        is_any && self.with(None, FoldersFound::new(), |stores| desk.settle_ended(stores))
    }
}

/// What the approval desk held after its last change, and under which fence it was then.
#[derive(Clone, Debug)]
pub(in crate::application) struct ApprovalsView {
    fence: EpochFence,
    pub(super) pending: Vec<PendingApproval>,
    pub(super) snapshot: codepuppy_permissions::Snapshot,
}

impl ApprovalsView {
    pub(super) fn of(desk: &ApprovalDesk) -> Self {
        let service = desk.service();
        Self { fence: service.fence().clone(), pending: desk.pending().to_vec(), snapshot: service.snapshot().clone() }
    }

    /// The requests the engine asked for in `session`, or in any.
    pub(super) fn asked_by_engine(&self, session: Option<&SessionId>) -> Vec<ApprovalRequestId> {
        let of_session = |card: &PendingApproval| session.is_none_or(|session| &card.session == session);
        let asked = self.pending.iter().filter(|card| card.asker == ApprovalAsker::Engine && of_session(card));
        asked.map(|card| card.request.clone()).collect()
    }

    /// The requests of the views of connectors, each with the view that makes it.
    pub(super) fn asked_by_views(&self) -> impl Iterator<Item = (&ApprovalRequestId, &McpAppViewId)> {
        self.pending.iter().filter_map(|card| Some((&card.request, card.view.as_ref()?)))
    }

    /// The calls the engine waits for the user for, by the session each is of. One whose answer is on its way is none.
    pub(super) fn unanswered(&self) -> BTreeMap<SessionId, BTreeSet<PartId>> {
        let mut calls: BTreeMap<SessionId, BTreeSet<PartId>> = BTreeMap::new();
        for card in self.pending.iter().filter(|card| card.asker == ApprovalAsker::Engine) {
            if let Some(call) = &card.call {
                calls.entry(card.session.clone()).or_default().insert(call.clone());
            }
        }
        calls
    }

    fn belongs_to_chat(&self, chats: &SessionSnapshot, pending: &PendingApproval, session: &SessionId) -> bool {
        match pending.asker {
            ApprovalAsker::Engine => chats.is_in_chat(&pending.session, session),
            // It has a card for every chat on screen.
            ApprovalAsker::Egress => &pending.session == session,
        }
    }

    /// The requests the chat `session` or a subagent of it waits for, the oldest first.
    pub(super) fn of_chat<'a>(
        &'a self,
        chats: &'a SessionSnapshot,
        session: &'a SessionId,
    ) -> impl Iterator<Item = &'a PendingApproval> {
        self.pending.iter().filter(move |pending| self.belongs_to_chat(chats, pending, session))
    }

    /// Whether `pending` belongs to the project `chat` stands in.
    fn is_in_project(&self, chats: &SessionSnapshot, pending: &PendingApproval, chat: &ChatSlot) -> bool {
        if let Some(origin) = &pending.origin {
            return origin.workspace == chat.workspace || origin.directory == chat.directory;
        }
        if let Some(directory) = &pending.facts.workspace_directory {
            return directory == &chat.directory;
        }
        let root = chats.chat_of(&pending.session);
        chats.own_chat_folder(root).is_some_and(|folder| folder == &chat.directory)
            || chats.place_of_chat(root).is_some_and(|(folder, _)| folder == &chat.directory)
    }

    /// What the chat `session` or a subagent of it waits for the user for, whether or not a window shows the card.
    /// `chats` know what is asked there.
    pub(super) fn waits_for(&self, session: &SessionId, chats: &SessionSnapshot) -> Option<WaitsFor> {
        if self.of_chat(chats, session).next().is_some() {
            return Some(WaitsFor::Decision);
        }
        chats.elicitation_in(Some(session)).filter(|asked| asked.is_open()).map(|_| WaitsFor::Answer)
    }

    /// The calls of `session` that wait for the user, whether or not a window shows their cards. One of a subagent is a
    /// step of that one.
    pub(super) fn calls_in(&self, session: &SessionId) -> BTreeSet<&PartId> {
        self.pending.iter().filter(|card| &card.session == session).filter_map(|card| card.call.as_ref()).collect()
    }

    /// All non-collapsed pending requests of `state`'s window in presentation order:
    /// the open chat's first (oldest first), then any other chat (or subagent) of the project the window stands in
    /// (oldest first).
    fn queue_in<'a>(
        &'a self,
        chats: &'a SessionSnapshot,
        state: &'a WindowState,
    ) -> impl Iterator<Item = &'a PendingApproval> {
        let chat = state.chat.as_ref();
        let collapsed = &state.parts.approvals().collapsed;
        let visible = move |pending: &&PendingApproval| !collapsed.contains(&pending.request);
        let open = chat.and_then(|chat| chat.session.as_ref());
        let own = open.into_iter().flat_map(move |session| self.of_chat(chats, session)).filter(visible);
        let others = chat.into_iter().flat_map(move |chat| {
            self.pending
                .iter()
                .filter(move |pending| {
                    open.is_none_or(|session| !self.belongs_to_chat(chats, pending, session))
                        && self.is_in_project(chats, pending, chat)
                })
                .filter(visible)
        });
        own.chain(others)
    }

    /// Which pending approval request `state`'s window shows right now: the open chat's oldest non-collapsed
    /// request, else the oldest non-collapsed request of any chat in the project the window stands in.
    pub(in crate::application) fn shown_in<'a>(
        &'a self,
        chats: &'a SessionSnapshot,
        state: &'a WindowState,
    ) -> Option<&'a PendingApproval> {
        self.queue_in(chats, state).next()
    }

    /// Whether `request` is in `state`'s window's visible approval queue (either shown now or queued behind it).
    pub(in crate::application) fn is_visible_in(
        &self,
        chats: &SessionSnapshot,
        state: &WindowState,
        request: &ApprovalRequestId,
    ) -> bool {
        self.queue_in(chats, state).any(|pending| &pending.request == request)
    }
}

/// Looks at a folder as it is now, which may take long, or for ever where its drive has gone.
pub(super) type LookAtFolder = Arc<dyn Fn(&str) -> Result<DirectoryStat, DirectoryStatFailure> + Send + Sync>;

/// The approval desk of the permissions domain and the stores its decisions write.
pub(super) struct ApprovalHost {
    /// Its decisions run on the background lane.
    desk: Arc<Mutex<ApprovalDesk>>,
    /// What the user allowed the driver, for whoever cannot wait for the desk.
    computer_use: ComputerUse,
    /// What the desk held after its last change, for pages and readers.
    view: ApprovalsView,
    journal: ApprovalDecisionJournalStore,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    policy: codepuppy_storage::PolicyJsonStores,
    /// Names the locations no directory-write approval may reach, as they are when one is decided.
    protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    look_at: LookAtFolder,
    /// The cards the user answered whose answer is on its way. None of them comes back before that ended.
    answered: BTreeSet<ApprovalRequestId>,
    /// The identity everything is asked and decided under now.
    fence: EpochFence,
    /// An advance to it the background lane has not accepted yet; offered again on the next poll.
    fence_due: bool,
    /// When what is left of requests that are over is tried again.
    settles_at: MonotonicInstant,
}

/// How long the disk, the fence or the engine has until it is tried again.
const SETTLES_AGAIN_SECONDS: u32 = 5;

/// What a window keeps of the approvals.
#[derive(Default)]
pub(crate) struct ApprovalsWindow {
    /// The saved rules its settings page lists; `None` until it asked for them.
    saved_rules: Option<SavedRules>,
    /// Those that are being taken back.
    going: BTreeSet<SavedRuleView>,
    /// One that could not be, for this reason.
    kept: Option<(SavedRuleView, Message)>,
    /// The waiting requests whose card this window collapsed.
    collapsed: BTreeSet<ApprovalRequestId>,
    /// What the window's last background decision ended in, until read.
    outcome: Option<Result<Option<ApprovalReceipt>, ApprovalError>>,
}

impl WindowPart for ApprovalsWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.saved_rules = self.saved_rules.take().or(left.saved_rules);
        self.collapsed.extend(left.collapsed);
        self.outcome = self.outcome.take().or(left.outcome);
    }
}

impl ApprovalsWindow {
    /// The rules its settings page read last.
    pub(super) const fn saved_rules(&self) -> Option<&SavedRules> {
        self.saved_rules.as_ref()
    }

    /// Shows the waiting requests this window had collapsed again.
    pub(super) fn unfold(&mut self) {
        self.collapsed.clear();
    }

    /// Cached rules read for `(account_epoch, workspace)`, or `None` when stale.
    fn read_for(&self, account_epoch: AccountEpoch, workspace: Option<&WorkspaceId>) -> Option<&SavedRules> {
        self.saved_rules
            .as_ref()
            .filter(|saved| saved.account_epoch == account_epoch && saved.workspace.as_ref() == workspace)
    }
}

/// What the user allowed for good, as a window last read it: by the account signed in then, in the
/// workspace the window was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedRules {
    account_epoch: AccountEpoch,
    workspace: Option<WorkspaceId>,
    partitions: RulePartitions,
    /// Each with when it was saved; `None` when they cannot be read, and none of them counts.
    rules: Option<Vec<(SavedRuleView, SavedAt)>>,
}

fn listed_rules(partitions: &RulePartitions, document: &CapabilityRulesDocument) -> Vec<(SavedRuleView, SavedAt)> {
    partitions
        .listed(document)
        .into_iter()
        .map(|grant| {
            (
                SavedRuleView { action: grant.action, resource: grant.resource, is_everywhere: grant.is_everywhere },
                grant.saved_at,
            )
        })
        .collect()
}

/// What the approvals do for their own receipts.
pub(super) enum ApprovalsEffect {
    /// A rule was saved or taken back, or may have been: every window that lists the rules reads them again.
    RulesChanged,
    /// The desk is shown as it is: a decision did not say how it ended.
    ReadDesk,
    /// The folders of an answered card were looked at: the desk decides it.
    Decide(Box<Answer>, FoldersFound),
}

/// What a card was answered with, by the user or by what the user allowed before.
pub(super) struct Answer {
    window: Option<WindowId>,
    target: PresentedApproval,
    choice: ApprovalChoice,
    /// The card, unless it had gone by then.
    card: Option<PendingApproval>,
}

impl Answer {
    /// The folders it opens, which have to be what the card showed, and whom looking at them may keep
    /// waiting; `None` for one that opens none.
    fn folders(&self) -> Option<(LookUpOf, Vec<String>)> {
        let card = self.card.as_ref().filter(|_| self.choice != ApprovalChoice::Deny)?;
        let shown = card.facts.target_identity.as_ref()?;
        let of = LookUpOf::origin_or(self.target.origin.as_ref(), &card.session);
        Some((of, shown.iter().map(|target| target.requested_path.clone()).collect()))
    }

    /// The project whose task it lets run in the cloud, which is the user's consent for the project
    /// (ADR-021#data).
    fn dispatched_project(&self) -> Option<ProjectId> {
        let dispatches = self.card.as_ref()?.facts.canonical_tool_id.as_str() == CLOUD_DISPATCH;
        let agreed = dispatches && self.choice != ApprovalChoice::Deny;
        self.target.origin.as_ref().filter(|_| agreed).map(|origin| origin.project.clone())
    }
}

/// What each folder of an answer was, right after the answer.
type FoldersFound = BTreeMap<String, Result<DirectoryStat, DirectoryStatFailure>>;

/// A change of the desk.
pub(super) type DeskWork = Box<dyn FnOnce(&mut ApprovalDesk) -> Result<(), ApprovalError> + Send>;

impl ApprovalHost {
    pub(super) fn start(
        fence: EpochFence,
        journal: ApprovalDecisionJournalStore,
        replies: Option<Arc<dyn ApprovalReplyPort>>,
        policy: codepuppy_storage::PolicyJsonStores,
        protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    ) -> Self {
        let desk = ApprovalDesk::new(fence.clone(), Some(journal.clone()));
        let view = ApprovalsView::of(&desk);
        Self {
            view,
            computer_use: desk.computer_use().clone(),
            desk: Arc::new(Mutex::new(desk)),
            journal,
            replies,
            policy,
            protected,
            look_at: Arc::new(plan_directory),
            answered: BTreeSet::new(),
            fence,
            fence_due: false,
            settles_at: MonotonicInstant::from_nanos(0),
        }
    }

    /// What waits for the user, and the receipts.
    pub(in crate::application) const fn view(&self) -> &ApprovalsView {
        &self.view
    }

    pub(super) const fn journal(&self) -> &ApprovalDecisionJournalStore {
        &self.journal
    }

    pub(super) const fn policy(&self) -> &codepuppy_storage::PolicyJsonStores {
        &self.policy
    }

    pub(super) const fn protected(&self) -> &Arc<dyn Fn() -> ProtectedRoots + Send + Sync> {
        &self.protected
    }

    pub(super) const fn look_at(&self) -> &LookAtFolder {
        &self.look_at
    }

    /// Whether `request` has a card, or had one the user answered just now.
    pub(super) fn has(&self, request: &ApprovalRequestId) -> bool {
        self.answered.contains(request) || self.view.pending.iter().any(|pending| &pending.request == request)
    }

    /// Whether the desk still has to move on to the current identity. It takes nothing before that.
    pub(super) const fn is_behind(&self) -> bool {
        self.fence_due
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, ApprovalDesk> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The data root was emptied: no pending request or receipt survives, and `desk` takes over.
    pub(super) fn cleared(&mut self, desk: ApprovalDesk) {
        self.view = ApprovalsView::of(&desk);
        self.computer_use = desk.computer_use().clone();
        self.answered.clear();
        *self.lock() = desk;
        self.fence_due = false;
    }

    /// Publishes what the desk holds now.
    fn publish(&mut self) {
        let view = ApprovalsView::of(&self.lock());
        self.show(view);
    }

    /// Shows what the desk held. A card whose answer is on its way stays away. Until the desk itself is under the current
    /// fence, nothing it says is the current identity's.
    fn show(&mut self, mut view: ApprovalsView) {
        if view.fence == self.fence {
            view.pending.retain(|pending| !self.answered.contains(&pending.request));
            self.view = view;
        }
    }

    /// `work` on the desk with its `stores` for the decision lane, asked for in `window`; what ended is settled after it.
    /// It decides the request `decided`, whose card waits for the user again when nobody hears how that ended, and
    /// `remembers` it when it saves a rule.
    fn desk_job(
        &self,
        stores: DeskStores,
        window: Option<WindowId>,
        decided: Option<(ApprovalRequestId, Option<PendingApproval>)>,
        remembers: bool,
        work: impl FnOnce(&mut ApprovalDesk, &DeskStores) -> Result<Option<ApprovalReceipt>, ApprovalError> + Send + 'static,
    ) -> Job<Self> {
        let desk = Arc::clone(&self.desk);
        let (request, card) = decided.unzip();
        let ended = request.clone();
        let work = move || -> Settle<Self> {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            let result = work(&mut desk, &stores);
            let is_settled = stores.settle(&mut desk);
            let view = Box::new(ApprovalsView::of(&desk));
            Box::new(move |own, standing, effects| {
                if remembers || is_settled {
                    effects.look_again(ApprovalsEffect::RulesChanged);
                }
                if let Some(request) = ended {
                    own.answered.remove(&request);
                }
                if !standing.is_current() {
                    return None;
                }
                own.show(*view);
                let failure = result.as_ref().err().cloned().map(HostError::from);
                if let Some(part) = window.and_then(|window| own.window(window)) {
                    part.outcome = Some(result);
                }
                failure
            })
        };
        Job::on(LaneName::Decision, work).asked_in(window).if_lost(move |own, standing, effects| {
            if remembers {
                effects.look_again(ApprovalsEffect::RulesChanged);
            }
            if let Some(request) = request {
                own.answered.remove(&request);
            }
            if standing.is_current() {
                own.view.pending.extend(card.flatten());
                effects.look_again(ApprovalsEffect::ReadDesk);
            }
        })
    }

    /// The pending fence advance as work: the desk moves on to the current fence, settles what ended with the earlier
    /// one and is read again.
    fn fence_advance(
        &self,
        stores: DeskStores,
        clock: Arc<dyn ClockPort>,
    ) -> impl FnOnce() -> ApprovalsView + Send + use<> {
        let (desk, fence) = (Arc::clone(&self.desk), self.fence.clone());
        move || {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.fence_advanced(fence, clock.as_ref());
            stores.settle(&mut desk);
            ApprovalsView::of(&desk)
        }
    }
}

/// The ports of a decision whose folders were looked at before it: the desk itself waits for none of them.
struct LookedAt {
    project: ProjectDirectoryApprovals,
    found: FoldersFound,
}

impl DirectoryApprovalPorts for LookedAt {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        self.found.get(requested_path).cloned().unwrap_or(Err(DirectoryStatFailure::Unreadable))
    }

    fn grant_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        self.project.grant_fence_directories(directories, fence)
    }

    fn revoke_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        self.project.revoke_fence_directories(directories, fence)
    }
}

/// Where a card that waits for the user stands.
const CARD: &str = feature_conversation::APPROVAL;

/// The saved rules a window lists are those of its account and of the folder it is in.
const RULES: &[Scope] = &[Scope::Account, Scope::Window, Scope::Workspace];

impl Own<'_, ApprovalHost> {
    /// The rules `window` asked for are here. Those of an account or a project it has left are dropped.
    fn rules_read(&mut self, window: WindowId, standing: Standing, rules: SavedRules) {
        if standing.is_current()
            && let Some(part) = self.window(window)
        {
            part.saved_rules = Some(rules);
        }
    }

    /// `window` shows the requests it collapsed again.
    pub(super) fn unfold(&mut self, window: WindowId) {
        if let Some(part) = self.window(window) {
            part.unfold();
        }
    }
}

impl HostCore {
    pub(super) fn approvals_effect(&mut self, effect: ApprovalsEffect) -> Result<(), HostError> {
        match effect {
            ApprovalsEffect::RulesChanged => {
                self.follow_saved_rules(true);
                self.tool_rules_effect(ToolRulesEffect::Changed).ok();
            }
            ApprovalsEffect::ReadDesk => self.approvals.publish(),
            // The turn that asked was stopped meanwhile: nobody waits for it any more.
            ApprovalsEffect::Decide(answer, _) if self.server.is_settled(&answer.target.request) => {
                self.approvals.answered.remove(&answer.target.request);
            }
            ApprovalsEffect::Decide(answer, found) => {
                let request = answer.target.request.clone();
                if let Err(refused) = self.decide(*answer, found) {
                    // The user can answer it again.
                    self.approvals.answered.remove(&request);
                    self.approvals.publish();
                    return Err(refused.into());
                }
            }
        }
        Ok(())
    }

    fn desk_stores(&self) -> DeskStores {
        DeskStores {
            policy: self.approvals.policy.clone(),
            replies: self.approvals.replies.clone(),
            protected: Arc::clone(&self.approvals.protected),
            account: self.account.signed_in(),
            fence: self.fence(),
            engine: self.server.engine().cloned(),
        }
    }

    /// Has the desk do `work`, after every decision queued before it and whoever is signed in by then.
    pub(super) fn submit_desk_work(&mut self, work: DeskWork) -> Result<(), TaskSubmitError> {
        let work = move |desk: &mut ApprovalDesk, _: &DeskStores| work(desk).map(|()| None);
        self.submit(self.approvals.desk_job(self.desk_stores(), None, None, false, work).within(&[]))
    }

    /// Has the desk take back what is left of requests that are over, as it does after whatever it did. A lane that cannot
    /// take this now has something for it to do. What cannot be taken back yet is tried again after a while, for as long as
    /// anything is left.
    pub(super) fn settle_leftovers(&mut self) {
        self.approvals.settles_at = later(self.kernel.clock.monotonic(), SETTLES_AGAIN_SECONDS);
        if self.approvals.view.snapshot.has_leftovers() {
            self.submit_desk_work(Box::new(|_| Ok(()))).ok();
        }
    }

    /// Has what hung on the engines that are gone settled before another one starts, whoever asks for that one.
    pub(super) fn settle_before_engines(&self) {
        let Some(engines) = self.server.engine() else { return };
        let desk = Arc::clone(&self.approvals.desk);
        // Without one: what was written about a tool is taken back once an engine runs that keeps it.
        let stores = DeskStores { engine: None, replies: None, ..self.desk_stores() };
        engines.settle_first_with(move |next| {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.engine_starts(next);
            stores.settle(&mut desk);
        });
    }

    /// Advances the desk's fence on the decision lane, after every decision queued before it, and has the
    /// other ledgers looked at again on theirs. Nothing shown under the earlier identity can be decided any
    /// more, so the published requests go at once. A lane that cannot take the advance now gets it again on
    /// the next poll.
    pub(super) fn advance_approval_fence(&mut self, fence: EpochFence) {
        // Computer use ends now, not after the decisions queued before.
        self.approvals.computer_use.fence_changed(&fence);
        self.approvals.view.pending.clear();
        self.approvals.answered.clear();
        self.approvals.fence = fence;
        self.approvals.fence_due = true;
        self.submit_due_fence();
        self.outdate_ledgers();
    }

    /// Moves the desk on here when no lane took that. Off the frame only.
    pub(super) fn advance_fence_here(&mut self) {
        if self.approvals.fence_due {
            let writes = Arc::clone(&self.kernel.writes);
            let _writing = writes.enter(|_| {});
            let view = self.approvals.fence_advance(self.desk_stores(), Arc::clone(&self.kernel.clock))();
            self.approvals.fence_due = false;
            self.approvals.view = view;
        }
    }

    /// Hands the pending fence advance to the decision lane, if there is one and the lane takes it.
    /// Without one the desk is current, so its cards are brought up to date.
    pub(super) fn submit_due_fence(&mut self) {
        self.follow_transcripts();
        self.follow_saved_rules(false);
        if !self.approvals.fence_due {
            return self.follow_desk();
        }
        let advance = self.approvals.fence_advance(self.desk_stores(), Arc::clone(&self.kernel.clock));
        let work = move || -> Settle<ApprovalHost> {
            let view = Box::new(advance());
            Box::new(move |own, _, effects| {
                // Something may have been taken back here, or before the engine started.
                effects.look_again(ApprovalsEffect::RulesChanged);
                // Every decision queued before it has landed, so this holds what receipts of the
                // earlier fence were not allowed to publish.
                own.show(*view);
                None
            })
        };
        // A desk that did not move on still has to; the next poll or off-frame caller sees to it.
        let work = Job::on(LaneName::Decision, work).within(&[]).if_lost(|own, _, _| own.fence_due = true);
        if self.submit(work.lost_untold()).is_ok() {
            self.approvals.fence_due = false;
        }
    }

    /// The desk, unless a decision is on its way or an engine is about to start: then it is theirs. No frame waits for what
    /// they write, the next one looks again.
    pub(super) fn desk_at_once(&self) -> Option<MutexGuard<'_, ApprovalDesk>> {
        match self.approvals.desk.try_lock() {
            _ if self.kernel.lanes.decision.pending() > 0 => None,
            Ok(desk) => Some(desk),
            Err(TryLockError::Poisoned(desk)) => Some(desk.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Shows the connections the egress proxy holds now in every chat on screen, takes back the cards
    /// of those that no longer wait, passes on which calls were carried out, asks for no answer again whose card is gone,
    /// and answers what the user allowed for longer already.
    pub(super) fn follow_desk(&mut self) {
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref());
        let shown: BTreeSet<SessionId> = chats.filter_map(|chat| chat.session.clone()).collect();
        let (fence, clock) = (self.fence(), Arc::clone(&self.kernel.clock));
        let (view, answered) = {
            let Some(mut desk) = self.desk_at_once() else { return };
            let changed = desk.follow_held(&shown, &fence, clock.as_ref())
                | desk.carried_out(|session, call| self.conversation.snapshot().has_run_as_allowed(session, call));
            let is_new = |(target, _): &(PresentedApproval, _)| !self.approvals.answered.contains(&target.request);
            let view = changed.then(|| ApprovalsView::of(&desk));
            (view, desk.answered_before(clock.as_ref()).find(is_new))
        };
        if let Some(view) = view {
            self.approvals.show(view);
            self.settle_leftovers();
            self.kernel.redraw();
        } else if self.approvals.settles_at <= clock.monotonic() {
            self.settle_leftovers();
        }
        if !self.approvals.view.snapshot.waits_for_the_same_answer() {
            let told = ApprovalError::Permissions(codepuppy_permissions::DomainError::ReplyUnconfirmed);
            for window in self.windows.ids() {
                self.windows.take_back(window, Some(told.clone().into()));
            }
        }
        if let Some((target, choice)) = answered {
            // A lane that cannot take it now leaves the card, and the next poll tries again.
            self.submit_decision(None, target, choice).ok();
        }
    }

    /// Where the rules `window` lists and takes back are saved: under both names of the project its chat is
    /// in, and those for every project. The lookup may ask the engine or git, so it runs off the frame; while neither
    /// says what the project is called, nobody knows what is saved for it.
    pub(super) fn rule_partitions(
        &self,
        window: WindowId,
    ) -> impl FnOnce() -> Result<RulePartitions, Unanswered> + Send + 'static {
        let account = self.account.signed_in();
        let (project, projects) = (self.chat_project(window), EngineProjects::new(self.server.engine().cloned()));
        move || {
            let of_project = project.map(|(project_id, workspace, directory)| {
                let workspace_key = workspace.as_str().to_owned();
                let scope = ApprovalScope::Project { project_id, workspace_key };
                Ok(partitions_of(&scope, account.as_ref(), projects.name(&directory)?))
            });
            Ok(RulePartitions {
                of_project: of_project.transpose()?.unwrap_or_default(),
                everywhere: partition_of(&ApprovalScope::User, account.as_ref()).into_iter().collect(),
            })
        }
    }

    /// What the rules `window` lists now would have to be read for.
    fn rules_wanted(&self, state: &WindowState) -> (AccountEpoch, Option<WorkspaceId>) {
        (self.fence().account_epoch, state.chat.as_ref().map(|chat| chat.workspace.clone()))
    }

    /// What the window of `state` last read of the rules, unless it was for another account or another
    /// project.
    fn read_rules<'a>(&self, state: &'a WindowState) -> Option<&'a SavedRules> {
        let (account_epoch, workspace) = self.rules_wanted(state);
        state.parts.approvals().read_for(account_epoch, workspace.as_ref())
    }

    /// The saved rules as the settings page of `state` lists them; those of its project only while
    /// `is_everywhere` is not.
    pub(super) fn allowed_view(&self, state: &WindowState, is_everywhere: bool) -> AllowedView {
        let part = state.parts.approvals();
        let words = I18nCatalog::new(state.summary.locale);
        let project = state.chat.as_ref().map(|chat| folder_name(&chat.directory)).unwrap_or_default();
        let listed = self.read_rules(state).map(|saved| saved.rules.as_deref());
        let rules = listed.flatten().unwrap_or_default().iter();
        let row = |(rule, at): &(SavedRuleView, SavedAt)| {
            let added = allowed::day(at, |at| self.shell.offset_at(at));
            allowed::allowed_rule(rule.clone(), added, project, part.going.contains(rule), words)
        };
        AllowedView {
            rules: rules.filter(|(rule, _)| rule.is_everywhere || !is_everywhere).map(row).collect(),
            is_unread: listed == Some(None),
            failed: part.kept.clone(),
            has_folder_taken_back: self.folder_taken_back(),
        }
    }

    /// The user opened the page of the rules in `window`: they are read again, and one that was not taken back
    /// before is not spoken of any more.
    pub(super) fn open_saved_rules(&mut self, window: WindowId) {
        if let Some(part) = self.own::<ApprovalHost>().window(window) {
            part.kept = None;
        }
        self.observe_saved_rules(window);
    }

    /// Reads the rules `window` lists. A lane that is full leaves what is shown; the next poll asks again.
    fn observe_saved_rules(&mut self, window: WindowId) {
        let Some(state) = self.windows.get(&window) else { return };
        let (account_epoch, workspace) = self.rules_wanted(state);
        let shown = self.read_rules(state);
        let shown = shown.map(|saved| (saved.partitions.clone(), saved.rules.clone()));
        let of = (account_epoch, workspace.clone());
        let (look_up, policy) = (self.rule_partitions(window), self.approvals.policy.clone());
        let read = move || -> Settle<ApprovalHost> {
            let partitions = look_up().ok();
            let rules = partitions.as_ref().zip(policy.rules().ok());
            let rules = rules.map(|(partitions, document)| listed_rules(partitions, &document));
            let ((account_epoch, workspace), partitions) = (of, partitions.unwrap_or_default());
            let read = SavedRules { account_epoch, workspace, partitions, rules };
            Box::new(move |own, standing, _| {
                own.rules_read(window, standing, read);
                None
            })
        };
        let read = Job::on(LaneName::Folder, read).asked_in(window).within(RULES).lost_untold();
        if self.submit(read).is_ok()
            && let Some(part) = self.own::<ApprovalHost>().window(window)
        {
            if shown.is_none() {
                (part.going, part.kept) = (BTreeSet::new(), None);
            }
            let (partitions, rules) = shown.unwrap_or((RulePartitions::default(), Some(Vec::new())));
            part.saved_rules = Some(SavedRules { account_epoch, workspace, partitions, rules });
        }
    }

    /// Reads the rules again for every window that lists them, or only for those whose list is of another
    /// account or project than it is of now.
    fn follow_saved_rules(&mut self, changed: bool) {
        let lists = |state: &WindowState| {
            state.summary.surface == Surface::Settings && state.parts.settings().section() == SettingsSectionTab::Tools
        };
        let due = |state: &WindowState| {
            let read = state.parts.approvals().saved_rules.as_ref();
            let read = read.map(|saved| (saved.account_epoch, saved.workspace.clone()));
            lists(state) && (changed || read != Some(self.rules_wanted(state)))
        };
        let mut windows = self.windows.ids();
        windows.retain(|window| self.windows.get(window).is_some_and(due));
        windows.into_iter().for_each(|window| self.observe_saved_rules(window));
    }

    /// Takes back what the user allowed for good, wherever the page of `window` lists it from and under every
    /// name it was saved for: `listed` is the list as it was drawn, which may be of a project the window has
    /// left. It counts from the next call on, in the engine that runs too. The fence of that one still has a
    /// folder until the next turn, which is given another engine.
    pub(super) fn revoke_rule(
        &mut self,
        window: WindowId,
        rule: SavedRuleView,
        listed: Option<SavedRules>,
    ) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let listed = listed.or_else(|| self.read_rules(state).cloned());
        // Another account's stay as they are.
        let listed = listed.filter(|listed| listed.account_epoch == self.fence().account_epoch);
        let partitions = listed.ok_or(ApprovalError::RuleGone)?.partitions;
        let (going, lost) = (rule.clone(), rule.clone());
        let (policy, engine) = (self.approvals.policy.clone(), self.server.engine().cloned());
        let work = move || -> Settle<ApprovalHost> {
            let left = policy.take_back_rule(partitions.of(rule.is_everywhere), &rule.action, &rule.resource);
            // Also when it is not known to be gone: an engine started anew goes by what the disk says.
            if rule.action == EXTERNAL_DIRECTORY_ACTION
                && let Some(engine) = engine
            {
                engine.folder_taken_back();
            }
            let left = left.map(|document| listed_rules(&partitions, &document));
            Box::new(move |own, standing, effects| {
                effects.look_again(ApprovalsEffect::RulesChanged);
                let part = own.window(window)?;
                part.going.remove(&rule);
                match left {
                    Ok(rules) => {
                        if standing.is_current()
                            && let Some(saved) = &mut part.saved_rules
                            && saved.partitions == partitions
                        {
                            saved.rules = Some(rules);
                        }
                    }
                    // It is not known to be gone.
                    Err(failure) => part.kept = Some((rule, status::write_error(&failure))),
                }
                None
            })
        };
        // It is taken back whoever is signed in by then.
        let of = &[Scope::Window, Scope::Workspace];
        let work = Job::on(LaneName::Decision, work).asked_in(window).within(of).lost_untold();
        let work = work.if_lost(move |own, _, effects| {
            effects.look_again(ApprovalsEffect::RulesChanged);
            if let Some(part) = own.window(window) {
                part.going.remove(&lost);
                part.kept = Some((lost, Message::AppOperationUnconfirmed));
            }
        });
        self.submit(work)?;
        if let Some(part) = self.own::<ApprovalHost>().window(window) {
            part.kept = None;
            part.going.insert(going);
        }
        self.windows.redraw(window);
        Ok(())
    }

    /// See [`ApprovalsView::shown_in`].
    pub(super) fn shown_approval<'a>(&'a self, state: &'a WindowState) -> Option<&'a PendingApproval> {
        self.approvals.view.shown_in(self.conversation.snapshot(), state)
    }

    /// The card `window` drew, or what [`ApprovalsView::shown_in`] shows for it when it never drew one.
    fn presented_card(&self, window: WindowId) -> Result<PresentedApproval, HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        // Other cards stand in the same place.
        let drawn = state.pressed(|drawn| (drawn.approval.is_some() || drawn.find(CARD).is_some()).then_some(drawn));
        let target = match &state.presented {
            Some(_) => drawn.and_then(|drawn| drawn.approval.clone()),
            None => self.shown_approval(state).map(PendingApproval::presented),
        };
        let Some(target) = target else {
            if self.chat_session(window).is_none() {
                return Err(HostError::NoChatSession);
            }
            return Err(ApprovalError::Unknown.into());
        };
        // A card drawn under an identity that has gone decides nothing, wherever the desk is by now.
        if !target.fence.admits(&self.fence()) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        Ok(target)
    }

    /// The video whose upload the card on screen in `window` asks about. A page that showed no such
    /// card, or asked about another file, answers nothing.
    fn presented_upload(&self, window: WindowId) -> Option<PrefetchKey> {
        let state = self.windows.get(&window)?;
        let (key, card) = self.upload_card(window)?;
        let shown = match &state.presented {
            Some(_) => {
                let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
                let drawn = state.pressed(|drawn| drawn.find(CARD));
                drawn.is_some_and(|drawn| feature_conversation::is_card_of(drawn, &card, &catalog))
            }
            None => self.shown_approval(state).is_none(),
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
        let card = self.windows.get(&window).and_then(|state| self.shown_approval(state));
        let shown = card.map(|card| card.request.clone());
        let mut own = self.own::<ApprovalHost>();
        let (approvals, part) = own.both(window).ok_or(HostError::UnknownWindow)?;
        let waits =
            |request: &ApprovalRequestId| approvals.view.pending.iter().any(|pending| &pending.request == request);
        part.collapsed.retain(waits);
        match shown {
            Some(shown) => {
                part.collapsed.insert(shown);
            }
            None if part.collapsed.is_empty() => return Err(ApprovalError::Unknown.into()),
            None => part.collapsed.clear(),
        }
        self.kernel.redraw();
        Ok(())
    }

    /// Ends everything the user allowed computer use, at once: there is one screen, so stopping one
    /// chat stops the driver for all of them. An answer that is still on its way may allow it again,
    /// so the desk is told once more after that one.
    pub(super) fn stop_computer_use(&mut self) {
        self.approvals.computer_use.stop();
        if self.kernel.lanes.decision.pending() > 0 {
            self.computer_stopped();
        }
    }

    /// Queues the decision `choice` about `target` on the background lane. A folder it opens is looked at
    /// first, beside whatever is decided meanwhile.
    pub(super) fn submit_decision(
        &mut self,
        window: Option<WindowId>,
        target: PresentedApproval,
        choice: ApprovalChoice,
    ) -> Result<(), HostError> {
        let request = target.request.clone();
        if self.approvals.answered.contains(&request) {
            // Another window answered it since this one drew it, and hears so: the first answer decides.
            let late = |_: &mut ApprovalDesk, _: &DeskStores| Err(ApprovalError::Unknown);
            return Ok(self.submit(self.approvals.desk_job(self.desk_stores(), window, None, false, late))?);
        }
        let card = self.approvals.view.pending.iter().find(|pending| pending.request == request).cloned();
        let answer = Answer { window, target, choice, card };
        match answer.folders() {
            None => self.decide(answer, FoldersFound::new())?,
            Some((of, folders)) => self.look_before(answer, of, folders)?,
        }
        // Accepted: the card goes at once and the lane's view replaces this one when the decision
        // settled. A refused press keeps the card, so the user can answer it again.
        self.approvals.view.pending.retain(|pending| pending.request != request);
        self.approvals.answered.insert(request);
        if let Some(window) = window
            && let Some(part) = self.own::<ApprovalHost>().window(window)
        {
            part.outcome = None;
        }
        self.kernel.redraw();
        Ok(())
    }

    /// Has the `folders` of `answer` looked at, and then the desk decide it.
    fn look_before(&mut self, answer: Answer, of: LookUpOf, folders: Vec<String>) -> Result<(), TaskSubmitError> {
        let (window, request, card) = (answer.window, answer.target.request.clone(), answer.card.clone());
        let look_at = Arc::clone(&self.approvals.look_at);
        let look = move || -> Settle<ApprovalHost> {
            let found = folders.into_iter().map(|folder| (folder.clone(), look_at(&folder))).collect();
            Box::new(move |_, _, effects| {
                effects.raise(ApprovalsEffect::Decide(Box::new(answer), found));
                None
            })
        };
        // Nobody heard what they are, so the desk was not asked: the card waits for the user again.
        let look = Job::look(look).asked_in(window).if_lost(move |own, standing, _| {
            if own.answered.remove(&request) && standing.is_current() {
                own.view.pending.extend(card);
            }
        });
        self.look_up(of, look)
    }

    /// Hands `answer` to the desk, on the background lane. `found` is what its folders are.
    fn decide(&mut self, answer: Answer, found: FoldersFound) -> Result<(), TaskSubmitError> {
        let agreed = answer.dispatched_project();
        let Answer { window, target, choice, card } = answer;
        let (clock, ids) = (Arc::clone(&self.kernel.clock), Arc::clone(&self.kernel.ids));
        let remembers = choice.allows().as_ref().is_some_and(is_persistent);
        let (cloud, epoch) = (Arc::clone(self.cloud.host()), target.fence.account_epoch);
        let decided = Some((target.request.clone(), card));
        let allowed = Arc::clone(self.extensions.allowed_in_chats());
        let decision = self.approvals.desk_job(self.desk_stores(), window, decided, remembers, move |desk, stores| {
            let context = DecisionContext { account: stores.account.clone() };
            let installs = desk.installs_of(&target.request);
            let commands =
                desk.get(&target.request).map(|pending| pending.facts.normalized_resources.clone()).unwrap_or_default();
            let allowed = || allowed.lock().unwrap_or_else(PoisonError::into_inner);
            let is_allowed = choice.allows().is_some();
            let pending = desk.get(&target.request);
            match pending.and_then(|it| Some(it.package.as_ref()?.allowed(it.session.clone(), epoch))) {
                // The tool asks for the install as soon as the engine has the answer.
                Some(install) if is_allowed => allowed().allow(target.request.clone(), install),
                Some(install) => allowed().decline(&install),
                None => {}
            }
            let result = stores.with(Some(&target), found, |stores| {
                desk.decide(&target, choice, &context, stores, clock.as_ref(), ids.as_ref())
            });
            // One the engine may have heard of holds.
            let unconfirmed = ApprovalError::Permissions(codepuppy_permissions::DomainError::ReplyUnconfirmed);
            if result.as_ref().is_err_and(|error| *error != unconfirmed) {
                allowed().take_back(&target.request);
            }
            if let (Ok(Some(_)), Some(engine), true) = (&result, &stores.engine, remembers && !installs.is_empty()) {
                let grant = AllowedInstallGrant {
                    project: target.origin.as_ref().and_then(|origin| origin.engines.as_ref()),
                    directory: target.origin.as_ref().map(|origin| &origin.directory),
                    commands: &commands,
                    installs: &installs,
                };
                engine.allowed_for_good(target.fence.engine_generation, &grant);
            }
            if let (Ok(_), Some(project)) = (&result, agreed) {
                cloud.allow_project(epoch, project);
            }
            result
        });
        self.submit(decision)
    }

    /// Whether a request with `facts` from the engine of `source` can be decided here: that engine is
    /// the one that runs and the workspace the request names is open.
    pub(super) fn admit_request(&self, source: EngineGeneration, facts: &ApprovalFacts) -> Result<(), HostError> {
        let elsewhere = |directory| !self.workspace.is_root_open(directory);
        if !self.server.runs(source) || facts.workspace_directory.as_ref().is_some_and(elsewhere) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        Ok(())
    }

    /// The open workspace a request of `session` came from: the one its facts name, else the engine's own word
    /// about where the chat stands (never a folder that came only from a window or a deep link), else the one
    /// every window showing the session agrees on. What the engine calls its project is not looked up yet.
    pub(super) fn approval_origin(
        &self,
        session: &SessionId,
        directory: Option<&CanonicalDirectory>,
    ) -> Option<ApprovalOrigin> {
        let open = self.workspace.snapshot().open;
        let chats = self.conversation.snapshot();
        let from = match directory.or_else(|| engine_chat_folder(chats, session)) {
            Some(directory) => open.into_iter().find(|open| &open.directory == directory),
            None => {
                let mut shown = self
                    .windows
                    .values()
                    .filter_map(|state| state.chat.as_ref())
                    .filter(|chat| chat.session.as_ref().is_some_and(|chat| chats.is_in_chat(session, chat)))
                    .map(|chat| &chat.workspace);
                let workspace = shown.next()?;
                if shown.any(|other| other != workspace) {
                    return None;
                }
                open.into_iter().find(|open| &open.id == workspace)
            }
        }?;
        Some(ApprovalOrigin { project: from.project, workspace: from.id, directory: from.directory, engines: None })
    }

    /// The project and workspace an "always" answer to `target` is remembered for: the ones the
    /// request came from, as long as that workspace is open. Only a request that names none is
    /// remembered for the window's project, provided [`ApprovalsView::shown_in`] shows it there.
    fn remembered_in(
        &self,
        window: WindowId,
        target: &PresentedApproval,
    ) -> Result<(ProjectId, WorkspaceId), HostError> {
        let Some(origin) = &target.origin else {
            let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            if !self.shown_approval(state).is_some_and(|pending| pending.request == target.request) {
                return Err(ApprovalError::Unknown.into());
            }
            let (project, workspace, _) = self.chat_project(window).ok_or(HostError::NoWorkspace)?;
            return Ok((project, workspace));
        };
        let open = self.workspace.snapshot().open;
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
        core.finish_look_ups();
        core.finish_decisions();
        let state = core.windows.get_mut(&window).ok_or(ApprovalError::Unknown)?;
        // The caller is told how the decision ended; the window has nothing left to show.
        let failure = state.job_error.take();
        match core.own::<ApprovalHost>().window(window).and_then(|part| part.outcome.take()) {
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
            core.kernel.mark(StartupMilestone::InputReady);
            core.answer_upload(&video, answer != ApprovalAnswer::Deny);
            return Ok(());
        }
        let target = core.presented_card(window)?;
        let choice = match answer {
            ApprovalAnswer::AllowOnce => ApprovalChoice::Once,
            ApprovalAnswer::Deny => ApprovalChoice::Deny,
            ApprovalAnswer::AllowAlways => match target.always.clone() {
                Some(choice) => choice,
                None => {
                    let (project, workspace) = core.remembered_in(window, &target)?;
                    ApprovalChoice::Always { project, workspace_key: workspace.as_str().to_owned() }
                }
            },
        };
        core.kernel.mark(StartupMilestone::InputReady);
        core.submit_decision(Some(window), target, choice)
    }

    /// Allows computer use for the chat `window` shows, answering its computer-use card: later requests
    /// of that chat are answered without asking, until it is stopped ([`Self::computer_use`]), an hour
    /// has passed, the screen is locked, or the account or engine changes. Queued like a press.
    pub fn allow_computer_use_session(&self, window: WindowId) -> Result<(), HostError> {
        let core = &mut *self.core.borrow_mut();
        let target = core.presented_card(window)?;
        if target.always != Some(ApprovalChoice::Session) {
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
        if core.shown_approval(state).is_none() {
            core.upload_card(window)?;
        }
        Some(handle_approval_escape(focused == Some(feature_conversation::COMPOSER)))
    }

    /// What the user allowed the computer-use driver. The driver asks it before every call, and
    /// stopping it takes effect at once. Take the handle once: it waits for no decision.
    pub fn computer_use(&self) -> ComputerUse {
        self.core.borrow().approvals.computer_use.clone()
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
        let generation = self.core.borrow().server.generation();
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
        let projects = EngineProjects::new(core.server.engine().cloned());
        let origin = core.approval_origin(&session, facts.workspace_directory.as_ref());
        let origin =
            origin.map(|origin| ApprovalOrigin { engines: projects.name(&origin.directory).ok().flatten(), ..origin });
        {
            let mut desk = core.approvals.lock();
            desk.ask(request.clone(), session, facts, title.to_owned(), fence, clock.as_ref())?;
            desk.bind_origin(&request, origin);
        }
        core.approvals.publish();
        core.kernel.redraw();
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

/// The folder the engine itself reported for the chat of `session`, which is not always the one its project is
/// listed under; `None` when the engine has not listed that chat (so any folder in `chats` came only from
/// opening a window or deep link).
fn engine_chat_folder<'a>(chats: &'a SessionSnapshot, session: &SessionId) -> Option<&'a CanonicalDirectory> {
    if !chats.projects.is_known() {
        return None;
    }
    let root = chats.chat_of(session);
    let listed_by_engine = chats
        .projects(&[], |_| usize::MAX)
        .into_iter()
        .flat_map(|project| project.chats)
        .any(|entry| entry.chat.session == *root && entry.updated.is_some());
    chats.own_chat_folder(root).filter(|_| listed_by_engine)
}

/// What tests make of folders that do not answer.
#[cfg(test)]
impl ApprovalHost {
    pub(super) fn look_with(
        &mut self,
        look_at: impl Fn(&str) -> Result<DirectoryStat, DirectoryStatFailure> + Send + Sync + 'static,
    ) {
        self.look_at = Arc::new(look_at);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use std::path::Path;
    use std::time::Duration;

    use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_permissions::fingerprint::ApprovalAction;
    use codepuppy_permissions::rules::{CapabilityGrant, CapabilityRule, PolicyPartition, SavedAt};
    use codepuppy_storage::PolicyDocument;
    use codepuppy_ui::host::{Mods, Runtime};
    use codepuppy_ui::list_item_key;
    use feature_settings::allowed::{ALLOWED, ALLOWED_CONTENT};

    use super::*;
    use crate::application::input::tests::run_tool;
    use crate::shell::WindowShell;
    use crate::windows::ChatSlot;

    const TARGET: &str = "conversation/approval:target";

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
            normalized_resources: vec![request.to_owned()],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        };
        host.approval_asked(ApprovalRequestId::new(request).unwrap(), session.clone(), facts, request).unwrap();
    }

    /// What the approval card on screen is to allow.
    fn card(rt: &mut Runtime<WindowShell>) -> Option<String> {
        rt.invalidate();
        rt.frame(0.0);
        let page = rt.state.host().page(rt.state.window()).unwrap();
        page.component::<codepuppy_ui::components::ApprovalTarget>(TARGET).and_then(|asked| asked.target.clone())
    }

    /// Presses `key` as the window drew it last. The next frame polls and draws first, and only then hands
    /// the press on.
    fn press_as_drawn(rt: &mut Runtime<WindowShell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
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

        // Escape returns focus to the composer and never collapses the approval card.
        escape(&mut rt);
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));
        assert!(rt.elements().iter().any(|info| info.focused && info.key.as_deref() == Some("conversation/composer")));
        escape(&mut rt);
        assert_eq!(card(&mut rt).as_deref(), Some("apr_1"));
        collapse().unwrap();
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

    /// The button stands where that of the card before stood. A press made on that one says nothing about a
    /// request its user has not seen.
    #[test]
    fn a_press_decides_the_card_it_was_made_on_and_never_the_next_one() {
        let root = std::env::temp_dir().join("cp-approval-next-card");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let replies = Arc::<Replies>::default();
        let mut environment = HostEnvironment::system(|_| None);
        environment.approvals = Some(Arc::<Replies>::clone(&replies));
        let host = composition.desktop_host(crate::bootstrap::launch_config(None).unwrap(), environment);
        let session = SessionId::new("ses_1").unwrap();
        let (mut one, mut two) = (chat_window(&host, &session), chat_window(&host, &session));
        ask(&host, &session, "apr_1");
        ask(&host, &session, "apr_2");
        for rt in [&mut one, &mut two] {
            assert_eq!(card(rt).as_deref(), Some("apr_1"));
        }
        let allow = codepuppy_ui::approval_part_key(CARD, "allow-once");
        press_as_drawn(&mut one, &allow);
        host.flush_background();
        // The second window still shows it, and its next frame has the next request already.
        press_as_drawn(&mut two, &allow);
        host.flush_background();
        assert_eq!(*replies.0.lock().unwrap(), ["apr_1"], "nobody saw the second request yet");
        let waits: Vec<_> = host.pending_approvals().into_iter().map(|card| card.request).collect();
        assert_eq!(waits, [ApprovalRequestId::new("apr_2").unwrap()]);
        assert_eq!(card(&mut two).as_deref(), Some("apr_2"));
        press_as_drawn(&mut two, &allow);
        host.flush_background();
        assert_eq!(*replies.0.lock().unwrap(), ["apr_1", "apr_2"]);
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
        let page = host.page(window).unwrap();
        let content = |at| page.component::<codepuppy_ui::components::Text>(&list_item_key(ALLOWED_CONTENT, at));
        let words = |at| content(at).map(|text| text.words.clone());
        let rules = (0..).map_while(words).map(|words| match words {
            codepuppy_ui::ChoiceLabel::Text(rule) => rule,
            codepuppy_ui::ChoiceLabel::Message(words) => panic!("{words}"),
        });
        rules.collect()
    }

    fn revoke(host: &DesktopHost, window: WindowId, index: usize) {
        let listbox = ALLOWED;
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
        let mine = partitions_of(&scope, None, EngineProjects::default().name(&directory).unwrap());
        let user = partition_of(&ApprovalScope::User, None).unwrap();
        let elsewhere =
            partitions_of(&scope, None, EngineProjects::default().name(&repository("other")).unwrap())[1].clone();
        assert_eq!(mine.len(), 2, "the desktop's name of the project and the engine's");
        let policy = host.core.borrow().approvals.policy.clone();
        let both = vec![grant("shell", "cargo test"), grant("external_directory", "/work/other/*")];
        policy.save_rules(&mine, &both).unwrap();
        // Saved by the extension alone, and for every project.
        policy.save_rules(&mine[1..], &[grant("shell", "ls")]).unwrap();
        policy.save_rules(&[user.clone(), elsewhere.clone()], &[grant("shell", "cargo test")]).unwrap();

        assert_eq!(listed(&host, window), Vec::<String>::new());
        let permissions = SettingsAction::SelectSection(SettingsSectionTab::Tools);
        host.settings_action(window, permissions.clone()).unwrap();
        host.flush_background();
        assert_eq!(listed(&host, window), ["cargo test", "/work/other", "ls", "cargo test"]);

        let other = host.open_window(Surface::Settings).window();
        host.settings_action(other, permissions).unwrap();
        host.flush_background();
        revoke(&host, window, 0);
        for window in [window, other] {
            assert_eq!(listed(&host, window), ["/work/other", "ls", "cargo test"], "every window says so");
        }
        let resources = |partition: &PolicyPartition| -> Vec<String> {
            let document = policy.rules().unwrap();
            document.grants_for(partition).iter().map(|grant| grant.resource.clone()).collect()
        };
        assert_eq!(resources(&mine[0]), ["/work/other/*"]);
        assert_eq!(resources(&mine[1]), ["/work/other/*", "ls"]);
        assert_eq!(resources(&user), ["cargo test"], "it was allowed for every project besides");
        revoke(&host, window, 2);
        assert_eq!(resources(&user), Vec::<String>::new());
        assert_eq!(resources(&elsewhere), ["cargo test"], "another project keeps its own");

        revoke(&host, window, 1);
        revoke(&host, window, 0);
        assert_eq!((listed(&host, window), host.job_error(window)), (Vec::new(), None));
        assert!(mine.iter().all(|partition| resources(partition).is_empty()));
    }

    /// The page finds a rule by its row. A press means the rule its window drew there, where it was drawn from,
    /// whatever the row holds by now.
    #[test]
    fn a_press_takes_back_the_rule_its_window_drew_there_and_no_other() {
        let (folder, elsewhere) = (repository("drawn"), repository("drawn-elsewhere"));
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
        let policy = host.core.borrow().approvals.policy.clone();
        let kept = |partitions: &[PolicyPartition]| -> Vec<String> {
            let document = policy.rules().unwrap();
            document.grants_for(&partitions[0]).iter().map(|grant| grant.resource.clone()).collect()
        };
        let show = |window| {
            let permissions = SettingsAction::SelectSection(SettingsSectionTab::Tools);
            host.settings_action(window, permissions).unwrap();
            host.flush_background();
        };
        let draw = |rt: &mut Runtime<WindowShell>| {
            rt.invalidate();
            rt.frame(0.0);
            rt.settle_all();
        };
        let [mut one, mut two] =
            [(); 2].map(|()| host.open_window(Surface::Settings).headless((1280.0, 1800.0), Env::new(false, 2.0)));
        let window = two.state.window();
        // Where the rules of the project `window` is in are saved.
        let saved_in = || {
            let (project_id, workspace, directory) = host.core.borrow().chat_project(window).unwrap();
            let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
            partitions_of(&scope, None, EngineProjects::default().name(&directory).unwrap())
        };
        let mine = saved_in();
        policy.save_rules(&mine, &["cargo test", "ls", "make"].map(|command| grant("shell", command))).unwrap();
        for rt in [&mut one, &mut two] {
            show(rt.state.window());
            draw(rt);
        }
        let take_back = |entry| list_item_key(ALLOWED, entry);
        press_as_drawn(&mut one, &take_back(0));
        host.flush_background();
        assert_eq!(kept(&mine), ["ls", "make"]);

        // The second window drew the rule that has gone since. Its frame has the shorter list already.
        press_as_drawn(&mut two, &take_back(0));
        host.flush_background();
        assert_eq!(kept(&mine), ["ls", "make"], "the row it was pressed in has another rule by now");
        draw(&mut two);
        press_as_drawn(&mut two, &take_back(0));
        host.flush_background();
        assert_eq!(kept(&mine), ["make"]);

        // The window went to another project since, where the same is allowed.
        draw(&mut two);
        let path = elsewhere.as_str().to_owned();
        host.workspace_action(window, feature_workspace::FeatureAction::OpenDirectory { path }).unwrap();
        host.flush_background();
        let other = saved_in();
        assert_ne!(mine, other);
        policy.save_rules(&other, &[grant("shell", "make")]).unwrap();
        show(window);
        press_as_drawn(&mut two, &take_back(0));
        host.flush_background();
        assert_eq!((kept(&mine), kept(&other)), (Vec::new(), vec![String::from("make")]));
        assert_eq!((listed(&host, window), host.job_error(window)), (vec![String::from("make")], None));
    }

    /// The answers the engine was given, in order.
    #[derive(Default)]
    struct Replies(Mutex<Vec<String>>);

    type ReplyResult = Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_permissions::DomainError>>;

    impl ApprovalReplyPort for Replies {
        fn reply_once(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
            self.0.lock().unwrap().push(request.as_str().to_owned());
            Ok(())
        }

        fn reply_reject(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
            panic!("{} was refused", request.as_str());
        }
    }

    /// A repository git waits in for as long as its settings are a pipe nobody writes.
    pub(in crate::application) struct SlowRepository {
        settings: std::path::PathBuf,
        kept: std::path::PathBuf,
    }

    impl SlowRepository {
        /// One that answers still.
        pub(in crate::application) fn quick(name: &str) -> (CanonicalDirectory, Self) {
            let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
            let folder = std::env::temp_dir().join(format!("cp-slow-repository-{started}-{name}"));
            let make = r#"git init -q "$1" && cd "$1" && git remote add origin "https://git.example.com/$2" && pwd -P"#;
            let made = run_tool("/bin/sh", &["-c", make, "sh", folder.to_str().unwrap(), name], &std::env::temp_dir());
            let folder = CanonicalDirectory::new(made.trim_end()).unwrap();
            let store = Path::new(folder.as_str()).join(".git");
            (folder, Self { settings: store.join("config"), kept: store.join("kept") })
        }

        fn new(name: &str) -> (CanonicalDirectory, Self) {
            let (folder, repository) = Self::quick(name);
            repository.waits();
            (folder, repository)
        }

        /// Git waits from now on.
        pub(in crate::application) fn waits(&self) {
            self.make(r#"mv "$1" "$2" && mkfifo "$1""#);
        }

        /// Opened for both, a pipe waits for nobody. Git reads its end as this closes it, and from then on the
        /// real settings.
        pub(in crate::application) fn answers(&self) {
            self.make(r#"exec 3<>"$1" && mv "$2" "$1""#);
        }

        fn make(&self, script: &str) {
            let [settings, kept] = [&self.settings, &self.kept].map(|file| file.to_str().unwrap());
            run_tool("/bin/sh", &["-c", script, "sh", settings, kept], &std::env::temp_dir());
        }
    }

    /// Git does not say what the repository is called, by which the engine has what was allowed in it. That is not that
    /// nothing was: the page says that it cannot tell, and once git answers it lists the rule.
    #[test]
    fn the_rules_of_a_repository_that_does_not_answer_are_not_told_to_be_none() {
        let (folder, slow) = SlowRepository::quick("rules");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let project_id = codepuppy_engine::project_of(&folder).unwrap();
        let policy = host.core.borrow().approvals.policy.clone();
        let of_the_engine = {
            let (own, workspace, _) = host.core.borrow().chat_project(window).unwrap();
            let scope = ApprovalScope::Project { project_id: own, workspace_key: workspace.as_str().to_owned() };
            partitions_of(&scope, None, project_id)[1].clone()
        };
        policy.save_rules(&[of_the_engine], &[grant("shell", "ls")]).unwrap();
        let seen = || {
            host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
            host.flush_background();
            let core = host.core.borrow();
            let shown = core.allowed_view(core.windows.get(&window).unwrap(), false);
            (shown.is_unread, shown.rules.len())
        };
        slow.waits();
        let unread = seen();
        slow.answers();
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::General)).unwrap();
        assert_eq!((unread, seen()), ((true, 0), (false, 1)));
    }

    /// Does `act` while somebody else is at the desk of `host`. Whether it waited for them.
    pub(in crate::application) fn waits_at_a_taken_desk<T>(host: &DesktopHost, act: impl FnOnce() -> T) -> bool {
        let desk = Arc::clone(&host.core.borrow().approvals.desk);
        let ((taken, is_taken), (done, is_done)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        let other = std::thread::spawn(move || {
            let _desk = desk.lock().unwrap();
            taken.send(()).unwrap();
            is_done.recv_timeout(Duration::from_secs(10)).is_err()
        });
        is_taken.recv().unwrap();
        act();
        done.send(()).ok();
        other.join().unwrap()
    }

    /// An engine is about to start, and the disk takes its time over what is taken back before that. No frame waits for it.
    #[test]
    fn no_frame_waits_for_whoever_is_at_the_desk() {
        let root = std::env::temp_dir().join("cp-approval-desk-taken");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        ask(&host, &SessionId::new("ses_1").unwrap(), "apr_1");
        assert!(!waits_at_a_taken_desk(&host, || host.poll_background()));
    }

    /// The name of a project is looked up on a disk that may not answer. Nobody else's answer waits for it.
    #[test]
    fn an_approval_elsewhere_is_answered_while_the_page_still_looks_its_project_up() {
        let (folder, slow) = SlowRepository::new("page");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let replies = Arc::<Replies>::default();
        let mut environment = HostEnvironment::system(|_| None);
        environment.approvals = Some(Arc::<Replies>::clone(&replies));
        let config = crate::bootstrap::launch_config(Some(Path::new(folder.as_str()))).unwrap();
        let host = composition.desktop_host(config, environment);
        let page = host.open_window(Surface::Settings).window();
        let (project_id, workspace, _) = host.core.borrow().chat_project(page).unwrap();
        let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
        let policy = host.core.borrow().approvals.policy.clone();
        policy.save_rules(&[partition_of(&scope, None).unwrap()], &[grant("shell", "cargo test")]).unwrap();
        let session = SessionId::new("ses_1").unwrap();
        let chat = chat_window(&host, &session).state.window();
        ask(&host, &session, "apr_1");

        host.settings_action(page, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        host.poll_background();
        host.submit_approval(chat, ApprovalAnswer::AllowOnce).unwrap();
        let asked = std::time::Instant::now();
        while replies.0.lock().unwrap().is_empty() {
            assert!(asked.elapsed().as_secs() < 20, "nobody is answered");
            std::thread::sleep(std::time::Duration::from_millis(5));
            host.poll_background();
        }
        assert_eq!(listed(&host, page), Vec::<String>::new(), "the page waited for its project first");
        slow.answers();
        host.flush_background();
        assert_eq!(*replies.0.lock().unwrap(), ["apr_1"]);
        assert_eq!(listed(&host, page), ["cargo test"]);
        assert_eq!((host.job_error(page), host.job_error(chat)), (None, None));
    }

    /// The engine says nothing to an answer for good, then that nobody waits for it, and ends without another word. A call
    /// that was carried out had been let through, so its rule stays, also in the next run. Of one that failed nobody knows,
    /// nor of a script, which goes on when something it asks for is refused.
    #[test]
    fn a_rule_stays_when_its_call_was_carried_out_although_nobody_confirmed_the_answer() {
        use codepuppy_contracts::entities::{MessageId, RiskClassification, ToolAuthority, ToolLocation};
        use codepuppy_session::timeline::{EventSeq, LiveEvent, MessageRole, PartPayload, TimelineEvent};
        use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus};

        struct Silent;
        impl ApprovalReplyPort for Silent {
            fn reply_once(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
                let correlation_id = request.as_str().to_owned();
                Err(MutationFailure::Ambiguous {
                    correlation_id,
                    cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
                })
            }

            fn reply_reject(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
                panic!("{} was refused", request.as_str());
            }
        }

        for is_next_run in [false, true] {
            let folder = repository(&format!("unconfirmed-{is_next_run}"));
            let layout = DataRootLayout {
                channel: BuildChannel::Dev,
                root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
            };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let mut environment = HostEnvironment::system(|_| None);
            environment.approvals = Some(Arc::new(Silent));
            let config = crate::bootstrap::launch_config(Some(Path::new(folder.as_str()))).unwrap();
            let host = composition.desktop_host(config, environment);
            let window = host.open_window(Surface::Conversation).window();
            let session = SessionId::new("ses_1").unwrap();
            host.core.borrow_mut().windows.get_mut(&window).unwrap().chat.as_mut().unwrap().session =
                Some(session.clone());
            let (saved_in, policy) = {
                let core = host.core.borrow();
                (core.rule_partitions(window)().unwrap().of_project, core.approvals.policy.clone())
            };
            let allowed = || -> Vec<String> {
                policy.rules().unwrap().grants_in(&saved_in).into_iter().map(|grant| grant.resource.clone()).collect()
            };
            let (message_id, mut seq) = (MessageId::new("msg_1").unwrap(), 0);
            let mut says = |event| {
                seq += 1;
                let generation = host.core.borrow().server.generation();
                host.session_live_event(session.clone(), LiveEvent { generation, seq: EventSeq::new(seq), event });
            };
            let (role, turn_id) = (MessageRole::Assistant, None);
            says(TimelineEvent::ExecutionStarted { turn_id: None });
            says(TimelineEvent::MessageStarted { message_id: message_id.clone(), role, turn_id });

            let mut written = Vec::new();
            let calls = [
                ("cargo bench", "builtin:shell", ToolCallStatus::Error),
                ("cargo doc", "builtin:execute", ToolCallStatus::Completed),
                ("cargo test", "builtin:shell", ToolCallStatus::Completed),
            ];
            for (command, tool, status) in calls {
                written.push(command.to_owned());
                let (request, call) = (ApprovalRequestId::new(command).unwrap(), PartId::new(command).unwrap());
                ask(&host, &session, command);
                host.core.borrow().approvals.lock().note(&request, |pending| pending.call = Some(call.clone()));
                let unconfirmed = ApprovalError::from(codepuppy_permissions::DomainError::ReplyUnconfirmed);
                assert_eq!(host.answer_approval(window, ApprovalAnswer::AllowAlways), Err(unconfirmed.into()));
                assert_eq!((host.pending_approvals().len(), allowed()), (1, written.clone()), "it can be sent again");
                let over = move |desk: &mut ApprovalDesk| {
                    desk.settled_by_engine(&request, None);
                    Ok(())
                };
                host.core.borrow_mut().submit_desk_work(Box::new(over)).unwrap();
                host.flush_background();
                assert_eq!((host.pending_approvals(), allowed()), (vec![], written.clone()), "nobody knows yet");
                says(TimelineEvent::PartUpserted {
                    message_id: message_id.clone(),
                    part_id: call,
                    part: PartPayload::ToolCall(Box::new(ReportedToolCall {
                        canonical_id: CanonicalToolId::new(tool).unwrap(),
                        origin: ToolOrigin::Builtin,
                        claimed_authority: ToolAuthority::NotAsserted,
                        location: ToolLocation::Local,
                        risk: RiskClassification::Mid,
                        status,
                        title: String::from("shell"),
                        summary: command.to_owned(),
                        facts: CallFacts::default(),
                    })),
                });
                host.poll_background();
                host.flush_background();
                assert_eq!(allowed(), written, "{command}: the engine may still say it");
            }
            if is_next_run {
                // It has only what the disk says.
                drop(host);
                let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
                let next = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
                next.flush_background();
            } else {
                let next = EngineGeneration::new(host.core.borrow().server.generation().get() + 1);
                host.core.borrow_mut().advance_engine_generation(next);
                host.flush_background();
            }
            assert_eq!(allowed(), ["cargo test"], "in the next run: {is_next_run}");
        }
    }

    /// The names a rule was granted under stay with it. What the disk says of the project as the rule is
    /// taken back, or as the page lists it, changes nothing.
    #[test]
    fn a_rule_is_taken_back_under_the_names_it_was_granted_for_whatever_the_project_is_called_by_then() {
        let folder = repository("renamed");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let start = || {
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let host = crate::desktop_host(&composition, Some(Path::new(folder.as_str()))).unwrap();
            let window = host.open_window(Surface::Settings).window();
            (host, window)
        };
        let show = |host: &DesktopHost, window| {
            host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
            host.flush_background();
        };
        let rename = |from, to| run_tool("/bin/mv", &[from, to], Path::new(folder.as_str()));
        let (host, window) = start();
        let (project_id, workspace, directory) = host.core.borrow().chat_project(window).unwrap();
        let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
        let names = partitions_of(&scope, None, EngineProjects::default().name(&directory).unwrap());
        assert_eq!(names.len(), 2);
        let policy = host.core.borrow().approvals.policy.clone();
        let allowed = [grant("shell", "cargo test"), grant("shell", "ls")];
        policy.save_rules(&names, &allowed).unwrap();
        let left = |partition: &PolicyPartition| -> Vec<String> {
            policy.rules().unwrap().grants_for(partition).iter().map(|grant| grant.resource.clone()).collect()
        };

        // The page lists the rule, then the project cannot be told for a moment.
        show(&host, window);
        assert_eq!(listed(&host, window), ["cargo test", "ls"]);
        rename(".hg", "away");
        revoke(&host, window, 0);
        rename("away", ".hg");
        assert_eq!(host.job_error(window), None);
        assert_eq!((left(&names[0]), left(&names[1])), (vec!["ls".to_owned()], vec!["ls".to_owned()]));

        // It cannot be told as the page is opened either, by a later start.
        drop(host);
        rename(".hg", "away");
        let (host, window) = start();
        show(&host, window);
        assert_eq!(listed(&host, window), ["ls"]);
        revoke(&host, window, 0);
        rename("away", ".hg");
        assert_eq!((listed(&host, window), host.job_error(window)), (Vec::new(), None));
        assert_eq!((left(&names[0]), left(&names[1])), (Vec::new(), Vec::new()));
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
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        host.flush_background();
        assert_eq!(listed(&host, window), ["ls"]);
        policy.commit(PolicyDocument::CapabilityRules, b"{ \"version\": 99 }").unwrap();
        revoke(&host, window, 0);
        let page = host.page(window).unwrap();
        let said = page.component::<codepuppy_ui::components::InlineNotice>("settings/allowed-failed").unwrap();
        assert_eq!(said.words, codepuppy_ui::Message::AppRecordUnreadable.into());
        let kept = policy.read(PolicyDocument::CapabilityRules);
        assert_eq!(kept, Ok(RawReadOutcome::Bytes(b"{ \"version\": 99 }".to_vec())));
    }

    /// Repair Item 5 (SPEC-tool-network-egress BR-11, AC-14 / U-43):
    /// with no open chat, no card appears and the connection waits its full 45s then fails with timeout;
    /// opening a chat before 45s shows the card; switching a chat window to Settings keeps the card visible
    /// via `ApprovalsView::shown_in` and never destroys the waiting connection.
    #[test]
    fn egress_connection_waits_45s_without_chat_shows_when_opened_and_survives_switching_to_settings() {
        use std::sync::mpsc;
        use std::time::Duration;

        use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
        use codepuppy_contracts::primitives::UtcTimestamp;
        use codepuppy_platform::OsSecretSource;
        use codepuppy_platform::proxy::{DirectDialer, EgressDecision, EgressDenyReason, EgressProxyHost, ProxyFence};

        use crate::application::approval_desk::EgressDesk;
        use crate::composition::egress::EgressListener;

        let folder = repository("egress-br11-ac14");
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(std::path::PathBuf::from(format!("{}-data", folder.as_str()))).unwrap(),
        };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)));
        let mut environment = HostEnvironment::system(|_| None);
        environment.clock = clock.clone();
        let config = crate::bootstrap::launch_config(Some(Path::new(folder.as_str()))).unwrap();
        let host = composition.desktop_host(config, environment);

        let ids = Arc::new(SequentialIdMint::default());
        let desk =
            EgressDesk::new(composition.policy.clone(), clock.clone(), ids, Arc::new(DirectDialer::default()), [9; 16]);
        let fence = ProxyFence {
            account_epoch: host.core.borrow().fence().account_epoch,
            engine_generation: host.core.borrow().fence().engine_generation,
        };
        let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
        desk.listen(&proxy, fence).unwrap();
        host.serve_egress(Arc::clone(&desk));

        // 1) No window has an open chat: connection must wait 45s (NOT fail fast) with no card, then time out.
        let settings_only = host.open_window(Surface::Settings).window();
        host.core.borrow_mut().windows.get_mut(&settings_only).unwrap().chat = None;
        host.poll_background();

        let (tx1, rx1) = mpsc::channel();
        let desk1 = Arc::clone(&desk);
        let t1 = std::thread::spawn(move || {
            let outcome = desk1.await_for_test(fence, "nobody-watching.example.com", 443, &|| true);
            tx1.send(outcome).ok();
        });
        let started = std::time::Instant::now();
        while desk.held().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5), "connection never entered gate");
            std::thread::sleep(Duration::from_millis(5));
        }
        clock.advance_millis(44_999);
        assert_eq!(
            rx1.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "BR-11/AC-14: with no chat open, connection must wait its full 45s, not fail immediately"
        );
        host.poll_background();
        assert!(host.pending_approvals().is_empty(), "BR-11: no card when nobody looks at a chat");
        clock.advance_millis(1);
        assert_eq!(
            rx1.recv_timeout(Duration::from_secs(5)),
            Ok(EgressDecision::Deny { reason: EgressDenyReason::ApprovalTimeout }),
            "BR-11: after 45s timeout without viewer, connection fails with ApprovalTimeout"
        );
        t1.join().unwrap();

        // 2) Opening a chat before 45s shows the card; switching to Settings keeps it visible and waiting.
        let (tx2, rx2) = mpsc::channel();
        let desk2 = Arc::clone(&desk);
        let t2 = std::thread::spawn(move || {
            let outcome = desk2.await_for_test(fence, "opens-before-deadline.example.com", 443, &|| true);
            tx2.send(outcome).ok();
        });
        let started = std::time::Instant::now();
        while desk.held().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5), "second connection never held");
            std::thread::sleep(Duration::from_millis(5));
        }
        clock.advance_millis(10_000);
        host.poll_background();
        assert!(host.pending_approvals().is_empty(), "still no chat open at 10s");

        let session = SessionId::new("ses_opened_in_time").unwrap();
        let mut rt = chat_window(&host, &session);
        let window = rt.state.window();
        host.poll_background();
        assert_eq!(host.pending_approvals().len(), 1, "opening a chat before 45s shows the card");
        rt.frame(0.0);
        let idle_scope = match host
            .page(window)
            .unwrap()
            .component::<codepuppy_ui::components::Text>("conversation/approval:scope")
            .map(|t| &t.words)
        {
            Some(codepuppy_ui::ChoiceLabel::Text(words)) => words.clone(),
            other => panic!("expected rendered scope detail on idle egress card, got {other:?}"),
        };
        assert!(
            idle_scope.contains("此时没有对话在运行工具")
                && idle_scope.contains("连接器或语言服务")
                && idle_scope.contains("到应用退出为止"),
            "AC-14 idle egress card must explain idle state, background origin and until-quit duration: {idle_scope}"
        );

        // Switching the window to Settings must NOT destroy the card or fail the waiting connection.
        host.set_surface(window, Surface::Settings);
        host.poll_background();
        assert_eq!(
            rx2.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "switching to Settings must not destroy a waiting connection"
        );
        assert_eq!(host.pending_approvals().len(), 1, "card stays pending while on Settings");
        {
            let core = host.core.borrow();
            let state = core.windows.get(&window).unwrap();
            let request = &host.pending_approvals()[0].request;
            assert!(
                core.approvals.view.is_visible_in(core.conversation.snapshot(), state, request),
                "ApprovalsView::is_visible_in governs card visibility on Settings"
            );
            assert!(core.shown_approval(state).is_some(), "ApprovalsView::shown_in shows the card on Settings");
        }

        // Approving lets the waiting connection through.
        host.answer_approval(window, ApprovalAnswer::AllowOnce).unwrap();
        assert_eq!(
            rx2.recv_timeout(Duration::from_secs(5)),
            Ok(EgressDecision::Approved),
            "answering the card lets the waiting connection through"
        );
        t2.join().unwrap();
    }

    #[test]
    fn looked_at_rolls_back_only_newly_added_folder_rule_when_unconfirmed_always_is_refused() {
        use codepuppy_permissions::directory_fence::{DirectoryTargetIdentity, DirectoryTargets};
        use codepuppy_permissions::rules::AccountPartition;
        use codepuppy_storage::PolicyJsonStores;
        use codepuppy_storage::io::WriteHardening;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct HideOnSecondSync {
            hide: AtomicBool,
        }
        impl WriteHardening for HideOnSecondSync {
            fn restrict_to_owner(&self, _: &std::path::Path) -> std::io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, dir: &std::path::Path) -> std::io::Result<()> {
                if self.hide.load(Ordering::SeqCst) {
                    run_tool("/bin/chmod", &["000", &dir.to_string_lossy()], &std::env::temp_dir());
                    return Err(std::io::ErrorKind::Other.into());
                }
                Ok(())
            }
        }

        let make = "cd \"$(mktemp -d \"./cp-looked-at.XXXXXX\")\" && mkdir -p project keep extra && pwd -P";
        let base = run_tool("/bin/sh", &["-c", make], &std::env::temp_dir());
        let base = std::path::PathBuf::from(base.trim_end());
        let project = CanonicalDirectory::new(base.join("project").to_str().unwrap()).unwrap();
        let keep_dir = CanonicalDirectory::new(base.join("keep").to_str().unwrap()).unwrap();
        let extra_dir = CanonicalDirectory::new(base.join("extra").to_str().unwrap()).unwrap();

        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(base.join("data")).unwrap() };
        let mut composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let hardening = Arc::new(HideOnSecondSync { hide: AtomicBool::new(false) });
        composition.policy = PolicyJsonStores::new(&composition.layout, hardening.clone());
        let policy_dir = composition.policy.path(PolicyDocument::CapabilityRules).parent().unwrap().to_path_buf();

        let replies = Arc::<Replies>::default();
        let mut env = HostEnvironment::system(|_| None);
        env.approvals = Some(Arc::<Replies>::clone(&replies));
        let config = crate::bootstrap::launch_config(Some(Path::new(project.as_str()))).unwrap();
        let host = composition.desktop_host(config, env);
        let session = SessionId::new("ses_looked_at").unwrap();
        let shell = host.open_window_in(project.clone());
        let window = shell.window();
        host.core.borrow_mut().windows.get_mut(&window).unwrap().chat.as_mut().unwrap().session = Some(session.clone());
        let mut rt = shell.headless((960.0, 800.0), Env::new(false, 1.0));
        host.flush_background();

        let target_of = |dir: &CanonicalDirectory| {
            let found = codepuppy_platform::plan_directory(dir.as_str()).unwrap();
            DirectoryTargetIdentity {
                requested_path: dir.as_str().to_owned(),
                canonical_dir: found.canonical_dir,
                device_id: found.device_id,
                inode_id: found.inode_id,
                is_there: found.is_there,
                is_protected_subpath: false,
            }
        };

        // 1) Permanently allow `keep_dir` through HostCore -> ApprovalsEffect::Decide -> LookedAt.
        let facts1 = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin:write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![format!("{}/*", keep_dir.as_str())],
            binding_evidence_digest: None,
            workspace_directory: Some(project.clone()),
            target_identity: DirectoryTargets::new(vec![target_of(&keep_dir)]),
        };
        host.approval_asked(ApprovalRequestId::new("apr_keep").unwrap(), session.clone(), facts1, "write").unwrap();
        assert_eq!(card(&mut rt), Some(format!("{}/*", keep_dir.as_str())));
        host.answer_approval(window, ApprovalAnswer::AllowAlways).unwrap();
        host.flush_background();

        // 2) Compound folder request `[keep_dir, extra_dir]`: save lands on disk with Ambiguous read-back failure;
        // subsequent `AllowOnce` through `LookedAt` rolls back `extra_dir` while preserving `keep_dir`!
        hardening.hide.store(true, Ordering::SeqCst);
        let facts2 = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin:write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![format!("{}/*", keep_dir.as_str()), format!("{}/*", extra_dir.as_str())],
            binding_evidence_digest: None,
            workspace_directory: Some(project),
            target_identity: DirectoryTargets::new(vec![target_of(&keep_dir), target_of(&extra_dir)]),
        };
        host.approval_asked(ApprovalRequestId::new("apr_both").unwrap(), session, facts2, "write").unwrap();
        rt.invalidate();
        rt.frame(0.0);
        assert!(host.answer_approval(window, ApprovalAnswer::AllowAlways).is_err());

        hardening.hide.store(false, Ordering::SeqCst);
        run_tool("/bin/chmod", &["700", &policy_dir.to_string_lossy()], &std::env::temp_dir());
        rt.invalidate();
        rt.frame(0.0);
        host.answer_approval(window, ApprovalAnswer::AllowOnce).unwrap();
        host.flush_background();

        let reopened = PolicyJsonStores::new(&composition.layout, Arc::new(crate::composition::PlatformWriteHardening));
        assert_eq!(
            reopened.folders_of(&AccountPartition::Anonymous),
            [keep_dir],
            "what the failed answer added is `extra_dir`, and `keep_dir` was allowed before it"
        );
        run_tool("/bin/rm", &["-rf", &base.to_string_lossy()], &std::env::temp_dir());
    }
}
