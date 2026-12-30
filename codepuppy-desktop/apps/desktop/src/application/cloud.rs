//! Cloud use cases: first-party tool calls, read-only reconciliation, job status, video questions,
//! the transcripts of attached videos, the chat archive with its keywords, and consent.
//!
//! Whatever asks the network runs on the cloud lane with handles taken on the host's thread
//! ([`CloudDesk`]), so no window, automation or engine caller waits for it. The desk belongs to the
//! account it was taken under: work that starts after the account changed sends nothing, and an
//! answer that arrives after it goes on the record of the account that asked, never to the new one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use codepuppy_account::{AccountStatusV1, CredentialGeneration, PlatformPurposeScope, TokenPurpose};
use codepuppy_cloud::video_archive::{
    ArchiveAttachment, ArchiveMessage, ArchiveMime, ArchivePass, ArchiveQueue, MAX_CLIP_BYTES, QueuedTurn,
};
use codepuppy_cloud::{
    AccountNow, AdmissionCache, ArtifactRef, CallAnswer, CallCertainty, CallUnderWay, CallsUnderWay, CancelSignal,
    ChatArchiveCoordinator, ChatArchiveTurn, CloudAnswer, CloudCallFailure, CloudCallNext, CloudContext, CloudFailure,
    CloudJobService, CloudRequestPlanner, CloudRoute, CloudToolCall, CloudTransportPort, DirectCloudHttpRequest,
    DispatchOutcome, DomainError as CloudError, FirstPartyCloudTool, GeneratedImage, Hearer, ImageSaveFailure, JobNews,
    JobStatus, ModerationRefresh, ModerationVerdict, NoTranscript, ReconcileFinding, RenewTarget, SendObservation,
    TaskFollower, TranscriptNews, TranscriptState, TranscriptWork, Transcripts, UploadIntent, VideoAction, VideoAnswer,
    VideoFailure, VideoStanding, VideoState, VideoTranscript, caller_of,
};
use codepuppy_contracts::entities::{AccountId, CloudAuthMode, CloudJobId, CloudScheduleId, RiskClassification};
use codepuppy_contracts::primitives::{AmbiguousCause, UtcTimestamp};
use codepuppy_engine::SentFile;
use codepuppy_engine::sidecar_wire::{
    CloudAccessReply, CloudAccessState, CloudCallCertainty, CloudCallContext, CloudCallReply, CloudCallRequest,
    CloudCallTool, CloudFailureNext, CloudRunAdmission, CloudRunStanding, CloudToolFailure, JsonDocument,
};

#[cfg(test)]
use codepuppy_cloud::EngineCall;
use codepuppy_platform::ContainmentError;
use codepuppy_platform::network::cloud::attachment::{attachment_bytes, attachment_path};
use codepuppy_platform::network::cloud::clip::{duration_ms, project_clip};
#[cfg(test)]
use codepuppy_platform::network::cloud::output::ProjectFolder;
use codepuppy_platform::network::cloud::output::{ImagePlace, OutputRefusal};
use codepuppy_session::MediaKind;
use codepuppy_session::timeline::{AttachmentPart, MessageRole, PartContent, TimelineMessage};
use feature_conversation::InlineApprovalView;

use super::sidecar_answers::{AnswerGate, AnswerNotes, FencedCloudState};
use super::use_cases::UseCase;
use super::*;

pub(crate) mod runs;
pub(crate) mod tasks;

/// The pending runs as read, and what their read-only reconciliation found.
type RestoredCloud = (Result<CloudJobService, CloudError>, Option<codepuppy_cloud::RecoveryReport>);

/// The cloud domain of a host and its connection. The host's thread and the threads that answer
/// engines share it.
pub(super) struct CloudHost {
    storage: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
    transport: Option<Arc<dyn CloudTransportPort>>,
    limits: Result<codepuppy_cloud::CheckedLimits, codepuppy_cloud::LimitsViolation>,
    /// Where the transport finds the files a request uploads.
    uploads: Arc<UploadShelf>,
    /// `None` in a build without an account domain.
    account: Option<(Arc<AccountService>, Arc<dyn AccountGateway>)>,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
    file_store: Arc<dyn codepuppy_workspace::FileReplacePort>,
    /// The calls engines wait for.
    calls: CallsUnderWay,
    held: Mutex<CloudHeld>,
}

/// What the start restores and the user changes.
#[derive(Default)]
pub(super) struct CloudHeld {
    /// `None` until the pending runs are read.
    service: Option<Result<CloudJobService, CloudError>>,
    consents: codepuppy_cloud::UploadConsentLedger,
    recovery: Option<codepuppy_cloud::RecoveryReport>,
    /// The prompts sent from here whose turns did not end yet, with the account and the model of
    /// each: a timeline names neither.
    sent: BTreeMap<MessageId, (AccountEpoch, EngineModelRef, CanonicalDirectory)>,
    /// The turns the archive did not take yet, oldest first.
    due: ArchiveQueue<FinishedTurn>,
    /// The transcripts of attached videos that are not finished.
    transcripts: Transcripts<PrefetchKey>,
}

/// The call that asks for the transcript of the video at `url`; `None` when that is not the file with
/// `digest` any more, or no clip the cloud takes.
fn transcript_call(url: &str, digest: Sha256Digest) -> Option<CloudToolCall> {
    let clip = attachment_bytes(url, MAX_CLIP_BYTES).filter(|clip| Sha256Digest::hash_bytes(clip) == digest)?;
    CloudToolCall::transcript_of(&clip, duration_ms(&clip)?)
}

/// A turn that ended in a chat of this host.
#[derive(Clone)]
struct FinishedTurn {
    user: ArchiveMessage,
    assistant: ArchiveMessage,
    /// The files of both. Only the user's were sent.
    files: Vec<(AttachmentPart, Option<SentFile>)>,
    completed_at: UtcTimestamp,
}

impl FinishedTurn {
    /// The turn that `user` asked for and `assistant` answered on `model`. A summary the engine made
    /// is no answer, and a prompt that says nothing no question. `sent` is a file of the user's as it was sent.
    fn of(
        [user, assistant]: [&TimelineMessage; 2],
        model: &EngineModelRef,
        sent: &dyn Fn(&str) -> SentFile,
        completed_at: UtcTimestamp,
    ) -> Option<Self> {
        let message = |message: &TimelineMessage| {
            let texts = message.parts.iter().filter_map(|part| match &part.content {
                PartContent::Text(text) => Some(text.text.as_str()),
                _ => None,
            });
            ArchiveMessage {
                message_id: message.id.clone(),
                text: texts.collect::<Vec<_>>().join("\n"),
                provider_id: model.provider_id.as_str().to_owned(),
                model_id: model.model_id.as_str().to_owned(),
                finish: None,
                tokens_output: None,
            }
        };
        let files = [(user, true), (assistant, false)].into_iter().flat_map(|(message, is_sent)| {
            message.parts.iter().filter_map(move |part| match &part.content {
                PartContent::Attachment(file) => Some((file.clone(), is_sent.then(|| sent(&file.url)))),
                _ => None,
            })
        });
        let summary = |part: &codepuppy_session::timeline::TimelinePart| {
            matches!(part.content, PartContent::CompactionSummary(_))
        };
        let turn = Self { user: message(user), assistant: message(assistant), files: files.collect(), completed_at };
        let asked = !turn.user.text.is_empty() || turn.files.iter().any(|(_, sent)| sent.is_some());
        (asked && !assistant.parts.iter().any(summary)).then_some(turn)
    }

    /// The turn as the archive takes it, with the bytes of its files. A file of a kind the archive does not keep, that
    /// cannot be read any more or that nobody can tell to be the one that was sent stays out: the texts are kept.
    fn upload(
        &self,
        session: SessionId,
        limits: &codepuppy_cloud::limits::ArchiveLimits,
    ) -> (ChatArchiveTurn, Vec<Arc<[u8]>>) {
        let read = |(file, sent): &(AttachmentPart, Option<SentFile>)| {
            let (mime, most) = (ArchiveMime::parse(&file.mime)?, limits.attachment_max_bytes);
            let made = || attachment_bytes(&file.url, most);
            let bytes = sent.as_ref().map_or_else(made, |sent| sent.bytes(most))?;
            let attachment = ArchiveAttachment::new(sent.is_none(), mime, &bytes, file.filename.as_deref());
            Some((attachment, Arc::<[u8]>::from(bytes)))
        };
        let most = usize::try_from(limits.attachments_per_turn_max).unwrap_or(usize::MAX);
        let (attachments, bytes) = self.files.iter().filter_map(read).take(most).unzip();
        let (user, assistant) = (self.user.clone(), self.assistant.clone());
        (ChatArchiveTurn { session, title: None, user, assistant, attachments }, bytes)
    }
}

/// Who is signed in right now, on whichever thread asks.
enum LiveEpoch {
    Account(Arc<AccountService>),
    /// A build without an account domain has one account.
    Fixed(AccountEpoch),
}

impl codepuppy_cloud::AccountEpochPort for LiveEpoch {
    fn current(&self) -> AccountNow {
        match self {
            Self::Account(service) => {
                let now = service.snapshot();
                AccountNow { epoch: now.epoch, id: now.account.clone() }
            }
            Self::Fixed(epoch) => AccountNow { epoch: *epoch, id: AccountId::new("local").ok() },
        }
    }
}

/// Renews the credentials of `epoch` after one for `purpose` was refused in the generation `used`.
/// Whether what was refused may be sent once more. An account that was never granted `purpose` is
/// not granted it by asking again, so nothing is spent on that.
pub(super) fn renewed(
    service: &AccountService,
    gateway: &dyn AccountGateway,
    epoch: AccountEpoch,
    purpose: TokenPurpose,
    used: CredentialGeneration,
) -> bool {
    let never_held = matches!(
        service.credential_for(purpose),
        Err(AccountError::Credential(codepuppy_account::CredentialError::NotHeld(_)))
    );
    !never_held && service.renew(gateway, epoch, used).is_ok() && service.current_epoch() == epoch
}

/// The cloud connection of one account (I-46). Executes ONE attempt and reports raw facts;
/// `codepuppy-cloud` alone decides every retry, budget, renewal-followup and wait. Never sends
/// across an account switch or with stale kept credentials.
struct AccountLine {
    transport: Arc<dyn CloudTransportPort>,
    account: Option<(Arc<AccountService>, Arc<dyn AccountGateway>)>,
    epoch: AccountEpoch,
    /// Credential generation observed right before the latest attempt, so `renew` deduplicates
    /// concurrent 401 renewals for that generation.
    last_generation: AtomicU64,
    /// Interrupts retry waits immediately when the operation is cancelled or the account switches.
    cancel: CancelSignal,
}

/// What an account has to hold for a renewal to be of use to `route`. The platform's credentials come together.
const fn renewed_with(route: CloudRoute) -> TokenPurpose {
    match route.required_auth() {
        CloudAuthMode::ArchiveAccess => TokenPurpose::ArchiveAccess,
        CloudAuthMode::PlatformAccess | CloudAuthMode::None => {
            TokenPurpose::platform(PlatformPurposeScope::AccountRead)
        }
    }
}

impl AccountLine {
    /// The account whose turns the archive keeps; `None` when it was not granted that.
    fn archive_account(&self) -> Option<AccountId> {
        let (service, _) = self.account.as_ref()?;
        let never_held = matches!(
            service.credential_for(TokenPurpose::ArchiveAccess),
            Err(AccountError::Credential(codepuppy_account::CredentialError::NotHeld(_)))
        );
        let snapshot = service.snapshot();
        snapshot.account.filter(|_| !never_held && snapshot.epoch == self.epoch)
    }

    fn is_current(&self, epoch: AccountEpoch) -> bool {
        epoch == self.epoch && self.account.as_ref().is_none_or(|(service, _)| service.current_epoch() == self.epoch)
    }

    fn note_generation(&self) {
        if let Some((service, _)) = &self.account {
            self.last_generation.store(service.snapshot().credential_generation.get(), Ordering::Release);
        }
    }
}

impl CloudTransportPort for AccountLine {
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        self.send_observed(request).answer
    }

    fn send_observing_retry_after(
        &self,
        request: &DirectCloudHttpRequest,
    ) -> (Result<CloudAnswer, MutationFailure<CloudFailure>>, Option<u64>) {
        let obs = self.send_observed(request);
        (obs.answer, obs.retry_after_s)
    }

    fn send_observed(&self, request: &DirectCloudHttpRequest) -> SendObservation {
        if !self.is_current(request.epoch()) {
            return SendObservation {
                answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                retry_after_s: None,
                never_sent: true,
            };
        }
        self.note_generation();
        self.transport.send_observed(request)
    }

    fn renew(&self, epoch: AccountEpoch, target: RenewTarget) -> bool {
        if !self.is_current(epoch) {
            return false;
        }
        let Some((service, gateway)) = &self.account else { return false };
        let purpose = match target {
            RenewTarget::Route(route) => renewed_with(route),
            RenewTarget::Artifact => TokenPurpose::platform(PlatformPurposeScope::ArtifactRead),
        };
        let used = CredentialGeneration::new(self.last_generation.load(Ordering::Acquire));
        renewed(service, gateway.as_ref(), self.epoch, purpose, used)
    }

    fn wait(&self, epoch: AccountEpoch, duration: Duration) -> bool {
        self.cancel.wait_unless(duration, || self.is_current(epoch))
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn looks_up_requests(&self) -> bool {
        self.transport.looks_up_requests()
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        if !self.is_current(epoch) {
            // This account knows nothing about it, which would read as if it never arrived.
            return ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport };
        }
        self.transport.reconcile_by_request_id(epoch, request)
    }

    fn read_artifact(
        &self,
        epoch: AccountEpoch,
        artifact: &ArtifactRef,
    ) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
        let refused = MutationFailure::definite(CloudFailure::Unauthorized);
        if !self.is_current(epoch) {
            return Err(refused);
        }
        let Some((service, _)) = &self.account else { return Err(refused) };
        self.note_generation();
        match service.credential_for(TokenPurpose::platform(PlatformPurposeScope::ArtifactRead)) {
            Ok(lease) if lease.epoch == self.epoch => self.transport.artifact(artifact, lease.token.access_token),
            _ => Err(refused),
        }
    }
}

/// What cloud work runs with, away from the host.
pub(super) struct CloudDesk {
    jobs: CloudJobService,
    line: AccountLine,
    storage: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
    file_store: Arc<dyn codepuppy_workspace::FileReplacePort>,
    limits: codepuppy_cloud::CheckedLimits,
    consents: codepuppy_cloud::UploadConsentLedger,
    ids: Arc<dyn IdMintPort>,
    pub(super) clock: Arc<dyn ClockPort>,
    /// Whose runs it is about.
    account: Option<AccountId>,
    live: LiveEpoch,
    /// The credentials held when the desk was taken.
    credentials: Option<CredentialGeneration>,
}

impl CloudDesk {
    /// Runs `work` for the account the desk was taken under, unless that one is gone.
    pub(super) fn run<T>(
        &self,
        work: impl FnOnce(&CloudJobService, &CloudRequestPlanner<'_>, &CloudContext<'_>) -> Result<T, CloudError>,
    ) -> Result<T, CloudError> {
        if !self.is_current() {
            return Err(CloudError::StaleEpoch);
        }
        work(&self.jobs, &CloudRequestPlanner::new(&self.limits, &self.consents), &self.ctx())
    }

    /// Whether the account the desk was taken under is still signed in.
    pub(super) fn is_current(&self) -> bool {
        codepuppy_cloud::AccountEpochPort::current_epoch(&self.live) == self.line.epoch
    }

    /// Ends `schedule`, which was made at this desk, ONLY while its account is still signed in (I-46).
    /// After an account switch, the old operation is frozen and no stale-credential DELETE is sent.
    pub(super) fn take_back(&self, schedule: &CloudScheduleId) {
        self.run(|jobs, planner, ctx| jobs.end_schedule(schedule, planner, ctx)).ok();
    }

    /// What the cloud domain works with for the account the desk was taken under.
    fn ctx(&self) -> CloudContext<'_> {
        CloudContext {
            transport: &self.line,
            storage: self.storage.as_ref(),
            ids: self.ids.as_ref(),
            clock: self.clock.as_ref(),
            account: &self.live,
        }
    }

    /// Sends `call` for whoever is told at once ([`CloudJobService::call`]).
    fn send(&self, call: &CloudToolCall) -> Result<DispatchOutcome, CloudError> {
        self.run(|jobs, planner, ctx| jobs.call(call, Hearer::Caller, planner, ctx)).map(|answer| answer.outcome)
    }

    /// Answers the video question `call` about `clip`, which the transport finds on `shelf` meanwhile.
    fn ask_video(
        &self,
        call: &CloudToolCall,
        clip: Arc<[u8]>,
        shelf: &Arc<UploadShelf>,
    ) -> Result<VideoAnswer, CloudError> {
        let _uploads = Arc::clone(shelf).hold([Arc::clone(&clip)]);
        self.run(|jobs, planner, ctx| jobs.ask_video(call, &clip, planner, ctx))
    }

    /// Does `work`, whose video the transport finds on `shelf` while it is uploaded.
    fn work_on_transcript(&self, work: &TranscriptWork<PrefetchKey>, shelf: &Arc<UploadShelf>) -> TranscriptNews {
        let clip = if work.uploads() { attachment_bytes(&work.url, MAX_CLIP_BYTES) } else { None };
        let clip: Option<Arc<[u8]>> = clip.map(Into::into);
        let _uploads = Arc::clone(shelf).hold(clip.clone());
        self.run(|jobs, planner, ctx| Ok(jobs.work_on_transcript(work, clip.as_deref(), planner, ctx)))
            .unwrap_or_else(|error| TranscriptNews::Failed(NoTranscript::Failed(error)))
    }

    /// Offers the turns that wait in `cloud` to the archive ([`ArchiveQueue`]).
    fn archive_due(&self, cloud: &CloudHost) {
        let Some(account) = self.line.archive_account() else { return };
        let mut pass = ArchivePass::default();
        loop {
            let next = cloud.held().due.next(self.line.epoch, &pass);
            let Some(offered) = next else { return };
            let (turn, archive) = (&offered.turn, &self.limits.table().archive);
            let (upload, files) = turn.upload(offered.session.clone(), archive);
            let _uploads = Arc::clone(&cloud.uploads).hold(files);
            let outcome =
                self.run(|jobs, planner, ctx| jobs.archive_turn(&account, &upload, turn.completed_at, planner, ctx));
            if !cloud.held().due.offered(&offered, &outcome, &mut pass) {
                return;
            }
        }
    }

    /// The bytes of `file`, once they are what the cloud said they would be.
    pub(super) fn file(&self, file: &ArtifactRef) -> Result<Vec<u8>, CloudError> {
        self.run(|jobs, _, ctx| jobs.read_verified_artifact(file, ctx))
    }

    /// The credentials held when the desk was taken.
    pub(super) const fn credentials(&self) -> Option<CredentialGeneration> {
        self.credentials
    }

    /// Whether the credentials the desk was taken with are not the account's any more.
    fn credentials_moved(&self) -> bool {
        let Some((service, _)) = &self.line.account else { return false };
        let now = service.snapshot();
        now.epoch != self.line.epoch || Some(now.credential_generation) != self.credentials
    }

    fn account_status(&self) -> Result<AccountStatusV1, CloudError> {
        let call = CloudToolCall::new(FirstPartyCloudTool::AccountStatus, Vec::new());
        match self.send(&call)? {
            DispatchOutcome::Answered { body, .. } => {
                AccountStatusV1::decode(&body).map_err(|_| CloudError::ContractIncompatible)
            }
            DispatchOutcome::Refused { failure, .. } => Err(CloudError::Refused(failure)),
            DispatchOutcome::DiscardedStaleEpoch { .. } => Err(CloudError::StaleEpoch),
            _ => Err(CloudError::Unreachable),
        }
    }

    /// Asks the cloud about `jobs`, and returns what it said. One that fails does not keep the others
    /// from being asked; the first failure is reported.
    pub(super) fn follow_jobs(&self, jobs: &[CloudJobId]) -> (Result<(), CloudError>, Vec<JobStatus>) {
        self.run(|svc, planner, ctx| Ok(svc.query_many(jobs, planner, ctx))).unwrap_or_else(|e| (Err(e), Vec::new()))
    }

    /// Looks up every run whose outcome is unknown, as far as the cloud answers that, and asks about
    /// every job that may still run. No request is sent again.
    fn follow_runs(&self) -> (Result<(), CloudError>, Vec<JobStatus>) {
        let Some(account) = &self.account else { return (Ok(()), Vec::new()) };
        self.run(|svc, planner, ctx| Ok(svc.follow_account_runs(account, planner, ctx)))
            .unwrap_or_else(|e| (Err(e), Vec::new()))
    }
}

type Listener<T> = Box<dyn FnOnce(Result<T, HostError>) + Send>;

/// Where the answer to one cloud request goes. It is given exactly once: also when the lane does not
/// take the work, or its worker ends before the work did.
struct Answer<T> {
    to: Option<Listener<T>>,
    started: bool,
}

impl<T> Answer<T> {
    fn new(to: impl FnOnce(Result<T, HostError>) + Send + 'static) -> Self {
        Self { to: Some(Box::new(to)), started: false }
    }

    fn give(mut self, answer: Result<T, HostError>) {
        if let Some(to) = self.to.take() {
            to(answer);
        }
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            to(Err(if self.started { HostError::Interrupted } else { HostError::Busy(TaskSubmitError::QueueFull) }));
        }
    }
}

impl CloudHost {
    pub(super) fn new(
        storage: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
        transport: Option<Arc<dyn CloudTransportPort>>,
        uploads: Arc<UploadShelf>,
        account: Option<(Arc<AccountService>, Arc<dyn AccountGateway>)>,
        ids: Arc<dyn IdMintPort>,
        clock: Arc<dyn ClockPort>,
        file_store: Arc<dyn codepuppy_workspace::FileReplacePort>,
    ) -> Self {
        let (limits, calls) = (codepuppy_cloud::CheckedLimits::locked(), CallsUnderWay::default());
        Self { storage, transport, limits, uploads, account, ids, clock, file_store, calls, held: Mutex::default() }
    }

    fn held(&self) -> MutexGuard<'_, CloudHeld> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The work that reads the pending runs and, with a transport, reconciles those of whoever is signed in
    /// by then. Nothing is sent again.
    pub(super) fn restore(&self, epoch: AccountEpoch) -> impl FnOnce() -> RestoredCloud + Send + use<> {
        let (storage, transport) = (Arc::clone(&self.storage), self.transport.clone());
        let (ids, clock, account) = (Arc::clone(&self.ids), Arc::clone(&self.clock), self.live(epoch));
        move || {
            let service = CloudJobService::load(storage.as_ref());
            let recovery = match (service.as_ref(), transport) {
                (Ok(service), Some(transport)) => {
                    let ctx = CloudContext {
                        transport: transport.as_ref(),
                        storage: storage.as_ref(),
                        ids: ids.as_ref(),
                        clock: clock.as_ref(),
                        account: &account,
                    };
                    Some(service.recover_on_startup(&ctx))
                }
                _ => None,
            };
            (service, recovery)
        }
    }

    /// Takes what [`Self::restore`] read into use.
    pub(super) fn restored(&self, (service, recovery): RestoredCloud) {
        let mut held = self.held();
        held.service = Some(service);
        held.recovery = recovery;
    }

    /// Reads the (now empty) ledger of a cleared data root again. No consent survives, and no call waits any more.
    pub(super) fn reset(&self) {
        let service = Some(CloudJobService::load(self.storage.as_ref()));
        self.calls.stop_all();
        *self.held() = CloudHeld { service, ..CloudHeld::default() };
    }

    /// An upload consent belongs to the account that gave it, and so does what it asked and was
    /// answered. No call of an earlier account waits any more.
    pub(super) fn retain_consents(&self, epoch: AccountEpoch) {
        self.calls.account_is(epoch);
        let mut held = self.held();
        held.consents.retain_epoch(epoch);
        held.sent.retain(|_, (sent_by, ..)| *sent_by == epoch);
        held.due.account_is(epoch);
    }

    /// The calls engines wait for.
    pub(super) const fn calls(&self) -> &CallsUnderWay {
        &self.calls
    }

    /// The user agreed to send tasks of `project` to the cloud under the account `epoch`.
    pub(super) fn allow_project(&self, epoch: AccountEpoch, project: ProjectId) {
        self.held().consents.grant_project(epoch, project);
    }

    /// Whether the runs are still to be read from disk.
    fn is_unread(&self) -> bool {
        self.held().service.is_none()
    }

    /// A handle to the runs; `None` while they are not read, or cannot be.
    pub(super) fn read(&self) -> Option<CloudJobService> {
        self.held().service.as_ref()?.as_ref().ok().cloned()
    }

    /// The runs as they were read, or why they cannot be used.
    fn readable(&self) -> Result<CloudJobService, HostError> {
        match &self.held().service {
            None => Err(HostError::CloudOffline),
            Some(Ok(service)) => Ok(service.clone()),
            Some(Err(error)) => Err(HostError::Cloud(error.clone())),
        }
    }

    /// Whose sign-in `epoch` is, as long as that account is there. What it runs in the cloud is found by this.
    pub(super) fn whose(&self, epoch: AccountEpoch) -> Option<AccountId> {
        let now = codepuppy_cloud::AccountEpochPort::current(&self.live(epoch));
        now.id.filter(|_| now.epoch == epoch)
    }

    /// The account as it is whenever it is asked for; `epoch` in a build without an account domain.
    fn live(&self, epoch: AccountEpoch) -> LiveEpoch {
        match &self.account {
            Some((service, _)) => LiveEpoch::Account(Arc::clone(service)),
            None => LiveEpoch::Fixed(epoch),
        }
    }

    /// What work with `jobs` needs on any thread, for the account of `epoch`.
    fn desk_with(&self, jobs: CloudJobService, epoch: AccountEpoch) -> Result<CloudDesk, HostError> {
        Ok(CloudDesk {
            jobs,
            line: AccountLine {
                transport: self.transport.clone().ok_or(HostError::CloudNotConnected)?,
                account: self.account.clone(),
                epoch,
                last_generation: AtomicU64::new(0),
                cancel: CancelSignal::default(),
            },
            storage: Arc::clone(&self.storage),
            file_store: Arc::clone(&self.file_store),
            limits: self.limits.map_err(CloudError::from)?,
            consents: self.held().consents.clone(),
            ids: Arc::clone(&self.ids),
            clock: Arc::clone(&self.clock),
            account: self.whose(epoch),
            live: self.live(epoch),
            credentials: self.account.as_ref().map(|(service, _)| service.snapshot().credential_generation),
        })
    }

    fn desk(&self, epoch: AccountEpoch) -> Result<CloudDesk, HostError> {
        self.desk_with(self.readable()?, epoch)
    }

    /// Whether an engine of the account `epoch` may call the cloud tools now, and where they run: the extension
    /// writes that on each call. Answered from memory.
    pub(super) fn access(&self, epoch: AccountEpoch) -> CloudAccessReply {
        let state = match &self.account {
            // Not read from disk yet: whoever asks again later learns more.
            Some(_) if self.transport.is_some() && self.is_unread() => CloudAccessState::Recovering,
            Some((service, _)) if self.desk(epoch).is_ok() => {
                let snapshot = service.snapshot();
                let purpose = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
                if snapshot.epoch != epoch || snapshot.auth_state != codepuppy_account::AuthState::SignedIn {
                    CloudAccessState::LoggedOut
                } else if service.credential_for(purpose).is_ok() {
                    CloudAccessState::Ready
                } else {
                    // An expired credential is renewed by the next call.
                    CloudAccessState::Recovering
                }
            }
            _ => CloudAccessState::LoggedOut,
        };
        CloudAccessReply { state, host: self.transport.as_ref().and_then(|transport| transport.host()) }
    }

    /// Runs a cloud tool for the account `epoch` and waits for the cloud.
    #[cfg(test)]
    pub(super) fn call(&self, epoch: AccountEpoch, request: &CloudCallRequest) -> EngineCloudCall {
        self.call_for(EngineCall { generation: EngineGeneration::new(0), frame: None }, epoch, request)
    }

    #[cfg(test)]
    fn call_for(&self, by: EngineCall, epoch: AccountEpoch, request: &CloudCallRequest) -> EngineCloudCall {
        self.answer_call(&self.calls.accept(by, epoch), request, None, None)
    }

    /// Runs the cloud tool that the call which is `under_way` asks for. A task it starts comes back to `chat`, for `run`
    /// where one works in it.
    pub(super) fn answer_call(
        &self,
        under_way: &CallUnderWay,
        request: &CloudCallRequest,
        chat: Option<SessionId>,
        run: Option<AutomationRunId>,
    ) -> EngineCloudCall {
        let (input, caller) = (request.input.to_json_text(), Some(asking(&request.call)));
        // The assistant was told so: what it makes is saved in the project of the chat.
        let folder = CanonicalDirectory::new(&*request.call.directory).ok();
        let order = folder.map(|folder| codepuppy_cloud::TaskOrder { kind: None, folder, session: chat, run });
        self.call_tool(under_way, first_party(request.tool), &request.call.directory, order, &input, caller)
    }

    /// See [`CloudJobService::back_answered`].
    pub(super) fn back_answered(&self, by: EngineGeneration, said: &CloudRunAdmission) {
        let is_taken = said.status != CloudRunStanding::Elsewhere;
        if let Some((jobs, job)) = self.read().zip(CloudJobId::new(&*said.run_id).ok()) {
            jobs.back_answered(&job, by, is_taken, self.clock.monotonic(), self.storage.as_ref());
        }
    }

    /// Confirms that a paid synchronous answer reached a live engine frame, removing it from `PendingRuns`.
    pub(super) fn note_handed_over(&self, request_id: &RequestId) {
        if let Some(jobs) = self.read() {
            jobs.note_handed_over(request_id, self.storage.as_ref());
        }
    }

    /// Runs `tool` with the `input` a model wrote, for its session in `directory`. A task is started as `order` says.
    fn call_tool(
        &self,
        under_way: &CallUnderWay,
        tool: FirstPartyCloudTool,
        directory: &str,
        order: Option<codepuppy_cloud::TaskOrder>,
        input: &str,
        caller: Option<Sha256Digest>,
    ) -> EngineCloudCall {
        let epoch = under_way.epoch();
        let refused = |reply| EngineCloudCall { reply, news: None, credentials_moved: false, handover: None };
        if self.access(epoch).state == CloudAccessState::LoggedOut || self.is_unread() {
            return refused(signed_out());
        }
        let unusable = |refusal: codepuppy_cloud::InputRefusal| {
            refused(failed(refusal.code, refusal.message, CloudFailureNext::None))
        };
        let mut call = match CloudToolCall::from_model_input(tool, input.as_bytes()) {
            Ok(call) => call,
            Err(refusal) => return unusable(refusal),
        };
        call.caller = caller;
        if tool == FirstPartyCloudTool::Dispatch {
            call.order = order;
        }
        let mut desk = match self.desk(epoch) {
            Ok(desk) => desk,
            Err(error) => return refused(sidecar_reply(tool, Err(error), false)),
        };
        desk.line.cancel = under_way.signal();
        if let Some(asked) = &call.clip {
            let (clip, duration_ms) = match read_clip(directory, &asked.path) {
                Ok(clip) => clip,
                Err(reply) => return refused(reply),
            };
            return match call.with_clip(&clip, duration_ms) {
                Ok(call) => self.ask_about(&mut desk, &call, clip),
                Err(refusal) => unusable(refusal),
            };
        }
        // An image that could not be put where it is wanted is not paid for.
        let place =
            (tool == FirstPartyCloudTool::ImageGenerate).then(|| ImagePlace::find(directory, call.save_to.as_deref()));
        let place = match place.transpose() {
            Ok(place) => place,
            Err(refusal) => return refused(no_place(refusal)),
        };
        if let Some(ref p) = place
            && let Ok(folder) = p.canonical_directory()
        {
            call.order = Some(codepuppy_cloud::TaskOrder { kind: None, folder, session: None, run: None });
            call.save_over = p.over();
        }
        let called = desk.run(|jobs, planner, ctx| jobs.call(&call, under_way.hearer(), planner, ctx));
        let looked_up = desk.line.looks_up_requests();
        let mut saved = None;
        let (news, reply, owed) = match (place, called) {
            (_, Err(error)) => (None, sidecar_reply(tool, Err(HostError::Cloud(error)), looked_up), None),
            (
                Some(place),
                Ok(CallAnswer { outcome: DispatchOutcome::Answered { request_id, body }, claim, owed, .. }),
            ) => {
                let delivered = deliver_image(&desk, &request_id, &body, false, claim, |_| Ok(place));
                let reply = delivered.as_ref().map_or_else(
                    |failure| cloud_failure_reply(failure.clone()),
                    |image| document_reply(image.document().as_bytes(), &request_id),
                );
                saved = delivered.ok();
                (None, reply, owed)
            }
            (_, Ok(CallAnswer { outcome, news, owed, .. })) => {
                (news, sidecar_reply(tool, Ok(outcome), looked_up), owed)
            }
        };
        let handover = desk.jobs.told(owed, saved.as_ref(), &desk.ctx());
        EngineCloudCall { news, reply, credentials_moved: desk.credentials_moved(), handover }
    }

    /// Asks the question `call` about `clip` for a model. The engine runs this paid tool only after
    /// the user, or a rule of theirs, let this call through, and that covers the file it names: for
    /// this call, not for the next one.
    fn ask_about(&self, desk: &mut CloudDesk, call: &CloudToolCall, clip: Vec<u8>) -> EngineCloudCall {
        for upload in &call.uploads {
            desk.consents.grant(desk.line.epoch, upload.digest);
        }
        let (tool, answer) = (call.tool, desk.ask_video(call, clip.into(), &self.uploads));
        let looked_up = desk.line.looks_up_requests();
        let (news, reply) = match answer {
            Ok(VideoAnswer::Transcript(transcript)) => (None, video_reply(&transcript)),
            Ok(VideoAnswer::Running { job }) => (Some(JobNews::Accepted(job.clone())), accepted(&job)),
            Ok(VideoAnswer::Open(outcome)) => (None, sidecar_reply(tool, Ok(outcome), looked_up)),
            Err(error) => (None, sidecar_reply(tool, Err(HostError::Cloud(error)), looked_up)),
        };
        EngineCloudCall { reply, news, credentials_moved: desk.credentials_moved(), handover: None }
    }

    /// Answers one step of a video question: the tool call `call` of an engine of the account `epoch`
    /// starts it, asks how far it is, or gives it up. A clip is named below `media`, the folder the
    /// media service of the app keeps its cuts in.
    ///
    /// Whatever this sends and records happens on the calling thread, so the fence an answer writes
    /// the cloud state behind ([`super::sidecar_answers::FencedCloudState`]) holds for all of it: after
    /// a data clear nothing is written, and nothing that cannot be put on record is sent. Starting
    /// waits for the upload, and `under_way` hears that it goes ([`Self::video_on_its_way`]); every other
    /// step waits for a short answer at most. A question that was started is found again by its request
    /// id, whatever became of the one who waited.
    pub fn video_understand(
        &self,
        epoch: AccountEpoch,
        media: &std::path::Path,
        call: &CloudCallContext,
        action: VideoAction,
        under_way: UnderWay,
    ) -> EngineVideoAnswer {
        let mut desk = match self.desk(epoch) {
            Ok(desk) if self.access(epoch).state != CloudAccessState::LoggedOut => desk,
            Ok(_) => return EngineVideoAnswer::refused(VideoFailure::Unauthorized),
            Err(HostError::Cloud(error)) => return EngineVideoAnswer::refused(error.into()),
            Err(_) => return EngineVideoAnswer::refused(VideoFailure::Unavailable),
        };
        let reply = self.work_on_video(&mut desk, media, asking(call), action, under_way);
        let sent = reply.as_ref().ok().and_then(|standing| self.sent_of(standing));
        EngineVideoAnswer { reply, sent, credentials_moved: desk.credentials_moved() }
    }

    /// The question of `call` whose clip goes to the cloud now.
    pub fn video_on_its_way(&self, call: &CloudCallContext) -> Option<EngineVideoAnswer> {
        let standing = self.read()?.video_on_its_way(asking(call))?;
        Some(EngineVideoAnswer { sent: self.sent_of(&standing), reply: Ok(standing), credentials_moved: false })
    }

    /// How much of the clip of a question that is on its way has left, and of how much.
    fn sent_of(&self, standing: &VideoStanding) -> Option<(usize, usize)> {
        let VideoState::Sending { clip } = &standing.state else { return None };
        self.uploads.sent(clip)
    }

    fn work_on_video(
        &self,
        desk: &mut CloudDesk,
        media: &std::path::Path,
        caller: Sha256Digest,
        action: VideoAction,
        under_way: UnderWay,
    ) -> Result<VideoStanding, VideoFailure> {
        let gives_up = matches!(action, VideoAction::Cancel(_));
        let standing = match action {
            VideoAction::Start { question, model, clip, range } => {
                let file = UploadIntent { digest: clip.digest, byte_size: clip.byte_size };
                let clip: Arc<[u8]> = cut_clip(media, &clip.path, file)?.into();
                let call = CloudToolCall::cut_video_question(&question, model.as_deref(), &clip, range)?;
                // As in `ask_about`: the user, or a rule of theirs, let this call ask about the video,
                // and that covers what was cut out of it, for this call.
                desk.consents.grant(desk.line.epoch, file.digest);
                let _uploads = Arc::clone(&self.uploads).hold_one(Arc::clone(&clip), under_way);
                desk.run(|jobs, planner, ctx| jobs.start_video(caller, &call, &clip, planner, ctx))?
            }
            VideoAction::Query(request) => {
                desk.run(|jobs, planner, ctx| jobs.follow_video(caller, &request, planner, ctx))?
            }
            VideoAction::Cancel(request) => {
                desk.run(|jobs, planner, ctx| jobs.cancel_video(caller, &request, planner, ctx))?
            }
        };
        standing.into_tool_result(gives_up, desk.line.looks_up_requests())
    }
}

/// What came of one step of a video question ([`CloudHost::video_understand`]).
pub(super) struct EngineVideoAnswer {
    pub(super) reply: Result<VideoStanding, VideoFailure>,
    /// How much of its clip has left, and of how much, while that goes.
    pub(super) sent: Option<(usize, usize)>,
    /// As in [`EngineCloudCall`].
    pub(super) credentials_moved: bool,
}

impl EngineVideoAnswer {
    const fn refused(failure: VideoFailure) -> Self {
        Self { reply: Err(failure), sent: None, credentials_moved: false }
    }
}

/// Which tool call asks ([`caller_of`]).
fn asking(call: &CloudCallContext) -> Sha256Digest {
    let CloudCallContext { directory, session_id, agent, call_id, message_id } = call;
    caller_of(directory, session_id, agent, call_id, message_id)
}

/// The clip `path` below `media`, if it still is the `file` that was cut.
fn cut_clip(media: &std::path::Path, path: &str, file: UploadIntent) -> Result<Vec<u8>, VideoFailure> {
    let clip = match project_clip(media, path, MAX_CLIP_BYTES) {
        Ok(Some(clip)) => clip,
        Ok(None) => return Err(VideoFailure::ClipTooLarge),
        Err(ContainmentError::Outside) => return Err(VideoFailure::ClipOutside),
        Err(ContainmentError::Missing | ContainmentError::NotAFile) => return Err(VideoFailure::ClipChanged),
        Err(ContainmentError::Io(kind)) => {
            return Err(VideoFailure::Failed(format!("the clip cannot be read: {kind}")));
        }
    };
    file.verify(&clip)?;
    Ok(clip)
}

fn save_failure(refusal: OutputRefusal) -> ImageSaveFailure {
    match refusal {
        OutputRefusal::Outside => ImageSaveFailure::outside(refusal.to_string()),
        OutputRefusal::NotAFile | OutputRefusal::Changed => ImageSaveFailure::not_a_file(refusal.to_string()),
        OutputRefusal::Io(kind) => ImageSaveFailure::io(kind, refusal.to_string()),
    }
}

/// What came of a cloud tool an engine called.
pub(super) struct EngineCloudCall {
    pub(super) reply: CloudCallReply,
    pub(super) news: Option<JobNews>,
    /// The call renewed the credentials, or learned that the sign-in is over.
    pub(super) credentials_moved: bool,
    /// Present when a paid synchronous answer must be marked handed over once delivered to a live engine.
    pub(super) handover: Option<RequestId>,
}

/// The cloud runs and what engines were answered.
pub(super) struct CloudScope {
    /// The domain and its connection, which the threads that answer engines share.
    host: Arc<CloudHost>,
    /// What engines were told, for the windows to show.
    answered: Arc<AnswerNotes>,
    /// Keeps the answers to engines out while a data clear wipes.
    answering: Arc<AnswerGate>,
    /// What the platform says before a task is sent, by the kind of work.
    admissions: AdmissionCache,
    /// When its tasks are looked after, and what of that is on its way.
    follower: TaskFollower,
    /// The account was looked at, and no lane took what follows from that ([`HostCore::follow_account_cloud`]).
    is_account_due: bool,
    /// Turns ended, and no lane took them for the archive yet ([`HostCore::offer_ended_turns`]).
    is_archive_due: bool,
}

/// What the cloud does for others, and for its own receipts.
pub(super) enum CloudEffect {
    /// Read how far the unfinished runs of the account are, and its moderation keywords.
    FollowAccount,
    /// The file of the transcript `key` was read; `call` asks for it.
    TranscriptRead {
        key: PrefetchKey,
        call: Option<Box<CloudToolCall>>,
    },
    TranscriptHeard {
        work: Box<TranscriptWork<PrefetchKey>>,
        news: TranscriptNews,
    },
    /// The pending runs were read.
    Restored(Box<RestoredCloud>),
    /// Something moved in the tasks: what is due for them now is done.
    FollowTasks,
    /// Something moved in the automations: a job of a run that nobody wants any more ends with it.
    EndWithRuns,
}

impl CloudScope {
    /// The account is the one of `epoch` now. What is on record of the cloud stays; it is each account's own.
    pub(super) fn account_is(&self, epoch: AccountEpoch) {
        self.host.retain_consents(epoch);
        if let Some(jobs) = self.host.read() {
            jobs.account_changed(epoch);
        }
    }

    /// Whether the user wants `job` to end, and that is not on record yet.
    pub(super) fn is_stop_asked(&self, job: &CloudJobId) -> bool {
        self.follower.is_stop_asked(job)
    }

    /// The domain over `state`, whose runs are read later ([`HostCore::read_cloud_runs`]) or by
    /// [`Self::read_here`].
    pub(super) fn start(
        state: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
        transport: Option<Arc<dyn CloudTransportPort>>,
        uploads: Arc<UploadShelf>,
        account: Option<(Arc<AccountService>, Arc<dyn AccountGateway>)>,
        ids: Arc<dyn IdMintPort>,
        clock: Arc<dyn ClockPort>,
        file_store: Arc<dyn codepuppy_workspace::FileReplacePort>,
    ) -> Self {
        let answering = Arc::<AnswerGate>::default();
        let storage = Arc::new(FencedCloudState { files: state, gate: Arc::clone(&answering) });
        let host = Arc::new(CloudHost::new(storage, transport, uploads, account, ids, clock, file_store));
        Self {
            host,
            answered: Arc::default(),
            answering,
            admissions: AdmissionCache::default(),
            follower: TaskFollower::default(),
            is_account_due: false,
            is_archive_due: false,
        }
    }

    pub(in crate::application) fn file_store(&self) -> Arc<dyn codepuppy_workspace::FileReplacePort> {
        Arc::clone(&self.host.file_store)
    }

    /// Reads the pending runs under `epoch` on this thread. Before the first window only.
    pub(super) fn read_here(&self, epoch: AccountEpoch) {
        self.host.restored(self.host.restore(epoch)());
    }

    pub(super) const fn host(&self) -> &Arc<CloudHost> {
        &self.host
    }

    pub(super) const fn answered(&self) -> &Arc<AnswerNotes> {
        &self.answered
    }

    pub(super) const fn answering(&self) -> &Arc<AnswerGate> {
        &self.answering
    }
}

/// `work` for the cloud lane, after which the use case that asked settles what it found.
pub(super) fn cloud_job<S: UseCase, T: Send + 'static>(
    window: Option<WindowId>,
    desk: CloudDesk,
    work: impl FnOnce(&CloudDesk) -> T + Send + 'static,
    settle: impl FnOnce(&mut Own<'_, S>, &mut Effects, T) -> Option<HostError> + Send + 'static,
) -> Job<S> {
    let work = move || -> Settle<S> {
        let found = work(&desk);
        Box::new(move |own, _, effects| {
            effects.look_again(AccountEffect::CredentialsUsed(desk.credentials));
            settle(own, effects, found)
        })
    };
    Job::on(LaneName::Cloud, work).asked_in(window)
}

impl HostCore {
    /// Whose tasks in the cloud are shown, followed and changed now.
    pub(super) fn cloud_account(&self) -> Option<AccountId> {
        self.cloud.host.whose(self.account.epoch())
    }

    /// How many runs wait until their own account signs in again.
    pub(super) fn cloud_waiting(&self) -> usize {
        self.cloud.host.read().map_or(0, |jobs| jobs.waiting_for_others(self.cloud_account().as_ref()))
    }

    pub(super) fn cloud_effect(&mut self, effect: CloudEffect) -> Result<(), HostError> {
        match effect {
            CloudEffect::FollowAccount => {
                self.cloud.is_account_due = true;
                self.follow_seen_account();
                // The account was looked at because something about it may have changed.
                self.cloud.admissions.invalidate_all();
                self.end_jobs_of_runs();
            }
            CloudEffect::FollowTasks => {
                self.follow_cloud_tasks();
            }
            CloudEffect::TranscriptRead { key, call } => self.transcript_file_read(&key, call.map(|call| *call)),
            CloudEffect::TranscriptHeard { work, news } => self.transcript_heard(&work, news),
            CloudEffect::Restored(runs) => {
                self.cloud.host.restored(*runs);
                self.end_jobs_of_runs();
            }
            CloudEffect::EndWithRuns => self.end_jobs_of_runs(),
        }
        Ok(())
    }

    /// Reads the pending runs on the cloud lane. When its worker ends
    /// first they stay unread, and a dispatch says that the cloud is not available.
    pub(super) fn read_cloud_runs(&mut self) -> Result<(), TaskSubmitError> {
        let restore = self.cloud.host.restore(self.account.epoch());
        let read = Job::on(LaneName::Cloud, move || -> Settle<CloudScope> {
            let runs = Box::new(restore());
            Box::new(move |_, _, effects| {
                effects.look_again(CloudEffect::Restored(runs));
                None
            })
        });
        self.queue(read.within(&[]))
    }

    pub(super) fn cloud_desk(&self) -> Result<CloudDesk, HostError> {
        self.cloud.host.desk(self.account.epoch())
    }

    /// The desk for what is only asked and not ledgered: it is there even when the runs are not.
    pub(super) fn free_cloud_desk(&self) -> Result<CloudDesk, HostError> {
        self.cloud.host.desk_with(self.cloud.host.read().unwrap_or_default(), self.account.epoch())
    }

    /// Runs `work` on the cloud lane, and has the use case that asked settle what it found.
    pub(super) fn submit_cloud<S: UseCase, T: Send + 'static>(
        &mut self,
        window: Option<WindowId>,
        desk: CloudDesk,
        work: impl FnOnce(&CloudDesk) -> T + Send + 'static,
        settle: impl FnOnce(&mut Own<'_, S>, &mut Effects, T) -> Option<HostError> + Send + 'static,
    ) -> Result<(), HostError> {
        Ok(self.submit(cloud_job(window, desk, work, settle))?)
    }

    /// Reads what the signed-in account may use, then follows its runs. No failure of that shows: the page
    /// says of the balance and the plan itself what it could not get.
    pub(super) fn read_account_status(&mut self) -> Result<(), HostError> {
        let epoch = self.account.epoch();
        let desk = self.free_cloud_desk()?;
        self.submit_cloud(None, desk, CloudDesk::account_status, move |_: &mut Own<'_, CloudScope>, effects, found| {
            let reached = found != Err(CloudError::Unreachable);
            effects.settle(AccountEffect::StatusFound { epoch, found });
            // The runs were read before this on the same lane.
            effects.look_again(CloudEffect::FollowAccount);
            // A network that just gave no answer is not asked for more now, but in a moment.
            effects.look_again(if reached { ModelsEffect::FetchCatalog } else { ModelsEffect::Unreached });
            None
        })
    }

    /// Whether the keywords read for the current account let the draft of `key` be sent, with the comments that
    /// go along; without a list they let everything. A refused draft stays as it is, so it can be changed and sent.
    pub(super) fn draft_passes(&self, key: &DraftKey) -> Result<(), HostError> {
        let refused = HostError::OperationRefused(codepuppy_ui::Message::AutomationRunBlocked);
        if self.text_passes(&self.draft_words(key)) { Ok(()) } else { Err(refused) }
    }

    /// Whether the keywords read for the current account let `text` go to a model.
    pub(super) fn text_passes(&self, text: &str) -> bool {
        let jobs = self.cloud.host.read().unwrap_or_default();
        jobs.moderate(self.account.epoch(), text, None) == ModerationVerdict::Clear
    }

    /// Keeps who sent the prompt `message`, which was just handed over, its model and where: once the engine has it,
    /// nothing else here knows. One that the engine refused is forgotten with its submission.
    pub(super) fn note_send(&self, message: &MessageId) {
        let (snapshot, epoch) = (self.conversation.snapshot(), self.account.epoch());
        let mut held = self.cloud.host.held();
        if let Some(sent) = snapshot.submissions.get(message).map(|record| &record.submission)
            && let Some(model) = sent.model.clone()
        {
            held.sent.insert(message.clone(), (epoch, model, sent.directory.clone()));
        }
        held.sent.retain(|message, _| snapshot.submissions.contains_key(message) || snapshot.is_admitted(message));
    }

    /// The turn that ran in `session` ended: what was asked here and answered goes to the account's
    /// chat archive, off the frame. No failure of that shows in the conversation; a turn the archive
    /// did not take is offered again when the next one ends.
    pub(super) fn archive_turns(&mut self, session: &SessionId) {
        let Some(desk) = self.archive_desk() else { return };
        let snapshot = self.conversation.snapshot();
        let Some(timeline) = snapshot.timeline(session) else { return };
        let completed_at = self.cloud.host.clock.now_utc();
        let mut held = self.cloud.host.held();
        let mut ended = false;
        for pair in timeline.messages().windows(2) {
            let [user, assistant] = pair else { continue };
            if (user.role, assistant.role) != (MessageRole::User, MessageRole::Assistant) {
                continue;
            }
            let Some(message) = snapshot.sent_as(session, &user.id) else { continue };
            let Some((epoch, model, folder)) = held.sent.remove(message) else { continue };
            let sent = |url: &str| SentFile::of(url, message, &folder, snapshot.files_sent(message));
            if let Some(turn) = FinishedTurn::of([user, assistant], &model, &sent, completed_at) {
                let (session, assistant) = (session.clone(), assistant.id.clone());
                held.due.push(QueuedTurn { epoch, session, assistant, turn });
                ended = true;
            }
        }
        drop(held);
        if ended {
            self.offer_turns(desk);
        }
    }

    /// Offers the turns that ended again, which no lane took. They are of whoever is signed in: those of an account that
    /// has gone went with it.
    pub(super) fn offer_ended_turns(&mut self) {
        if std::mem::take(&mut self.cloud.is_archive_due)
            && let Some(desk) = self.archive_desk()
        {
            self.offer_turns(desk);
        }
    }

    /// Has `desk` offer the turns that ended to the archive. What the lane does not take is due at the next look: no other
    /// turn may ever end after the last one of a chat.
    fn offer_turns(&mut self, desk: CloudDesk) {
        let cloud = Arc::clone(&self.cloud.host);
        let offer = move |desk: &CloudDesk| desk.archive_due(&cloud);
        let offered = self.submit_cloud::<CloudScope, _>(None, desk, offer, |_, _, ()| None);
        self.cloud.is_archive_due = offered.is_err();
    }

    /// The desk of whoever is signed in now, when the archive keeps their turns.
    fn archive_desk(&self) -> Option<CloudDesk> {
        let desk = self.cloud.host.desk_with(self.cloud.host.read().unwrap_or_default(), self.account.epoch());
        desk.ok().filter(|desk| desk.line.archive_account().is_some())
    }

    /// Starts the transcript `key` of the file at `url`, off the frame. The cloud takes videos, from
    /// somebody who is signed in; any other file is sent as it is. Nothing is uploaded before the user
    /// agreed to that for this very file ([`Self::upload_card`]).
    pub(super) fn start_transcript(
        &mut self,
        key: &PrefetchKey,
        kind: MediaKind,
        url: &str,
    ) -> Result<(), ControlFailure> {
        let epoch = self.account.epoch();
        if kind != MediaKind::Video || self.cloud.host.access(epoch).state == CloudAccessState::LoggedOut {
            return Err(ControlFailure::Refused);
        }
        let (asked, lost, file) = (key.clone(), key.clone(), url.to_owned());
        let read = move || -> Settle<CloudScope> {
            let call = transcript_call(&file, asked.digest).map(Box::new);
            Box::new(move |_, _, effects| {
                effects.settle(CloudEffect::TranscriptRead { key: asked, call });
                None
            })
        };
        let read = Job::on(LaneName::Folder, read)
            .if_lost(move |_, _, effects| effects.settle(CloudEffect::TranscriptRead { key: lost, call: None }));
        self.submit(read).map_err(|_| ControlFailure::Refused)?;
        self.cloud.host.held().transcripts.begin(key.clone(), epoch, url);
        Ok(())
    }

    /// The file of the transcript `key` was read; `call` asks for it.
    fn transcript_file_read(&mut self, key: &PrefetchKey, call: Option<CloudToolCall>) {
        let (jobs, account) = (self.cloud.host.read().unwrap_or_default(), self.cloud_account());
        let told = {
            let held = &mut *self.cloud.host.held();
            held.transcripts.read(key, call, (&jobs, account.as_ref()), &held.consents)
        };
        self.transcript_told(key, told);
        self.follow_transcripts();
    }

    /// `work` came to `news`.
    fn transcript_heard(&mut self, work: &TranscriptWork<PrefetchKey>, news: TranscriptNews) {
        let now = self.cloud.host.clock.monotonic();
        let told = self.cloud.host.held().transcripts.heard(work, news, now);
        if told.is_some() {
            self.transcript_told(&work.key, told);
        }
        self.leave_transcripts();
    }

    /// Has the jobs end whose videos are attached nowhere any more.
    fn leave_transcripts(&mut self) {
        let unwanted = self.cloud.host.held().transcripts.unwanted();
        for job in unwanted {
            // One that cannot be told now is with the next look.
            self.record_stop(job, true).ok();
        }
    }

    /// The chip of the file says how far its transcript is, and the next prompt takes a finished one along.
    fn transcript_told(&mut self, key: &PrefetchKey, told: Option<TranscriptState>) {
        self.kernel.redraw();
        let state = match told {
            None => return,
            Some(TranscriptState::Making(job)) => {
                TranscriptPrefetchState::Transcribing { job_id: Some(job), progress_pct: 0 }
            }
            Some(TranscriptState::Ready { text, sentences }) => {
                TranscriptPrefetchState::Ready { transcript_summary: text, segment_count: sentences }
            }
            Some(TranscriptState::Failed(why)) => TranscriptPrefetchState::Failed { reason: why.to_string() },
        };
        self.transcript_progressed(key.clone(), state).ok();
    }

    /// Hands every transcript that has something to do to the cloud lane. A lane that is full is asked again on
    /// the next poll.
    pub(super) fn follow_transcripts(&mut self) {
        let (epoch, now) = (self.account.epoch(), self.cloud.host.clock.monotonic());
        let (left, due) = {
            let transcripts = &mut self.cloud.host.held().transcripts;
            (transcripts.account_is(epoch), transcripts.due(now))
        };
        for (key, state) in left {
            self.transcript_told(&key, Some(state));
        }
        self.leave_transcripts();
        for work in due {
            match self.cloud_desk() {
                Ok(desk) => self.work_on_transcript(desk, work),
                Err(error) => {
                    let why = NoTranscript::NotAsked(error.to_string());
                    self.transcript_heard(&work, TranscriptNews::Failed(why));
                }
            }
        }
    }

    /// Hands `work` to the cloud lane.
    fn work_on_transcript(&mut self, desk: CloudDesk, work: TranscriptWork<PrefetchKey>) {
        let shelf = Arc::clone(&self.cloud.host.uploads);
        let (asked, lost) = (Box::new(work.clone()), Box::new(work.clone()));
        let ask = move || -> Settle<CloudScope> {
            let news = desk.work_on_transcript(&asked, &shelf);
            Box::new(move |_, _, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials));
                effects.look_again(CloudEffect::TranscriptHeard { work: asked, news });
                None
            })
        };
        let ask = Job::on(LaneName::Cloud, ask).if_lost(move |_, _, effects| {
            let news = TranscriptNews::Failed(NoTranscript::NotAsked(HostError::Interrupted.to_string()));
            effects.look_again(CloudEffect::TranscriptHeard { work: lost, news });
        });
        if self.submit(ask).is_ok() {
            self.cloud.host.held().transcripts.begun(&work);
        }
    }

    /// Ends the transcript `key`, which no draft of its project waits for any more. The number its chip has says
    /// nothing about the others who wait for that job.
    pub(super) fn cancel_transcript(&mut self, key: &PrefetchKey, _: Option<CloudJobId>) {
        self.cloud.host.held().transcripts.cancel(key);
        self.leave_transcripts();
    }

    /// The question whether a video in the draft of `window` may be uploaded for its transcript, and
    /// which one it is about; `None` when nothing is asked.
    pub(super) fn upload_card(&self, window: WindowId) -> Option<(PrefetchKey, InlineApprovalView)> {
        let draft = self.draft_key(window)?;
        let session = self.conversation.snapshot();
        let held = self.cloud.host.held();
        let (key, url) = held.transcripts.asked().find_map(|key| {
            let mut holders = session.media.entry(key)?.holders.iter();
            holders.find(|holder| holder.draft == draft).map(|holder| (key.clone(), holder.url.as_str()))
        })?;
        let files = &session.drafts.get(&draft)?.attachments;
        let name = files.iter().find(|file| file.url == url).and_then(|file| file.filename.as_deref()).unwrap_or(url);
        let title = match self.windows.get(&window)?.summary.locale {
            Locale::ZhCn => format!("把 {name} 上传到云端生成文字稿？会计入账号用量。"),
            Locale::EnUs => format!("Upload {name} to the cloud to make its transcript? It counts as account usage."),
        };
        let scope_detail = attachment_path(url).map_or_else(|| url.to_owned(), |path| path.display().to_string());
        Some((
            key,
            InlineApprovalView {
                title,
                source: None,
                scope_detail,
                risk: RiskClassification::Mid,
                allow_always: false,
            },
        ))
    }

    /// The user answered [`Self::upload_card`]. Agreeing covers this file and nothing else, for the
    /// account that is signed in; a file that stays here is sent as it is.
    pub(super) fn answer_upload(&mut self, key: &PrefetchKey, allowed: bool) {
        if allowed {
            self.allow_upload(key.digest);
        }
        let told = self.cloud.host.held().transcripts.answered(key, allowed);
        self.transcript_told(key, told);
        self.follow_transcripts();
    }

    /// Records that the user agreed to upload the file `digest` under the current account.
    fn allow_upload(&mut self, digest: Sha256Digest) {
        self.kernel.redraw();
        let epoch = self.account.epoch();
        self.cloud.host.held().consents.grant(epoch, digest);
    }

    /// Follows the account that was looked at. What the lane does not take is followed at the next look: until then no
    /// word is barred, and what is said in the chats is in no archive.
    pub(super) fn follow_seen_account(&mut self) {
        if self.cloud.is_account_due {
            let followed = self.follow_account_cloud();
            self.cloud.is_account_due = matches!(followed, Err(HostError::Busy(_)));
        }
    }

    /// Follows the account's unfinished runs and reads its moderation keywords.
    pub(super) fn follow_account_cloud(&mut self) -> Result<(), HostError> {
        let desk = self.cloud_desk()?;
        self.submit_cloud(
            None,
            desk,
            |desk| {
                // A run nobody could ask about is asked about again with the next look.
                let (_, heard) = desk.follow_runs();
                // Without a list nothing is blocked, and the next sync asks again (fail-open).
                desk.run(CloudJobService::sync_keywords).ok();
                if let Some(account) = desk.line.archive_account() {
                    // The archive keeps what is said from now on, so that has to be on record before
                    // the first turn ends.
                    ChatArchiveCoordinator::open(desk.storage.as_ref(), Some(&account), desk.clock.as_ref()).ok();
                }
                heard
            },
            |_: &mut Own<'_, CloudScope>, effects, heard| {
                // A job that ended leaves the pending runs; a run that waits for it learns of it here.
                effects.look_again(AutomationEffect::JobsHeard(heard));
                None
            },
        )
    }
}

impl DesktopHost {
    /// Runs `work` on the cloud lane; `answer` hears what it came to, once, from another thread.
    fn cloud_work<T: Send + 'static>(
        &self,
        window: Option<WindowId>,
        work: impl FnOnce(&CloudDesk) -> Result<T, CloudError> + Send + 'static,
        answer: impl FnOnce(Result<T, HostError>) + Send + 'static,
    ) {
        let mut answer = Answer::new(answer);
        let mut core = self.core.borrow_mut();
        let desk = match core.cloud_desk() {
            Ok(desk) => desk,
            Err(error) => {
                drop(core);
                return answer.give(Err(error));
            }
        };
        let worked = move |desk: &CloudDesk| {
            answer.started = true;
            let found = work(desk);
            answer.give(found.map_err(HostError::Cloud));
        };
        // A lane that does not take it drops the work, and the answer says so. That the account has gone the desk says.
        core.submit(cloud_job::<CloudScope, _>(window, desk, worked, |_, _, ()| None).within(&[])).ok();
    }

    /// Sends one first-party cloud tool call away from the frame. A billable call is ledgered before
    /// it leaves; an ambiguous answer is resolved read-only by request id, never by a second send.
    pub fn cloud_submit(
        &self,
        window: Option<WindowId>,
        call: CloudToolCall,
        answer: impl FnOnce(Result<DispatchOutcome, HostError>) + Send + 'static,
    ) {
        self.cloud_work(window, move |desk| desk.send(&call), answer);
    }

    /// Asks for the status of a job away from the frame, and updates its run.
    pub fn cloud_query(
        &self,
        window: Option<WindowId>,
        job: CloudJobId,
        answer: impl FnOnce(Result<JobStatus, HostError>) + Send + 'static,
    ) {
        self.cloud_work(window, move |desk| desk.run(|jobs, planner, ctx| jobs.query(&job, planner, ctx)), answer);
    }

    /// Looks up a run by its original request id away from the frame; nothing is sent again.
    pub fn cloud_look_up(
        &self,
        window: Option<WindowId>,
        request: RequestId,
        answer: impl FnOnce(Result<DispatchOutcome, HostError>) + Send + 'static,
    ) {
        self.cloud_work(window, move |desk| desk.run(|jobs, _, ctx| jobs.reconcile(&request, ctx)), answer);
    }

    /// Answers a question about footage away from the frame: with the transcript this account
    /// already has, by following the job that works on it, or by a new job for `clip`, whose bytes
    /// must still be the ones the user agreed to upload.
    pub fn cloud_ask_video(
        &self,
        window: Option<WindowId>,
        call: CloudToolCall,
        clip: Vec<u8>,
        answer: impl FnOnce(Result<VideoAnswer, HostError>) + Send + 'static,
    ) {
        let shelf = Arc::clone(&self.core.borrow().cloud.host.uploads);
        self.cloud_work(window, move |desk| desk.ask_video(&call, clip.into(), &shelf), answer);
    }

    /// Reads the account's moderation keywords again, away from the frame.
    pub fn sync_moderation_keywords(&self, answer: impl FnOnce(Result<ModerationRefresh, HostError>) + Send + 'static) {
        self.cloud_work(None, |desk| desk.run(CloudJobService::sync_keywords), answer);
    }

    /// Checks a turn against the keywords read for the current account. Sends nothing; without a
    /// list only the provider's own stop counts.
    pub fn moderate_text(&self, text: &str, provider_finish: Option<&str>) -> ModerationVerdict {
        let core = self.core.borrow();
        let jobs = core.cloud.host.read().unwrap_or_default();
        jobs.moderate(core.account.epoch(), text, provider_finish)
    }

    /// Sends one first-party cloud tool call and waits for the answer, so never from a frame or a
    /// press handler ([`Self::cloud_submit`] is for those). The host is free while the cloud works.
    pub fn cloud_dispatch(&self, call: &CloudToolCall) -> Result<DispatchOutcome, HostError> {
        self.cloud_wait(|desk| desk.send(call))
    }

    /// Looks up an unconfirmed cloud run by its request id and waits; nothing is sent again.
    pub fn cloud_reconcile(&self, request: &RequestId) -> Result<DispatchOutcome, HostError> {
        self.cloud_wait(|desk| desk.run(|jobs, _, ctx| jobs.reconcile(request, ctx)))
    }

    fn cloud_wait<T>(&self, work: impl FnOnce(&CloudDesk) -> Result<T, CloudError>) -> Result<T, HostError> {
        let desk = {
            let mut core = self.core.borrow_mut();
            core.finish_start();
            core.cloud_desk()?
        };
        let found = work(&desk);
        let mut core = self.core.borrow_mut();
        core.credentials_used(desk.credentials);
        core.kernel.redraw();
        Ok(found?)
    }

    pub fn cloud_snapshot(&self) -> Option<codepuppy_cloud::Snapshot> {
        self.core.borrow().cloud.host.read().map(|jobs| jobs.snapshot())
    }

    /// What the start's read-only reconciliation of unfinished cloud runs found.
    pub fn cloud_recovery(&self) -> Option<codepuppy_cloud::RecoveryReport> {
        self.core.borrow().cloud.host.held().recovery.clone()
    }

    /// The user agreed to upload the attachment with this digest to the cloud under the current
    /// account. A dispatch carrying it is refused until this is recorded; another account's
    /// consent does not count.
    pub fn grant_upload_consent(&self, digest: Sha256Digest) {
        self.core.borrow_mut().allow_upload(digest);
    }

    /// The user agreed to dispatch tasks of this project to the cloud under the current account
    /// (ADR-021#data: asked at the project's first explicit dispatch).
    pub fn grant_project_consent(&self, project: ProjectId) {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.cloud.host.allow_project(core.account.epoch(), project);
    }
}

// ── what an engine is told ───────────────────────────────────────────────────────────────────

const fn first_party(tool: CloudCallTool) -> FirstPartyCloudTool {
    match tool {
        CloudCallTool::CloudWebSearch => FirstPartyCloudTool::WebSearch,
        CloudCallTool::CloudWebFetch => FirstPartyCloudTool::WebFetch,
        CloudCallTool::CloudVision => FirstPartyCloudTool::Vision,
        CloudCallTool::CloudImageGenerate => FirstPartyCloudTool::ImageGenerate,
        CloudCallTool::CloudVideoUnderstand => FirstPartyCloudTool::VideoUnderstand,
        CloudCallTool::CloudDecide => FirstPartyCloudTool::Decide,
        CloudCallTool::CloudAccountStatus => FirstPartyCloudTool::AccountStatus,
        CloudCallTool::CloudDispatch => FirstPartyCloudTool::Dispatch,
        CloudCallTool::CloudStatus => FirstPartyCloudTool::Status,
        CloudCallTool::CloudCancel => FirstPartyCloudTool::Cancel,
    }
}

fn failed(code: &str, message: impl Into<String>, next: CloudFailureNext) -> CloudCallReply {
    let mut failure = CloudToolFailure::new(code, message, next);
    failure.certainty = Some(CloudCallCertainty::NotRun);
    CloudCallReply::failed(failure, None)
}

fn signed_out() -> CloudCallReply {
    failed(
        "not-authenticated",
        "Code Puppy is not signed in, or the sign-in is still recovering.",
        CloudFailureNext::CodepuppyAccess,
    )
}

/// Why an image has no place to go. Nothing was asked for and nothing charged.
fn no_place(refusal: OutputRefusal) -> CloudCallReply {
    let (code, why) = match refusal {
        OutputRefusal::Outside => {
            ("output-path-outside-project", String::from("output_path must stay inside the session project"))
        }
        other => ("output-path-unavailable", other.to_string()),
    };
    failed(code, why, CloudFailureNext::None)
}

/// The clip `path` of the project in `directory` and how long it lasts, or what the model is told in
/// place of it. Nothing was sent for one that cannot be used.
fn read_clip(directory: &str, path: &str) -> Result<(Vec<u8>, u64), CloudCallReply> {
    let unusable = |code, message: &str| failed(code, message, CloudFailureNext::None);
    let bytes = match project_clip(std::path::Path::new(directory), path, MAX_CLIP_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Err(unusable("video-too-large", &format!("the clip is larger than {MAX_CLIP_BYTES} bytes")));
        }
        Err(ContainmentError::Outside) => {
            return Err(unusable("video-outside-project", "the clip must be a file inside the session project"));
        }
        Err(ContainmentError::Missing | ContainmentError::NotAFile) => {
            return Err(unusable("video-not-found", "there is no such file in the session project"));
        }
        Err(ContainmentError::Io(kind)) => {
            return Err(unusable("video-unreadable", &format!("the clip cannot be read: {kind}")));
        }
    };
    let duration_ms = duration_ms(&bytes).ok_or_else(|| {
        unusable("video-unreadable", "the file is no MP4 or QuickTime clip that says how long it lasts")
    })?;
    Ok((bytes, duration_ms))
}

/// The answer to a video question, for the model that asked.
fn video_reply(transcript: &VideoTranscript) -> CloudCallReply {
    document(&serde_json::json!({
        "schema_version": 1, "model_revision": transcript.model_revision, "text": transcript.text,
        "usage": { "input_tokens": transcript.input_tokens, "output_tokens": transcript.output_tokens },
    }))
}

/// Tells a model that the cloud works on its call as `job`.
fn accepted(job: &CloudJobId) -> CloudCallReply {
    document(&serde_json::json!({ "schema_version": 1, "job_id": job.as_str(), "status": "queued" }))
}

fn document(value: &serde_json::Value) -> CloudCallReply {
    JsonDocument::from_json_text(&value.to_string()).map_or_else(|_| mismatched(), CloudCallReply::succeeded)
}

fn mismatched() -> CloudCallReply {
    cloud_failure_reply(CloudCallFailure::contract_mismatch(None))
}

/// Maps a domain-classified [`CloudCallFailure`] onto the sidecar wire reply without altering
/// its certainty, message or allowed action.
fn cloud_failure_reply(classified: CloudCallFailure) -> CloudCallReply {
    let next = match classified.next {
        CloudCallNext::None => CloudFailureNext::None,
        CloudCallNext::CodepuppyAccess => CloudFailureNext::CodepuppyAccess,
        CloudCallNext::CloudAccountStatus => CloudFailureNext::CloudAccountStatus,
    };
    let certainty = match classified.certainty {
        CallCertainty::NotRun => CloudCallCertainty::NotRun,
        CallCertainty::ChargedUnsaved => CloudCallCertainty::ChargedUnsaved,
        CallCertainty::RanResultLost => CloudCallCertainty::RanResultLost,
        CallCertainty::OutcomeUnknown => CloudCallCertainty::OutcomeUnknown,
    };
    let mut failure = CloudToolFailure::new(classified.code, classified.message, next);
    failure.certainty = Some(certainty);
    failure.request_id = classified.request_id.map(|id| id.as_str().to_owned());
    failure.retryable = Some(classified.retryable);
    CloudCallReply::failed(failure, classified.status)
}

/// Reads the image the cloud generated and puts it where it belongs; `codepuppy-cloud` owns
/// verification, epoch fencing, `busy` exclusivity and delivery retry accounting (I-46).
fn deliver_image(
    desk: &CloudDesk,
    id: &RequestId,
    body: &[u8],
    retire: bool,
    claim: Option<codepuppy_cloud::DeliveryClaim>,
    open: impl FnOnce(&ArtifactRef) -> Result<ImagePlace, OutputRefusal>,
) -> Result<codepuppy_cloud::SavedImage, CloudCallFailure> {
    let save = |p: ImagePlace, art: &ArtifactRef, b: &[u8]| {
        p.write(&*desk.file_store, &GeneratedImage::default_relative_path(art), b).map_err(save_failure)
    };
    let open = |art: &ArtifactRef| open(art).map_err(save_failure);
    desk.jobs.deliver_generated_image(id, desk.line.epoch, body, retire, claim, &desk.ctx(), open, save)
}

pub(super) fn fetch_due_image(desk: &CloudDesk, run: &codepuppy_cloud::PendingRun) {
    if let (codepuppy_cloud::PendingState::Answered { body }, Some(order)) = (&run.state, &run.order) {
        let _ = deliver_image(desk, &run.request_id, body, true, None, |art| {
            ImagePlace::ordered(order.folder.as_str(), run.save_to.as_deref(), run.save_over, art.sha256())
        });
    }
}

/// The document the cloud answered `request_id` with. One that was paid for can be read: the domain keeps any other as
/// a lost result.
fn document_reply(body: &[u8], request_id: &RequestId) -> CloudCallReply {
    JsonDocument::from_json_text(&String::from_utf8_lossy(body)).map_or_else(
        |_| cloud_failure_reply(CloudCallFailure::unreadable_answer(request_id)),
        CloudCallReply::succeeded,
    )
}

/// The reply to an engine's call, delegating outcome certainty and failure classification to `codepuppy-cloud`.
fn sidecar_reply(
    tool: FirstPartyCloudTool,
    outcome: Result<DispatchOutcome, HostError>,
    looked_up: bool,
) -> CloudCallReply {
    match outcome {
        Ok(DispatchOutcome::Answered { request_id, body }) => document_reply(&body, &request_id),
        Ok(DispatchOutcome::Accepted { job, .. }) => accepted(&job),
        Ok(other) => {
            CloudCallFailure::from_dispatch(tool, &other, looked_up).map_or_else(mismatched, cloud_failure_reply)
        }
        Err(HostError::Cloud(error)) => cloud_failure_reply(CloudCallFailure::from_domain_error(&error)),
        Err(HostError::CloudOffline | HostError::CloudNotConnected) => {
            failed("no-cloud-endpoint", "no cloud connection is available", CloudFailureNext::None)
        }
        Err(error) => cloud_failure_reply(CloudCallFailure::unknown("cloud_failed", error.to_string(), None)),
    }
}

/// The cloud over what a test keeps in place of the files.
#[cfg(test)]
impl CloudScope {
    pub(super) fn set_storage(&mut self, storage: Arc<dyn codepuppy_cloud::CloudStoragePorts>) {
        if let Some(host) = Arc::get_mut(&mut self.host) {
            host.storage = storage;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use codepuppy_account::{
        AccessToken, AccountIdentity, CredentialRecord, CredentialSlot, DiscoveredEndpoints, EndpointSet, EndpointUrl,
        EnvironmentTier, EnvironmentsV1, IssuedCredentials, SignInGrant, UnavailableAccountGateway,
    };
    use codepuppy_contracts::entities::{AccountId, PartId};
    use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
    use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
    use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
    use codepuppy_contracts::session::{PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot};
    use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
    use codepuppy_engine::sidecar_wire::CloudCallContext;
    use codepuppy_models::{CatalogModel, EngineModelsSnapshot, ModelCatalog};
    use codepuppy_platform::filesystem::list_tree;
    use codepuppy_platform::system::notifications::NotificationPermission;
    use codepuppy_platform::{
        CloudCredentialPort, CloudRouteTable, EndpointSource, HttpExchangePort, HttpRequest, HttpResponse,
        PlatformCloudTransport, TransportFailure,
    };
    use codepuppy_session::timeline::{
        AttachmentPart, EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole,
        PartPayload, TextPart, TimelineEvent,
    };
    use codepuppy_ui::Message;
    use codepuppy_workspace::{ClearLevel, ClearSubsystem, DataClearCoordinator};

    use super::*;
    use crate::PlatformWriteHardening;
    use crate::application::customization::tests::COMES_WITHIN;
    use crate::application::notices::tests::Center;

    const PNG: &[u8] = b"png-bytes-for-test";
    const ARTIFACT: &str = "art_tool_image_generate_00000000000000000000000000000000";

    // ── the cloud on the wire ───────────────────────────────────────────────────────────────

    /// One request as it arrived: its line and its credential.
    type Asked = (String, String);
    /// The line of a request and what it carried.
    type Sent = (String, Vec<u8>);
    type SiteFull = Arc<dyn Fn(&str) -> Result<(u16, Vec<(String, String)>, Vec<u8>), TransportFailure> + Send + Sync>;
    type RecordedHeaders = Vec<(String, Vec<(String, String)>)>;

    /// A cloud in this process, reached over the port every cloud request leaves by. It answers with
    /// what `site` says to a request line.
    #[derive(Clone)]
    struct Cloud {
        asked: Arc<Mutex<Vec<Asked>>>,
        bodies: Arc<Mutex<Vec<Sent>>>,
        headers: Arc<Mutex<RecordedHeaders>>,
        /// The credential the next request was given. A request does not say it.
        credential: Arc<Mutex<String>>,
        site: SiteFull,
    }

    /// Where the endpoints say that cloud is. Nothing connects to it.
    const BASE: &str = "http://127.0.0.1:9";

    impl Cloud {
        fn start(site: impl Fn(&str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> Self {
            Self::start_with_headers(move |line| {
                let (status, body) = site(line);
                (status, Vec::new(), body)
            })
        }

        fn start_with_headers(
            site: impl Fn(&str) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static,
        ) -> Self {
            Self::start_exchange(move |line| Ok(site(line)))
        }

        fn start_exchange(
            site: impl Fn(&str) -> Result<(u16, Vec<(String, String)>, Vec<u8>), TransportFailure> + Send + Sync + 'static,
        ) -> Self {
            Self {
                asked: Arc::default(),
                bodies: Arc::default(),
                headers: Arc::default(),
                credential: Arc::default(),
                site: Arc::new(site),
            }
        }

        /// What the requests with this line carried, as text, in order.
        fn bodies(&self, line: &str) -> Vec<String> {
            let bodies = self.bodies.lock().unwrap();
            let sent = bodies.iter().filter(|(known, _)| known == line);
            sent.map(|(_, body)| String::from_utf8_lossy(body).into_owned()).collect()
        }

        fn header_values(&self, line: &str, name: &str) -> Vec<String> {
            let headers = self.headers.lock().unwrap();
            headers
                .iter()
                .filter(|(known, _)| known == line)
                .filter_map(|(_, list)| list.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone()))
                .collect()
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }

        fn gives(&self, credential: &str) {
            credential.clone_into(&mut self.credential.lock().unwrap());
        }
    }

    impl HttpExchangePort for Cloud {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            let line = format!("{} {}", request.verb().as_str(), request.url().as_str().strip_prefix(BASE).unwrap());
            let credential = std::mem::take(&mut *self.credential.lock().unwrap());
            let bearer = if request.has_bearer() { format!("Bearer {credential}") } else { String::new() };
            self.bodies.lock().unwrap().push((line.clone(), request.body_bytes().to_vec()));
            self.headers.lock().unwrap().push((line.clone(), request.headers().to_vec()));
            self.asked.lock().unwrap().push((line.clone(), bearer));
            let (status, headers, body) = (self.site)(&line)?;
            Ok(HttpResponse { status, headers, body })
        }
    }

    /// The desktop's own connection to that cloud, which hears the credential an artifact is read with.
    struct Connection {
        transport: PlatformCloudTransport,
        cloud: Cloud,
    }

    impl CloudTransportPort for Connection {
        fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            self.transport.send(request)
        }

        fn send_observing_retry_after(
            &self,
            request: &DirectCloudHttpRequest,
        ) -> (Result<CloudAnswer, MutationFailure<CloudFailure>>, Option<u64>) {
            self.transport.send_observing_retry_after(request)
        }

        fn send_observed(&self, request: &DirectCloudHttpRequest) -> SendObservation {
            self.transport.send_observed(request)
        }

        fn looks_up_requests(&self) -> bool {
            self.transport.looks_up_requests()
        }

        fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
            self.transport.reconcile_by_request_id(epoch, request)
        }

        fn artifact(
            &self,
            artifact: &ArtifactRef,
            bearer: Redacted<String>,
        ) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
            self.cloud.gives(bearer.expose_secret());
            self.transport.artifact(artifact, bearer)
        }
    }

    struct At(&'static str);

    impl EndpointSource for At {
        fn endpoints(&self, _: Option<codepuppy_account::Edition>) -> Option<EndpointSet> {
            let url = EndpointUrl::parse_override(self.0).ok()?;
            let (web, platform, account, cloud) = (url.clone(), url.clone(), url.clone(), url.clone());
            Some(EndpointSet { web, platform, account, cloud, mcp: url })
        }
    }

    /// Names the route a request goes to as its credential.
    struct PerRoute(Cloud);

    impl CloudCredentialPort for PerRoute {
        fn bearer(&self, _: AccountEpoch, _: CloudAuthMode, route: CloudRoute) -> Option<Redacted<String>> {
            let credential = match route {
                // A clip is uploaded under the subject of its platform token, so that one is whole.
                CloudRoute::VideoUnderstand => {
                    let claims = serde_json::json!({
                        "schema_version": 1, "sub": "acct_a", "scope": ["cloud.dispatch"], "iat": 1_000, "exp": 5_000,
                        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
                        "purpose": "cloud.dispatch",
                    });
                    let part = |json: &str| codepuppy_account::base64url(json.as_bytes());
                    format!("{}.{}.sig", part(r#"{"alg":"EdDSA"}"#), part(&claims.to_string()))
                }
                route => format!("{route:?}"),
            };
            self.0.gives(&credential);
            Some(Redacted::new(credential))
        }
    }

    // ── what lies on this computer ──────────────────────────────────────────────────────────

    /// One write of a state file: the file, its bytes and the thread that wrote them.
    type Written = (CloudStateFile, Vec<u8>, std::thread::ThreadId);

    /// The cloud's state files, kept in memory.
    #[derive(Default)]
    struct Files(Mutex<Vec<Written>>);

    impl codepuppy_cloud::CloudStoragePorts for Files {
        fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            let files = self.0.lock().unwrap();
            let found = files.iter().rev().find(|(known, ..)| *known == file);
            Ok(found.map_or(RawReadOutcome::Missing, |(_, bytes, _)| RawReadOutcome::Bytes(bytes.clone())))
        }

        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            self.0.lock().unwrap().push((file, bytes.to_vec(), std::thread::current().id()));
            Ok(())
        }
    }

    /// Credentials that are not kept.
    struct Forgets;

    impl codepuppy_account::Ports for Forgets {
        fn store(&self, _: CredentialRecord<'_>) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn clear(&self, _: CredentialSlot) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn note_sign_in_over(&self, _: AccountEpoch) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn store_discovery(&self, _: &DiscoveredEndpoints) -> codepuppy_account::Persisted {
            Ok(())
        }
    }

    /// The sign-in of somebody at `now`, with one credential per purpose.
    pub(in crate::application) fn grant(now: UtcTimestamp) -> SignInGrant {
        let expires = UtcTimestamp::from_epoch_millis(now.epoch_millis() + 3_600_000);
        let token = |name: &str| AccessToken::new(Redacted::new(name.to_owned()), expires).unwrap();
        let credentials = IssuedCredentials {
            issued_at: now,
            platform: PlatformPurposeScope::ROUTE_BUNDLE
                .into_iter()
                .map(|scope| (scope, token(scope.wire())))
                .collect(),
            archive: Some(token("archive")),
            refresh_token: Redacted::new(String::from("refresh")),
        };
        let identity = AccountIdentity {
            account_id: AccountId::new("acct_a").unwrap(),
            display_name: String::from("a"),
            masked_phone_or_email: String::from("a@example.test"),
        };
        SignInGrant { identity, edition: None, credentials, discovery: None }
    }

    fn signed_in(now: UtcTimestamp) -> Arc<AccountService> {
        let service = AccountService::new(
            Box::new(Forgets),
            Box::new(ManualClock::starting_at(now)),
            EnvironmentsV1::locked().unwrap(),
            EnvironmentTier::Dev,
            AccountEpoch::new(1),
        );
        service.complete_sign_in(AccountEpoch::new(1), grant(now)).unwrap();
        Arc::new(service)
    }

    fn write(path: &Path, bytes: &[u8]) {
        codepuppy_storage::write_durable(path, bytes, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
    }

    fn read(path: &Path) -> Vec<u8> {
        match codepuppy_storage::read_raw(path).unwrap() {
            RawReadOutcome::Bytes(bytes) => bytes,
            RawReadOutcome::Missing => panic!("there is no {}", path.display()),
        }
    }

    /// Where the disk of one case keeps its record of files being replaced: cases run side by side and share none.
    fn record_file() -> PathBuf {
        let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        std::env::temp_dir().join(format!("cp-cloud-record-{}", own.as_str()))
    }

    /// A folder of its own under the system's temporary folder, emptied with the test.
    struct Folder(PathBuf);

    impl Folder {
        /// What makes it exist.
        const KEEP: &str = "README.md";

        fn new(name: &str) -> Self {
            let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            let path = std::env::temp_dir().join(format!("cp-cloud-{name}-{}", own.as_str()));
            write(&path.join(Self::KEEP), b"a project");
            Self(codepuppy_platform::directory_identity(&path).unwrap().canonical)
        }

        /// Every other file below it, as paths relative to it.
        fn files(&self) -> Vec<String> {
            let root = CanonicalDirectory::new(self.0.to_str().unwrap()).unwrap();
            let mut open = BTreeSet::new();
            loop {
                let (folders, files): (Vec<_>, Vec<_>) = list_tree(&root, &open)
                    .unwrap()
                    .into_iter()
                    .partition(|row| row.kind == codepuppy_workspace::TreeRowKind::Folder);
                let folders = folders.into_iter().map(|row| row.path).collect();
                if folders == open {
                    let mut files: Vec<_> =
                        files.into_iter().map(|row| row.path).filter(|path| path != Self::KEEP).collect();
                    files.sort();
                    return files;
                }
                open = folders;
            }
        }
    }

    impl Drop for Folder {
        /// Clears it the way the app clears its data.
        fn drop(&mut self) {
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.0.clone()).unwrap() };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let (mut clear, now) = (DataClearCoordinator::default(), clock().monotonic());
            let generation = clear.begin(ClearLevel::Data, now, 5_000).unwrap();
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).unwrap();
            }
            composition.wiper.wipe(&clear.authorize_wipe(generation).unwrap()).ok();
        }
    }

    /// The cloud domain of somebody signed in, connected to `cloud`.
    fn connected(cloud: &Cloud) -> (CloudHost, AccountEpoch) {
        connected_with(cloud, Arc::new(Files::default()), clock())
    }

    fn clock() -> Arc<ManualClock> {
        Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)))
    }

    fn connected_with(cloud: &Cloud, files: Arc<Files>, clock: Arc<ManualClock>) -> (CloudHost, AccountEpoch) {
        connected_store(cloud, files, clock)
    }

    fn connected_store(
        cloud: &Cloud,
        storage: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
        clock: Arc<ManualClock>,
    ) -> (CloudHost, AccountEpoch) {
        let account = signed_in(clock.now_utc());
        let epoch = account.current_epoch();
        let uploads = Arc::new(UploadShelf::default());
        let transport = PlatformCloudTransport::new(
            Arc::new(cloud.clone()),
            Arc::new(At(BASE)),
            Arc::new(PerRoute(cloud.clone())),
            CloudRouteTable::desktop_baseline(),
            uploads.clone(),
        );
        let host = CloudHost {
            storage,
            transport: Some(Arc::new(Connection { transport, cloud: cloud.clone() })),
            limits: codepuppy_cloud::CheckedLimits::locked(),
            uploads,
            account: Some((account, Arc::new(UnavailableAccountGateway))),
            ids: Arc::new(SequentialIdMint::default()),
            clock,
            file_store: crate::composition::test_system_disk(record_file()).store,
            calls: CallsUnderWay::default(),
            held: Mutex::default(),
        };
        host.restored(host.restore(epoch)());
        (host, epoch)
    }

    fn folder_store(root: &Path) -> Arc<codepuppy_storage::CloudStateFileStore> {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.to_path_buf()).unwrap() };
        codepuppy_platform::prepare_channel_root(&layout).unwrap();
        let resolved = codepuppy_storage::resolve_data_layout(&layout).unwrap();
        Arc::new(codepuppy_storage::CloudStateFileStore::new(&resolved, Arc::new(PlatformWriteHardening)))
    }

    /// What the engine is told after its session in `directory` called `tool`.
    fn called(cloud: &(CloudHost, AccountEpoch), directory: &Path, tool: CloudCallTool, input: &str) -> CloudCallReply {
        let id = || String::from("id");
        let directory = directory.to_str().unwrap().to_owned();
        let call = CloudCallContext { directory, session_id: id(), agent: id(), call_id: id(), message_id: id() };
        let input = JsonDocument::from_json_text(input).unwrap();
        cloud.0.call(cloud.1, &CloudCallRequest { call, tool, input }).reply
    }

    /// An engine that offers one model and takes every prompt.
    #[derive(Default)]
    struct Engine(Mutex<Vec<PromptSubmissionSnapshot>>);

    impl codepuppy_session::PromptTransportPort for Engine {
        fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
            self.0.lock().unwrap().push(submission.clone());
            PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for Engine {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    fn model() -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("fable").unwrap() }
    }

    impl ApprovalReplyPort for Engine {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }
    }

    struct Offered;

    impl codepuppy_models::RegistrationSource for Offered {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, codepuppy_models::CatalogError> {
            Ok(EngineModelsSnapshot { generation: GENERATION, facts: EngineModelFacts::Ready(vec![model()]) })
        }
    }

    const GENERATION: EngineGeneration = EngineGeneration::new(1);
    const FRAME: EngineCall = EngineCall { generation: GENERATION, frame: Some(42) };

    /// An application of somebody signed in as `cloud` knows them, over a data root that nothing here
    /// writes and an engine that keeps what it was sent.
    fn application(name: &str, (cloud, epoch): (CloudHost, AccountEpoch)) -> (DesktopHost, Arc<Engine>) {
        let nonce = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let folder = std::env::temp_dir().join(format!("cp-cloud-host-{name}-{}", nonce.as_str()));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let EngineModelRef { provider_id, model_id } = model();
        let config = crate::HostConfig {
            workspace: Some(CanonicalDirectory::new(folder.to_str().unwrap()).unwrap()),
            account: AccountFacts { epoch, account: None, logged_in: true, account_usable: true, verified: true },
            catalog: CatalogFacts {
                platform_provider_id: Some(provider_id),
                catalog: Some(ModelCatalog {
                    default_platform_model: Some(model_id.clone()),
                    platform_models: vec![CatalogModel { id: model_id, name: "Fable".into(), variants: Vec::new() }],
                    byok_providers: Vec::new(),
                }),
                ..CatalogFacts::default()
            },
            locale: Locale::ZhCn,
        };
        let engine = Arc::new(Engine::default());
        let mut environment = crate::HostEnvironment::system(|_| None);
        environment.engine_generation = GENERATION;
        environment.registration = Some(Box::new(Offered));
        environment.prompts = Some(engine.clone());
        environment.approvals = Some(engine.clone());
        let host = composition.desktop_host(config, environment);
        {
            let mut core = host.core.borrow_mut();
            core.cloud.host = Arc::new(cloud);
            // The account is the one the cloud was connected with.
            core.account.set_unconnected(epoch);
        }
        (host, engine)
    }

    fn failure(reply: CloudCallReply) -> CloudToolFailure {
        match reply {
            CloudCallReply::Failed { failure, .. } => failure,
            CloudCallReply::Succeeded { output, .. } => panic!("it succeeded: {}", output.to_json_text()),
        }
    }

    // ── generated images ────────────────────────────────────────────────────────────────────

    /// The answer of `/v1/tools/image_generate` as `cloud-native-tools.test.ts` has it, for an image
    /// that hashes to `sha256`.
    fn generated(sha256: &str) -> Vec<u8> {
        serde_json::json!({
            "provider": "openai", "model": "gpt-image-2.5-flare", "width": 1024, "height": 1024, "image_count": 1,
            "reservation_id": "res_fixture", "input_tokens": 10, "output_tokens": 20,
            "artifacts": [{
                "schemaVersion": 1, "id": ARTIFACT, "source": "cloud", "name": "image.png", "size": PNG.len(),
                "claimedMime": "image/png", "detectedMime": "image/png", "sha256": sha256, "trust": "platform",
                "role": "primary",
                "contentRef": {
                    "kind": "http-stream", "url": format!("/v1/cloud/artifacts/{ARTIFACT}/content"), "auth": "bearer",
                },
                "verification": { "status": "verified" },
                "provenance": { "producer": "tool", "tool": "image_generate" },
            }],
        })
        .to_string()
        .into_bytes()
    }

    fn png_digest() -> String {
        Sha256Digest::hash_bytes(PNG).to_hex()
    }

    const GENERATE: &str = "POST /v1/tools/image_generate";

    fn is_generate(asked: &[Asked]) -> usize {
        asked.iter().filter(|(line, _)| line == GENERATE).count()
    }

    #[test]
    fn a_generated_image_is_charged_once_and_saved_where_the_model_asked() {
        let cloud =
            Cloud::start(|line| if line == GENERATE { (200, generated(&png_digest())) } else { (200, PNG.to_vec()) });
        let (host, project) = (connected(&cloud), Folder::new("saved"));
        let own = format!(".codepuppy/runs/{ARTIFACT}/artifacts/image.png");
        for (input, file) in [
            (r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#, "assets/cat.png"),
            (r#"{"prompt":"a cat"}"#, own.as_str()),
        ] {
            let before = cloud.asked().len();
            let reply = called(&host, &project.0, CloudCallTool::CloudImageGenerate, input);
            let CloudCallReply::Succeeded { output, .. } = reply else { panic!("{input}: {reply:?}") };
            let saved: serde_json::Value = serde_json::from_str(&output.to_json_text()).unwrap();
            let path = project.0.join(file);
            let said = serde_json::json!({ "saved_path": path, "width": 1024, "height": 1024, "sha256": png_digest() });
            assert_eq!(saved, said, "{input}");
            assert_eq!(read(&path), PNG, "{input}");
            let read = format!("GET /v1/cloud/artifacts/{ARTIFACT}/content");
            let expected = [
                (String::from(GENERATE), String::from("Bearer ImageGenerate")),
                (read, String::from("Bearer artifact.read")),
            ];
            assert_eq!(cloud.asked()[before..], expected, "{input}: made once and read once");
        }
        assert_eq!(project.files(), [own.as_str(), "assets/cat.png"], "and nothing else is left behind");
    }

    #[test]
    fn an_image_that_would_leave_the_project_is_neither_charged_nor_written() {
        let cloud =
            Cloud::start(|line| if line == GENERATE { (200, generated(&png_digest())) } else { (200, PNG.to_vec()) });
        let (host, project, outside) = (connected(&cloud), Folder::new("escape"), Folder::new("escape-outside"));
        write(&project.0.join("folder/notes.txt"), b"notes");
        let absolute = outside.0.join("cat.png").to_str().unwrap().to_owned();
        for (path, code) in [
            ("../cat.png", "output-path-outside-project"),
            ("a/../../cat.png", "output-path-outside-project"),
            (absolute.as_str(), "output-path-outside-project"),
            ("folder", "output-path-unavailable"),
        ] {
            let input = serde_json::json!({ "prompt": "a cat", "output_path": path }).to_string();
            let refused = failure(called(&host, &project.0, CloudCallTool::CloudImageGenerate, &input));
            assert_eq!(refused.code, code, "{path}");
        }
        assert_eq!((cloud.asked(), outside.files()), (Vec::new(), Vec::new()));
    }

    #[test]
    fn an_image_whose_place_is_taken_while_it_is_made_takes_nothing_away() {
        for while_reading in [false, true] {
            let project = Folder::new("taken");
            let theirs = project.0.join("assets/cat.png/notes.txt");
            let cloud = Cloud::start(move |line| {
                if (line == GENERATE) != while_reading {
                    write(&theirs, b"notes");
                }
                if line == GENERATE { (200, generated(&png_digest())) } else { (200, PNG.to_vec()) }
            });
            let input = r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#;
            let refused = failure(called(&connected(&cloud), &project.0, CloudCallTool::CloudImageGenerate, input));
            assert_eq!(refused.code, "disk", "{while_reading}");
            assert_eq!(
                (project.files().as_slice(), is_generate(&cloud.asked())),
                (&["assets/cat.png/notes.txt".to_owned()][..], 1)
            );
        }
        assert_eq!(
            save_failure(OutputRefusal::Outside).code,
            "output-path-outside-project",
            "a folder that became a link"
        );
    }

    #[test]
    fn an_image_takes_the_place_of_what_stood_there_when_it_was_ordered_and_of_nothing_else() {
        use crate::application::input::tests::run_tool;
        // What stood there, what the user has there by the time the image comes, and whether it comes later.
        for (case, stood, theirs, later) in [
            ("replaced", Some("old"), None, false),
            ("replaced-later", Some("old"), None, true),
            ("appeared", None, Some("theirs"), false),
            ("appeared-later", None, Some("theirs"), true),
            ("changed", Some("old"), Some("theirs"), false),
            ("changed-later", Some("old"), Some("theirs"), true),
        ] {
            let (project, store) = (Folder::new(case), Folder::new(&format!("{case}-store")));
            let place = project.0.join("assets/cat.png");
            if let Some(stood) = stood {
                write(&place, stood.as_bytes());
            }
            let comes = Arc::new(AtomicBool::new(!later));
            let (gate, taken, once) = (Arc::clone(&comes), place.clone(), AtomicBool::new(true));
            let cloud = Cloud::start_exchange(move |line| {
                if line == GENERATE {
                    return Ok((200, Vec::new(), generated(&png_digest())));
                }
                if let Some(theirs) = theirs.filter(|_| once.swap(false, Ordering::SeqCst)) {
                    write(&taken, theirs.as_bytes());
                }
                if gate.load(Ordering::SeqCst) {
                    return Ok((200, Vec::new(), PNG.to_vec()));
                }
                Err(TransportFailure::Unreachable)
            });
            let clock = clock();
            let input = r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#;
            let first = connected_store(&cloud, folder_store(&store.0), Arc::clone(&clock));
            let reply = called(&first, &project.0, CloudCallTool::CloudImageGenerate, input);
            drop(first);
            let open = |run: &str| {
                clock.advance_millis(60_000);
                let connected = connected_store(&cloud, folder_store(&store.0), Arc::clone(&clock));
                let (host, _) = application(&format!("{case}-{run}"), connected);
                let mut page = host
                    .open_window(Surface::Customization)
                    .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
                settle_window_bounded(&mut page, 12);
                (host, page)
            };
            let there = || String::from_utf8(read(&place)).unwrap();
            let fetched = || cloud.asked().iter().filter(|(line, _)| line != GENERATE).count();
            let image = String::from_utf8(PNG.to_vec()).unwrap();
            if theirs.is_none() && !later {
                assert!(matches!(reply, CloudCallReply::Succeeded { .. }), "{case}: {reply:?}");
                assert_eq!(there(), image, "{case}");
                continue;
            }
            assert_eq!(failure(reply).code, if later { "network" } else { "disk" }, "{case}");
            comes.store(true, Ordering::SeqCst);
            let mut opened = open("again");
            if let Some(theirs) = theirs {
                assert_eq!(there(), theirs, "{case}: a later try takes nothing away either");
                assert_eq!(fetched(), 1, "{case}: nothing is fetched while there is no place for it");
                assert!(window_has_text(&opened.1, "数据文件的位置被别的文件或文件夹占用"), "{case}");
                run_tool("/bin/mv", &["assets/cat.png", "theirs.png"], &project.0);
                opened = open("moved");
            }
            assert_eq!((there(), opened.0.cloud_snapshot().unwrap().pending.len()), (image, 0), "{case}");
            assert_eq!(is_generate(&cloud.asked()), 1, "{case}: paid once");
        }
    }

    #[test]
    fn an_image_that_cannot_be_saved_is_not_made_again_and_leaves_nothing_behind() {
        let wrong = "b".repeat(64);
        for (sha256, content, code) in [
            (png_digest(), (404, Vec::new()), "not-found"),
            (png_digest(), (500, Vec::new()), "network"),
            (wrong, (200, PNG.to_vec()), "sha256-mismatch"),
            (png_digest(), (200, b"png".to_vec()), "size-mismatch"),
        ] {
            let answer = generated(&sha256);
            let cloud =
                Cloud::start(move |line| if line == GENERATE { (200, answer.clone()) } else { content.clone() });
            let project = Folder::new(&format!("unsaved-{code}"));
            let input = r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#;
            let unsaved = failure(called(&connected(&cloud), &project.0, CloudCallTool::CloudImageGenerate, input));
            assert_eq!((unsaved.code.as_str(), unsaved.retryable), (code, Some(false)));
            assert!(unsaved.message.contains(ARTIFACT), "{code}: {}", unsaved.message);
            assert_eq!((is_generate(&cloud.asked()), project.files()), (1, Vec::new()), "{code}");
        }
    }

    // ── runs whose outcome is not known ─────────────────────────────────────────────────────

    const DISPATCH: &str = "POST /v1/cloud/jobs";

    #[test]
    fn a_task_without_an_answer_is_asked_for_under_its_key_and_then_left_to_the_user() {
        let cloud = Cloud::start(|_| (500, Vec::new()));
        let (host, project) = (connected(&cloud), Folder::new("unknown"));
        let input = r#"{"kind":"code-review"}"#;
        let unknown = failure(called(&host, &project.0, CloudCallTool::CloudDispatch, input));
        assert_eq!((unknown.code.as_str(), unknown.retryable), ("outcome-unknown", Some(false)));
        assert!(unknown.message.contains("cannot be looked up"), "{}", unknown.message);

        let runs = || host.0.read().unwrap().runs();
        assert_eq!(unknown.request_id.as_deref(), Some(runs()[0].request_id.as_str()));
        let state = codepuppy_cloud::PendingState::Unconfirmed {
            cause: codepuppy_contracts::primitives::AmbiguousCause::ServerError,
        };
        assert_eq!(runs()[0].state, state, "what became of the send, not of a lookup nobody made");
        let (followed, heard) = host.0.desk(host.1).unwrap().follow_runs();
        assert_eq!((followed, heard, runs()[0].state.clone()), (Ok(()), Vec::new(), state));
        let asked: Vec<String> = cloud.asked().into_iter().map(|(line, _)| line).collect();
        assert_eq!(asked, [DISPATCH; 3], "nothing claims to follow it");

        // Whoever wants the same afterwards asks ONCE more under the same key (ONE budget of 3 + 1 explicit re-entry = 4).
        called(&host, &project.0, CloudCallTool::CloudDispatch, input);
        let keys: BTreeSet<_> = cloud.bodies(DISPATCH).iter().map(|body| key_of(body)).collect();
        assert_eq!((cloud.bodies(DISPATCH).len(), keys.len(), runs().len()), (4, 1, 1), "one charge");
        called(&host, &project.0, CloudCallTool::CloudDispatch, r#"{"kind":"doc-gen"}"#);
        assert_eq!(runs().len(), 2, "another task is another one");
    }

    /// The key the cloud knows the task `body` by.
    fn key_of(body: &str) -> String {
        let task: serde_json::Value = serde_json::from_str(body).unwrap();
        task["idempotency_key"].as_str().unwrap().to_owned()
    }

    /// A task that came to the cloud although its answer was lost is there, and the second time says so. One that
    /// the cloud then refuses to talk about may be there as well.
    #[test]
    fn a_lost_answer_is_asked_for_and_a_refusal_after_it_settles_nothing() {
        let accepted = br#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#;
        for (at, (second, is_there)) in
            [((202, accepted.to_vec()), true), ((403, Vec::new()), false)].into_iter().enumerate()
        {
            let count = AtomicUsize::new(0);
            let cloud = Cloud::start(move |_| match count.fetch_add(1, Ordering::SeqCst) {
                0 => (503, Vec::new()),
                1 => second.clone(),
                _ => (202, accepted.to_vec()),
            });
            let (host, project) = (connected(&cloud), Folder::new(&format!("asked-again-{at}")));
            let ask = || called(&host, &project.0, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#);
            let first = ask();
            assert_eq!(matches!(first, CloudCallReply::Succeeded { .. }), is_there, "{first:?}");
            if !is_there {
                assert_eq!(failure(first).code, "outcome-unknown");
                assert!(matches!(ask(), CloudCallReply::Succeeded { .. }));
            }
            let keys: BTreeSet<_> = cloud.bodies(DISPATCH).iter().map(|body| key_of(body)).collect();
            assert_eq!((keys.len(), host.0.read().unwrap().runs().len()), (1, 1));
        }
    }

    #[test]
    fn a_run_with_a_job_is_followed_by_the_status_of_that_job() {
        let cloud = Cloud::start(|line| match line {
            DISPATCH => (202, br#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#.to_vec()),
            _ => (500, Vec::new()),
        });
        let (host, project) = (connected(&cloud), Folder::new("followed"));
        let reply = called(&host, &project.0, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#);
        assert!(matches!(reply, CloudCallReply::Succeeded { .. }), "{reply:?}");
        let (followed, _) = host.0.desk(host.1).unwrap().follow_runs();
        assert_eq!(followed, Err(CloudError::Unreachable));
        let asked: Vec<String> = cloud.asked().into_iter().map(|(line, _)| line).collect();
        assert_eq!(asked, [DISPATCH, "GET /v1/cloud/jobs/job_1"]);
        assert_eq!(host.0.read().unwrap().runs().len(), 1, "a status that did not arrive changes nothing");
    }

    /// Whoever waits for a job hears once how it ended, after they allowed notices. One that was stopped is no news.
    #[test]
    fn the_end_of_a_job_is_told_once_and_a_click_leads_to_where_the_cloud_is() {
        let made = Arc::new(AtomicUsize::new(0));
        let cloud = Cloud::start(move |line| {
            let status = |job: &str, status: &str| {
                let kind = if job == "job_1" { "a-kind-of-tomorrow" } else { "code-review" };
                format!(r#"{{"schema_version":1,"job_id":"{job}","status":"{status}","kind":"{kind}"}}"#).into_bytes()
            };
            match line {
                DISPATCH => (202, status(&format!("job_{}", made.fetch_add(1, Ordering::SeqCst)), "queued")),
                "GET /v1/cloud/jobs/job_0" => (200, status("job_0", "completed")),
                "GET /v1/cloud/jobs/job_1" => (200, status("job_1", "failed")),
                "GET /v1/cloud/jobs/job_2" => (200, status("job_2", "cancelled")),
                "GET /v1/cloud/jobs/job_3" => (200, status("job_3", "running")),
                _ => (404, Vec::new()),
            }
        });
        let (connected, project) = (connected(&cloud), Folder::new("told"));
        for _ in 0..4 {
            let reply = called(&connected, &project.0, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#);
            assert!(matches!(reply, CloudCallReply::Succeeded { .. }), "{reply:?}");
        }
        let (host, _engine) = application("jobs-told", connected);
        let center = Center::with(NotificationPermission::NotAsked);
        host.notify_by(center.notices());
        let look = || {
            host.core.borrow_mut().follow_account_cloud().unwrap();
            host.flush_background();
            host.poll_background();
            host.flush_background();
        };
        look();
        assert_eq!((center.shown(), center.asked()), (Vec::new(), 2), "the user is asked first");
        center.answer(NotificationPermission::Allowed);
        let told = center.shown();
        let mut said: Vec<_> = told.iter().map(|notice| (notice.title.as_str(), notice.body.as_str())).collect();
        said.sort_unstable();
        assert_eq!(said, [("云任务失败", "云端任务"), ("云任务已完成", "代码审查")]);
        look();
        assert_eq!(center.shown().len(), 2, "once");

        center.click(&told[0]);
        let links: Vec<_> = host.later_launches().into_iter().flat_map(|launch| launch.links).collect();
        assert_eq!(links, ["codepuppy://extensions"]);
    }

    /// The lane that shows notices has no place as something ends. The user hears of it at the next look, and once. Of a
    /// question that nobody waits for by then they hear nothing.
    #[test]
    fn what_the_user_is_to_hear_of_waits_for_a_place_in_its_lane() {
        use codepuppy_platform::system::notifications::{Notice, NotificationPage, NotificationTarget};
        use feature_settings::AlertKind;

        use crate::application::system::alerts::Alert;

        let cloud = Cloud::start(|_| (404, Vec::new()));
        let (host, _engine) = application("told-late", connected(&cloud));
        let center = Center::with(NotificationPermission::Allowed);
        host.notify_by(center.notices());
        let tells = |id: &str, kind| {
            let notice = Notice {
                id: id.to_owned(),
                title: id.to_owned(),
                body: String::new(),
                group: None,
                sound: false,
                target: NotificationTarget::Page(NotificationPage::Settings),
            };
            host.tell(Alert { kind, notice, is_always_shown: true });
        };
        let held = host.core.borrow_mut().fill_lane(LaneName::Host);
        tells("done", AlertKind::Agent);
        tells("per_1", AlertKind::Permissions);
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Host);
        assert_eq!(center.shown(), [], "there was no place");
        for look in ["the first", "the second"] {
            host.poll_background();
            host.flush_background();
            let told: Vec<_> = center.shown().into_iter().map(|notice| notice.id).collect();
            assert_eq!(told, ["done"], "{look} look");
        }
    }

    /// The files of a job may come much later than its end, also after a restart; the user heard of the end when it was.
    #[test]
    fn a_job_that_ended_in_an_earlier_run_of_the_application_is_not_told_of_again() {
        let cloud = Cloud::start(|line| {
            let status = |status: &str| {
                format!(r#"{{"schema_version":1,"job_id":"job_1","status":"{status}","kind":"docs"}}"#).into_bytes()
            };
            match line {
                DISPATCH => (202, status("queued")),
                "GET /v1/cloud/jobs/job_1" => (200, status("completed")),
                // Its files are not to be had for now.
                _ => (503, Vec::new()),
            }
        });
        let (files, project) = (Arc::new(Files::default()), Folder::new("told-before"));
        let starts = || connected_with(&cloud, files.clone(), clock());
        let told = |name: &str, connected| {
            let (host, _engine) = application(name, connected);
            let center = Center::with(NotificationPermission::Allowed);
            host.notify_by(center.notices());
            host.core.borrow_mut().follow_account_cloud().unwrap();
            for _ in 0..2 {
                host.flush_background();
                host.poll_background();
            }
            center.shown().into_iter().map(|notice| notice.body).collect::<Vec<_>>()
        };
        let first = starts();
        let folder = CanonicalDirectory::new(project.0.to_str().unwrap()).unwrap();
        let order = codepuppy_cloud::TaskOrder { kind: Some(String::from("docs")), folder, session: None, run: None };
        let task = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"docs"}"#.to_vec());
        first.0.desk(first.1).unwrap().send(&CloudToolCall { order: Some(order), ..task }).unwrap();
        assert_eq!(told("jobs-told-first", first), ["写文档"]);
        let second = starts();
        let whose = second.0.whose(second.1).unwrap();
        assert_eq!(second.0.read().unwrap().activity(&whose).len(), 1, "its files are still to come");
        assert!(told("jobs-told-later", second).is_empty());
    }

    /// The cloud does not give the files of a task that is over. The page of its folder says so with the task; the user has
    /// them fetched from there, and they are listed in its place.
    #[test]
    fn the_files_the_cloud_still_has_of_a_task_are_fetched_from_the_page_of_its_folder() {
        use feature_workspace::{FeatureAction, FilesShown, ProducedScope, RunFileState, RunsState, WorkspaceTab};

        let gives = Arc::new(AtomicBool::new(false));
        let given = Arc::clone(&gives);
        let cloud = Cloud::start(move |line| {
            let status = |status: &str| {
                format!(r#"{{"schema_version":1,"job_id":"job_1","status":"{status}","kind":"docs"}}"#).into_bytes()
            };
            let artifact = serde_json::json!({
                "schemaVersion": 1, "id": "art_1", "name": "report.md", "size": 6,
                "contentRef": { "kind": "http-stream", "url": "/v1/cloud/artifacts/art_1/content" },
            });
            match line {
                DISPATCH => (202, status("queued")),
                "GET /v1/cloud/jobs/job_1" => (200, status("completed")),
                _ if !given.load(Ordering::SeqCst) => (404, Vec::new()),
                "GET /v1/cloud/jobs/job_1/artifacts" => {
                    (200, serde_json::json!({ "artifacts": [artifact] }).to_string().into_bytes())
                }
                "GET /v1/cloud/artifacts/art_1/content" => (200, b"report".to_vec()),
                _ => (404, Vec::new()),
            }
        });
        let (connected, project) = (connected(&cloud), Folder::new("fetched-from-the-page"));
        let folder = CanonicalDirectory::new(project.0.to_str().unwrap()).unwrap();
        let order = codepuppy_cloud::TaskOrder { kind: None, folder: folder.clone(), session: None, run: None };
        let task = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"docs"}"#.to_vec());
        connected.0.desk(connected.1).unwrap().send(&CloudToolCall { order: Some(order), ..task }).unwrap();
        let (host, _engine) = application("fetched-from-the-page", connected);
        let window = host.open_window_in(folder).window();
        host.show_column(window, codepuppy_ui::Column::Rail, true);
        for action in [
            FeatureAction::SelectTab(WorkspaceTab::Files),
            FeatureAction::ShowFiles(FilesShown::Produced),
            FeatureAction::ShowProduced(ProducedScope::Project),
        ] {
            host.workspace_action(window, action).unwrap();
        }
        let look = || {
            for _ in 0..4 {
                host.flush_background();
                host.poll_background();
            }
            let core = host.core.borrow();
            match core.workspace_page_props(window, core.windows.get(&window).unwrap()).tasks.runs {
                RunsState::Read { runs, usage } => (runs, usage),
                other => panic!("{other:?}"),
            }
        };
        host.core.borrow_mut().follow_account_cloud().unwrap();
        let (runs, usage) = look();
        assert_eq!((runs.len(), usage.as_str()), (1, "0 B · 0 个文件"));
        assert_eq!((&runs[0].files[..], runs[0].trouble), (&[][..], Some(Message::WorkspaceRunOwed)));

        gives.store(true, Ordering::SeqCst);
        host.workspace_action(window, FeatureAction::FetchRun { run: String::from("job_1") }).unwrap();
        let (runs, usage) = look();
        let files: Vec<_> = runs[0].files.iter().map(|file| (file.name.as_str(), file.state)).collect();
        assert_eq!((files, runs[0].trouble), (vec![("report.md", RunFileState::Unverified)], None));
        assert_eq!((runs.len(), usage.as_str()), (1, "6 B · 1 个文件"));
        assert_eq!(cloud.asked().iter().filter(|(line, _)| line == DISPATCH).count(), 1, "it is not paid for again");
    }

    #[test]
    fn a_job_the_model_stops_leaves_the_runs_and_a_lost_answer_to_that_is_read_back() {
        const STOP: &str = "POST /v1/cloud/jobs/job_1/cancel";
        const STATUS: &str = "GET /v1/cloud/jobs/job_1";
        let job = |status: &str| {
            let job = serde_json::json!({ "schema_version": 1, "job_id": "job_1", "status": status, "accepted": true });
            job.to_string().into_bytes()
        };
        // The cloud stops it, does not answer, or had finished it before.
        for (stopped, read, left, asked) in [
            ((200, job("cancelled")), "cancelled", 0, vec![STOP]),
            ((200, job("cancelling")), "cancelling", 1, vec![STOP]),
            ((500, Vec::new()), "cancelled", 0, vec![STOP, STATUS]),
            ((500, Vec::new()), "running", 1, vec![STOP, STATUS]),
            ((409, Vec::new()), "completed", 0, vec![STOP, STATUS]),
        ] {
            let (answer, read_back) = (stopped.clone(), job(read));
            let cloud = Cloud::start(move |line| match line {
                DISPATCH => (202, br#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#.to_vec()),
                STOP => answer.clone(),
                _ => (200, read_back.clone()),
            });
            let (host, project) = (connected(&cloud), Folder::new("stops"));
            called(&host, &project.0, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#);
            let reply = called(&host, &project.0, CloudCallTool::CloudCancel, r#"{"job_id":"job_1"}"#);
            let CloudCallReply::Succeeded { output, .. } = reply else { panic!("{read}: {reply:?}") };
            assert!(output.to_json_text().contains(read), "{read}: {output:?}");
            assert_eq!(host.0.read().unwrap().runs().len(), left, "{read}");
            let lines: Vec<String> = cloud.asked().into_iter().map(|(line, _)| line).skip(1).collect();
            assert_eq!(lines, asked, "{read}: the cancel is sent once");
        }
    }

    #[test]
    fn a_request_of_an_earlier_account_is_not_looked_up_for_this_one() {
        struct Finds(Mutex<usize>);
        impl CloudTransportPort for Finds {
            fn send(&self, _: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
                Ok(CloudAnswer::Body(Vec::new()))
            }

            fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
                *self.0.lock().unwrap() += 1;
                ReconcileFinding::NotReceived
            }
        }
        let (finds, epoch) = (Arc::new(Finds(Mutex::default())), AccountEpoch::new(2));
        let line = AccountLine {
            transport: finds.clone(),
            account: None,
            epoch,
            last_generation: AtomicU64::new(0),
            cancel: CancelSignal::default(),
        };
        let request = RequestId::new("req_1").unwrap();
        let found = line.reconcile_by_request_id(AccountEpoch::new(1), &request);
        assert!(matches!(found, ReconcileFinding::Unreachable { .. }), "{found:?}: it could be sent again");
        assert_eq!(*finds.0.lock().unwrap(), 0);
        assert_eq!(line.reconcile_by_request_id(epoch, &request), ReconcileFinding::NotReceived);
    }

    #[test]
    fn a_task_that_may_not_leave_says_why_and_what_would_help() {
        let cloud = Cloud::start(|_| (404, Vec::new()));
        let (host, project) = (connected(&cloud), Folder::new("refused"));
        let secret = format!("sk-{}", "a".repeat(24));
        let whole = serde_json::json!({ "kind": "code-review", "input": { "diff": "x".repeat(1024 * 1024) } });
        let leaks = serde_json::json!({ "kind": "code-review", "input": { "diff": secret } });
        for (task, code, says) in
            [(whole, "envelope-too-large", "send the changes"), (leaks, "secrets-detected", "input.diff")]
        {
            let refused = failure(called(&host, &project.0, CloudCallTool::CloudDispatch, &task.to_string()));
            assert_eq!(refused.code, code);
            assert!(refused.message.contains(says) && !refused.message.contains(&secret), "{}", refused.message);
        }
        for (missing, code) in [
            (CloudError::ProjectConsentMissing, "project-consent-required"),
            (CloudError::UploadConsentMissing, "upload-consent-required"),
        ] {
            let says = missing.to_string();
            let refused = failure(sidecar_reply(FirstPartyCloudTool::Dispatch, Err(HostError::Cloud(missing)), false));
            assert_eq!((refused.code.as_str(), refused.message), (code, says));
        }
        assert_eq!(cloud.asked(), Vec::new());
    }

    // ── questions about a clip ──────────────────────────────────────────────────────────────

    /// A real clip of 40 ms (`platform-sample.provenance.json`).
    const CLIP: &[u8] = include_bytes!("../../../../tests/samples/platform-sample.mp4");
    /// `VideoJobResultV1` as the platform's own serializer writes it.
    const CLIP_ANSWER: &str = include_str!(
        "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/video-understanding/job-inline.json"
    );
    const CLIP_JOB: &str = "GET /v1/cloud/jobs/job_clip";

    /// The answer to the question about all of [`CLIP`]: the sample's, for the range that was asked.
    fn clip_answer() -> serde_json::Value {
        let fixture: serde_json::Value = serde_json::from_str(CLIP_ANSWER).unwrap();
        let mut answer = fixture["value"].clone();
        answer["source_range"] = serde_json::json!({ "start_ms": 0, "end_ms": 40 });
        answer
    }

    /// The status of the job on a clip.
    fn clip_job(status: &str, result: &serde_json::Value) -> Vec<u8> {
        let job = serde_json::json!({
            "schema_version": 1, "job_id": "job_clip", "status": status, "progress": null, "artifact_ids": [],
            "result": result, "error": null,
        });
        job.to_string().into_bytes()
    }

    #[test]
    fn a_model_asks_about_a_clip_of_its_project_and_pays_for_the_answer_once() {
        let cloud = Cloud::start(|line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            CLIP_JOB => (200, clip_job("completed", &clip_answer())),
            _ => (404, Vec::new()),
        });
        let ((host, epoch), project) = (connected(&cloud), Folder::new("clip"));
        write(&project.0.join("a.mp4"), CLIP);
        let directory = project.0.to_str().unwrap();
        let ask = |question: &str| {
            let input = serde_json::json!({ "source": { "kind": "path", "path": "a.mp4" }, "question": question });
            host.call_tool(
                &host.calls.accept(EngineCall { generation: EngineGeneration::new(0), frame: None }, epoch),
                FirstPartyCloudTool::VideoUnderstand,
                directory,
                None,
                &input.to_string(),
                None,
            )
        };
        let said = |called: EngineCloudCall| {
            let CloudCallReply::Succeeded { output, .. } = called.reply else { panic!("{:?}", called.reply) };
            serde_json::from_str::<serde_json::Value>(&output.to_json_text()).unwrap()
        };

        let started = ask("what is said?");
        assert!(matches!(&started.news, Some(JobNews::Accepted(job)) if job.as_str() == "job_clip"));
        let running = serde_json::json!({ "schema_version": 1, "job_id": "job_clip", "status": "queued" });
        assert_eq!(said(started), running);
        assert_eq!(said(ask("what is said?")), running, "it is followed, not asked again");
        let sent = cloud.bodies(DISPATCH);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("what is said?") && sent[0].contains(&*String::from_utf8_lossy(CLIP)));

        host.call_tool(
            &host.calls.accept(EngineCall { generation: EngineGeneration::new(0), frame: None }, epoch),
            FirstPartyCloudTool::Status,
            directory,
            None,
            r#"{"job_id":"job_clip"}"#,
            None,
        );
        let answer = clip_answer();
        let answered = serde_json::json!({
            "schema_version": 1, "model_revision": answer["model_revision"], "text": answer["response"]["text"],
            "usage": answer["usage"],
        });
        assert_eq!(said(ask("what is said?")), answered);
        assert_eq!(cloud.bodies(DISPATCH).len(), 1);
        // The user let these calls upload the clip, and nobody else.
        assert_eq!(host.held().consents, codepuppy_cloud::UploadConsentLedger::default());
    }

    #[test]
    fn a_clip_that_cannot_be_asked_about_is_not_sent() {
        let cloud = Cloud::start(|_| (202, clip_job("queued", &serde_json::Value::Null)));
        let ((host, epoch), project) = (connected(&cloud), Folder::new("no-clip"));
        write(&project.0.join("notes.txt"), b"no clip");
        let away = std::env::temp_dir().join("a.mp4");
        for (path, code) in [
            ("gone.mp4", "video-not-found"),
            ("notes.txt", "video-unreadable"),
            ("../a.mp4", "video-not-found"),
            (away.to_str().unwrap(), "video-outside-project"),
        ] {
            let input = serde_json::json!({ "source": { "kind": "path", "path": path }, "question": "q" });
            let directory = project.0.to_str().unwrap();
            let called = host.call_tool(
                &host.calls.accept(EngineCall { generation: EngineGeneration::new(0), frame: None }, epoch),
                FirstPartyCloudTool::VideoUnderstand,
                directory,
                None,
                &input.to_string(),
                None,
            );
            assert_eq!(failure(called.reply).code, code, "{path}");
        }
        assert_eq!(cloud.asked(), Vec::new());
    }

    // ── a video question of a tool call, step by step ───────────────────────────────────────

    /// The place of [`CLIP`] in the video it was cut from.
    const PART: (u64, u64) = (60_000, 60_040);

    fn part_answer() -> serde_json::Value {
        let mut answer = clip_answer();
        answer["source_range"] = serde_json::json!({ "start_ms": PART.0, "end_ms": PART.1 });
        answer
    }

    /// Starts the question about the file `path` of a media folder, as the cut of [`PART`].
    fn start_of(path: &str) -> VideoAction {
        VideoAction::Start {
            question: String::from("what is said?"),
            model: None,
            clip: codepuppy_cloud::CutClip {
                path: path.to_owned(),
                digest: Sha256Digest::hash_bytes(CLIP),
                byte_size: CLIP.len() as u64,
            },
            range: codepuppy_cloud::SourceRange::new(PART.0, PART.1).unwrap(),
        }
    }

    fn tool_call(id: &str) -> CloudCallContext {
        let (directory, session_id) = (String::from("/project"), String::from("ses_1"));
        CloudCallContext {
            directory,
            session_id,
            agent: String::from("build"),
            call_id: id.to_owned(),
            message_id: String::from("msg_1"),
        }
    }

    /// One step of the tool call `id`.
    fn step(
        (host, epoch): &(CloudHost, AccountEpoch),
        media: &Folder,
        id: &str,
        action: VideoAction,
    ) -> Result<VideoStanding, VideoFailure> {
        host.video_understand(*epoch, &media.0, &tool_call(id), action, Box::new(|| ())).reply
    }

    #[test]
    fn a_tool_call_asks_about_a_cut_clip_and_finds_its_answer_after_a_restart() {
        let done = Arc::new(AtomicBool::new(false));
        let finished = Arc::clone(&done);
        let cloud = Cloud::start(move |line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            CLIP_JOB if finished.load(Ordering::SeqCst) => (200, clip_job("completed", &part_answer())),
            CLIP_JOB => (200, clip_job("running", &serde_json::Value::Null)),
            _ => (404, Vec::new()),
        });
        let (files, media) = (Arc::new(Files::default()), Folder::new("cut"));
        write(&media.0.join("cuts/a.mp4"), CLIP);
        let host = connected_with(&cloud, Arc::clone(&files), clock());
        let VideoStanding { request_id, state } = step(&host, &media, "call_1", start_of("cuts/a.mp4")).unwrap();
        assert!(matches!(&state, VideoState::Running { job, .. } if job.as_str() == "job_clip"), "{state:?}");
        let sent = cloud.bodies(DISPATCH).remove(0);
        assert!(sent.contains(r#""source_range":{"end_ms":60040,"start_ms":60000}"#), "{sent}");
        assert!(sent.contains(&*String::from_utf8_lossy(CLIP)));
        assert_eq!(host.0.held().consents, codepuppy_cloud::UploadConsentLedger::default(), "for this call only");

        // The application starts again and the job goes on meanwhile.
        done.store(true, Ordering::SeqCst);
        let host = connected_with(&cloud, Arc::clone(&files), clock());
        let query = || VideoAction::Query(request_id.clone());
        assert_eq!(step(&host, &media, "call_2", query()), Err(VideoFailure::Unauthorized), "another call's");
        let answered = step(&host, &media, "call_1", query()).unwrap();
        let VideoState::Answered { transcript, range, cached, .. } = &answered.state else { panic!("{answered:?}") };
        assert_eq!((transcript.text.as_str(), *cached), (part_answer()["response"]["text"].as_str().unwrap(), false));
        assert_eq!((range.start_ms(), range.end_ms()), PART);
        // Another call that asks the same about the same cut pays nothing.
        let again = step(&host, &media, "call_2", start_of("cuts/a.mp4")).unwrap();
        assert!(matches!(again.state, VideoState::Answered { cached: true, .. }), "{again:?}");
        assert_eq!(cloud.bodies(DISPATCH).len(), 1);
        // Another account hears nothing of it.
        let other = host.0.video_understand(host.1.next(), &media.0, &tool_call("call_1"), query(), Box::new(|| ()));
        assert_eq!((other.reply, other.credentials_moved), (Err(VideoFailure::Unauthorized), false));

        // A clear of the data root holds what an answer writes on its own thread.
        let here = std::thread::current().id();
        assert!(files.0.lock().unwrap().iter().all(|(_, _, writer)| *writer == here));
    }

    #[test]
    fn a_tool_call_that_gives_up_stops_its_job_and_one_the_cloud_did_not_hear_of_is_stopped_later() {
        let reached = Arc::new(AtomicBool::new(false));
        let hears = Arc::clone(&reached);
        let cloud = Cloud::start(move |line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            CANCEL_CLIP if hears.load(Ordering::SeqCst) => (200, clip_job("cancelled", &serde_json::Value::Null)),
            CLIP_JOB if hears.load(Ordering::SeqCst) => (200, clip_job("running", &serde_json::Value::Null)),
            _ => (500, Vec::new()),
        });
        let (files, media) = (Arc::new(Files::default()), Folder::new("gives-up"));
        write(&media.0.join("a.mp4"), CLIP);
        let host = connected_with(&cloud, Arc::clone(&files), clock());
        let started = step(&host, &media, "call_1", start_of("a.mp4")).unwrap();
        let cancelled = step(&host, &media, "call_1", VideoAction::Cancel(started.request_id.clone())).unwrap();
        assert_eq!(cancelled.state, VideoState::Cancelled);
        let query = VideoAction::Query(started.request_id);
        assert_eq!(step(&host, &media, "call_1", query), Err(VideoFailure::Cancelled));
        assert_eq!(host.0.read().unwrap().runs().len(), 1, "it still runs, as far as anybody knows");

        reached.store(true, Ordering::SeqCst);
        let host = connected_with(&cloud, files, clock());
        let runs = host.0.read().unwrap().runs();
        host.0.desk(host.1).unwrap().run(|jobs, planner, ctx| Ok(jobs.look(&runs, planner, ctx))).unwrap();
        assert_eq!(host.0.read().unwrap().runs(), Vec::new());
        assert_eq!((cloud.bodies(CANCEL_CLIP).len(), cloud.bodies(DISPATCH).len()), (2, 1));
    }

    #[test]
    fn a_video_question_that_gets_no_answer_says_why_in_a_code() {
        let media = Folder::new("codes");
        write(&media.0.join("a.mp4"), CLIP);
        write(&media.0.join("other.mp4"), PNG);
        let asked = |answer: (u16, Vec<u8>), path: &str| {
            let cloud = Cloud::start(move |_| answer.clone());
            let host = connected(&cloud);
            let failure = step(&host, &media, "call_1", start_of(path)).unwrap_err();
            (failure.code().to_owned(), cloud.asked().len())
        };
        let away = std::env::current_exe().unwrap();
        let refusal = |code: &str| serde_json::json!({ "error": { "code": code } }).to_string().into_bytes();
        for (answer, path, code, sent) in [
            ((202, Vec::new()), away.to_str().unwrap(), "upload-path-invalid", 0),
            ((202, Vec::new()), "gone.mp4", "snapshot-changed", 0),
            ((202, Vec::new()), "other.mp4", "snapshot-changed", 0),
            ((402, Vec::new()), "a.mp4", "payment-required", 1),
            ((413, refusal("video_input_exceeds_upstream")), "a.mp4", "video_input_exceeds_upstream", 1),
            ((500, Vec::new()), "a.mp4", "outcome-unknown", 1),
        ] {
            assert_eq!(asked(answer, path), (code.to_owned(), sent), "{path}");
        }

        // One that may have been charged is not sent again, whoever asks and however often.
        let cloud = Cloud::start(|_| (500, Vec::new()));
        let mut host = connected(&cloud);
        for call in ["call_1", "call_1", "call_2"] {
            assert_eq!(step(&host, &media, call, start_of("a.mp4")), Err(VideoFailure::OutcomeUnknown));
        }
        assert_eq!(cloud.asked().len(), 1);
        host.0.transport = None;
        assert_eq!(step(&host, &media, "call_1", start_of("a.mp4")), Err(VideoFailure::Unavailable));
    }

    #[test]
    fn a_video_question_an_answer_may_not_record_any_more_is_not_sent() {
        /// The state files of a data root that was emptied after the answer was admitted.
        struct Emptied;
        impl codepuppy_cloud::CloudStoragePorts for Emptied {
            fn read(&self, _: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
                Ok(RawReadOutcome::Missing)
            }

            fn write(&self, _: CloudStateFile, _: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
                Err(MutationFailure::definite(StorageFailure::Interrupted))
            }
        }
        let cloud = Cloud::start(|_| (202, clip_job("queued", &serde_json::Value::Null)));
        let (mut host, media) = (connected(&cloud), Folder::new("emptied"));
        write(&media.0.join("a.mp4"), CLIP);
        host.0.storage = Arc::new(Emptied);
        assert_eq!(step(&host, &media, "call_1", start_of("a.mp4")), Err(VideoFailure::Unavailable));
        assert_eq!((cloud.asked(), host.0.read().unwrap().runs()), (Vec::new(), Vec::new()));
    }

    // ── the transcript of an attached video ─────────────────────────────────────────────────

    const CANCEL_CLIP: &str = "POST /v1/cloud/jobs/job_clip/cancel";

    /// Attaches a file `name` that holds `bytes` to the draft of `window`, as a press does once the
    /// file was read. Returns where its transcript is kept.
    fn attach(host: &DesktopHost, window: WindowId, folder: &Folder, name: &str, bytes: &[u8]) -> PrefetchKey {
        write(&folder.0.join(name), bytes);
        let file = crate::bindings::conversation::file_attachment(&folder.0.join(name));
        let digest = Sha256Digest::hash_bytes(bytes);
        // The file is in the draft either way; its chip says when it gets no transcript.
        host.attach_to_draft(window, file, Some(digest)).ok();
        settle(host);
        PrefetchKey { workspace: host.draft_key(window).unwrap().workspace, digest }
    }

    /// Lets the host do everything it can do by now.
    fn settle(host: &DesktopHost) {
        for _ in 0..3 {
            host.poll_background();
            host.flush_background();
        }
    }

    /// What the card on the page of `window` asks about: what is to be done with, or the question itself.
    fn card(host: &DesktopHost, window: WindowId) -> Option<String> {
        use codepuppy_ui::components::{ApprovalDockCard, ApprovalTarget};
        let page = host.page(window).unwrap();
        let card = page.component::<ApprovalDockCard>(feature_conversation::APPROVAL)?;
        match (page.component::<ApprovalTarget>("conversation/approval:target"), &card.title) {
            (Some(asked), _) => asked.target.clone(),
            (None, codepuppy_ui::ChoiceLabel::Text(title)) => Some(title.clone()),
            (None, codepuppy_ui::ChoiceLabel::Message(key)) => Some((*key).to_owned()),
        }
    }

    fn answer(host: &DesktopHost, window: WindowId, answer: ApprovalAnswer) -> Result<(), HostError> {
        host.conversation_action(window, ConversationAction::AnswerApproval(answer))
    }

    /// How far the transcript of `key` is; `None` when nobody holds it.
    fn transcript(host: &DesktopHost, key: &PrefetchKey) -> Option<TranscriptPrefetchState> {
        host.core.borrow().conversation.snapshot().media.entry(key).map(|entry| entry.state.clone())
    }

    fn has_failed(host: &DesktopHost, key: &PrefetchKey) -> bool {
        matches!(transcript(host, key), Some(TranscriptPrefetchState::Failed { .. }))
    }

    /// The texts among the parts of the prompt the engine got as number `index`, after its files.
    fn texts_with_files(engine: &Engine, index: usize) -> (usize, Vec<String>) {
        let prompts = engine.0.lock().unwrap();
        let files = |part: &&PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::File { .. });
        let after = prompts[index].parts.iter().skip_while(|part| !files(part));
        let texts = after.clone().filter_map(|part| match part {
            PromptPartSnapshotV1::Text { text } => Some(text.clone()),
            _ => None,
        });
        (after.filter(files).count(), texts.collect())
    }

    #[test]
    fn a_video_whose_upload_the_user_allows_goes_along_with_the_first_prompt_as_its_transcript() {
        let statuses = Arc::new(Mutex::new(VecDeque::from(["queued", "running"])));
        let cloud = Cloud::start(move |line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            CLIP_JOB => match statuses.lock().unwrap().pop_front() {
                Some(status) => (200, clip_job(status, &serde_json::Value::Null)),
                None => {
                    let mut said = clip_answer();
                    said["response"]["text"] = "第一句\n\n第二句".into();
                    (200, clip_job("completed", &said))
                }
            },
            _ => (404, Vec::new()),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, engine) = application("transcribed", connected);
        let (window, folder) = (host.open_window(Surface::Conversation).window(), Folder::new("transcribed"));

        let key = attach(&host, window, &folder, "会议.mp4", CLIP);
        let asked = card(&host, window).unwrap();
        assert!(asked.contains("会议.mp4"), "{asked}");
        assert_eq!((cloud.asked(), transcript(&host, &key)), (Vec::new(), Some(TranscriptPrefetchState::Queued)));
        // The answer is to the card that was drawn: one that shows none answers nothing.
        let draw = |page: Surface| {
            host.set_surface(window, page);
            host.present(window, codepuppy_ui::host::Env::new(false, 1.0), 1280.0);
        };
        draw(Surface::Models);
        assert_eq!(answer(&host, window, ApprovalAnswer::AllowOnce), Err(HostError::NoChatSession));
        draw(Surface::Conversation);
        answer(&host, window, ApprovalAnswer::AllowOnce).unwrap();
        assert_eq!(card(&host, window), None);
        settle(&host);
        let sent = cloud.bodies(DISPATCH);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains(&*String::from_utf8_lossy(CLIP)));
        let making = TranscriptPrefetchState::Transcribing {
            job_id: Some(CloudJobId::new("job_clip").unwrap()),
            progress_pct: 0,
        };
        for asked in 0..3 {
            assert_eq!(cloud.bodies(CLIP_JOB).len(), asked, "it is asked about now and then, not on every frame");
            assert_eq!(transcript(&host, &key), Some(making.clone()));
            clock.advance_millis(5_000);
            settle(&host);
        }
        let ready =
            TranscriptPrefetchState::Ready { transcript_summary: "第一句\n\n第二句".into(), segment_count: 2 };
        assert_eq!(transcript(&host, &key), Some(ready));

        send(&host, window, "整理会议记录").unwrap();
        let (files, texts) = texts_with_files(&engine, 0);
        assert_eq!((files, texts.len()), (1, 1), "{texts:?}");
        assert!(texts[0].contains("会议.mp4") && texts[0].contains("第一句\n\n第二句"), "{texts:?}");

        // The same footage needs no second upload, in no chat of this account.
        let other = host.open_window(Surface::Conversation).window();
        attach(&host, other, &folder, "again.mp4", CLIP);
        assert_eq!((card(&host, other), cloud.bodies(DISPATCH).len()), (None, 1));
    }

    #[test]
    fn a_video_the_user_keeps_here_is_not_uploaded_and_goes_out_as_it_is() {
        let cloud = Cloud::start(|_| (202, clip_job("queued", &serde_json::Value::Null)));
        let (host, engine) = application("kept-here", connected(&cloud));
        let (window, folder) = (host.open_window(Surface::Conversation).window(), Folder::new("kept-here"));
        send(&host, window, "hi").unwrap();

        // What the engine waits for comes first, and an answer to it says nothing about the file.
        let key = attach(&host, window, &folder, "a.mp4", CLIP);
        let session = host.core.borrow().chat_session(window).unwrap();
        let facts = codepuppy_permissions::fingerprint::ApprovalFacts {
            canonical_tool_id: codepuppy_contracts::entities::CanonicalToolId::new("builtin:shell").unwrap(),
            origin: codepuppy_contracts::entities::ToolOrigin::Builtin,
            namespace: None,
            action: codepuppy_permissions::fingerprint::ApprovalAction::Shell { program: String::from("cargo") },
            normalized_resources: vec![String::from("cargo")],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        };
        host.approval_asked(ApprovalRequestId::new("apr_1").unwrap(), session, facts, "cargo").unwrap();
        assert_eq!(card(&host, window).as_deref(), Some("cargo"));
        answer(&host, window, ApprovalAnswer::Deny).unwrap();
        settle(&host);
        assert_eq!(transcript(&host, &key), Some(TranscriptPrefetchState::Queued));

        assert!(card(&host, window).unwrap().contains("a.mp4"));
        answer(&host, window, ApprovalAnswer::Deny).unwrap();
        assert_eq!((card(&host, window), has_failed(&host, &key)), (None, true));
        send(&host, window, "look").unwrap();
        assert_eq!(texts_with_files(&engine, 1), (1, Vec::new()));

        // Without an answer the file goes out as well, and the question goes with it.
        attach(&host, window, &folder, "b.mp4", &[CLIP, &[0, 0, 0, 8], b"free"].concat());
        assert!(card(&host, window).unwrap().contains("b.mp4"));
        send(&host, window, "and this").unwrap();
        assert_eq!((texts_with_files(&engine, 2), card(&host, window)), ((1, Vec::new()), None));
        assert_eq!(cloud.asked(), Vec::new());
    }

    #[test]
    fn the_first_task_the_user_sends_to_the_cloud_is_their_consent_for_its_project() {
        use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
        use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
        const DISPATCH_TOOL: &str = "plugin:codepuppy-cloud:cloud_dispatch";
        let cloud = Cloud::start(|_| (404, Vec::new()));
        let (host, _) = application("project-consent", connected(&cloud));
        let window = host.open_window(Surface::Conversation).window();
        send(&host, window, "review this").unwrap();
        let (session, (project, _, directory)) = {
            let core = host.core.borrow();
            (core.chat_session(window).unwrap(), core.chat_project(window).unwrap())
        };
        let agreed = |project: &ProjectId| {
            let core = host.core.borrow();
            let epoch = core.account.epoch();
            core.cloud.host.held().consents.covers_project(epoch, project)
        };
        for (request, tool, said, consent) in [
            ("apr_1", DISPATCH_TOOL, ApprovalAnswer::Deny, false),
            ("apr_2", "plugin:codepuppy-cloud:cloud_image_generate", ApprovalAnswer::AllowOnce, false),
            ("apr_3", "mcp:other:cloud_dispatch", ApprovalAnswer::AllowOnce, false),
            ("apr_4", DISPATCH_TOOL, ApprovalAnswer::AllowOnce, true),
        ] {
            let facts = ApprovalFacts {
                canonical_tool_id: CanonicalToolId::new(tool).unwrap(),
                origin: ToolOrigin::Plugin,
                namespace: None,
                action: ApprovalAction::Tool,
                normalized_resources: vec![String::from("*")],
                binding_evidence_digest: None,
                workspace_directory: Some(directory.clone()),
                target_identity: None,
            };
            host.approval_asked(ApprovalRequestId::new(request).unwrap(), session.clone(), facts, request).unwrap();
            answer(&host, window, said).unwrap();
            settle(&host);
            assert_eq!((card(&host, window), agreed(&project)), (None, consent), "{request}");
        }
        assert!(!agreed(&ProjectId::new("prj_other").unwrap()));
    }

    #[test]
    fn a_transcript_nobody_waits_for_any_more_is_stopped_in_the_cloud() {
        for uploading in [false, true] {
            let cloud = Cloud::start(|line| match line {
                DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
                CANCEL_CLIP => (200, clip_job("cancelled", &serde_json::Value::Null)),
                _ => (404, Vec::new()),
            });
            let clock = clock();
            let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
            let (host, _) = application("stopped", connected);
            let (window, folder) = (host.open_window(Surface::Conversation).window(), Folder::new("stopped"));
            let url = crate::bindings::conversation::file_attachment(&folder.0.join("a.mp4")).url;
            let remove =
                || host.conversation_action(window, ConversationAction::RemoveAttachment(url.clone())).unwrap();

            // Before the answer there is nothing to stop, and nothing left to ask.
            let key = attach(&host, window, &folder, "a.mp4", CLIP);
            assert!(card(&host, window).is_some());
            remove();
            settle(&host);
            assert_eq!((card(&host, window), transcript(&host, &key), cloud.asked()), (None, None, Vec::new()));

            attach(&host, window, &folder, "a.mp4", CLIP);
            answer(&host, window, ApprovalAnswer::AllowOnce).unwrap();
            if !uploading {
                settle(&host);
            }
            remove();
            settle(&host);
            clock.advance_millis(5_000);
            settle(&host);
            let asked: Vec<String> = cloud.asked().into_iter().map(|(line, _)| line).collect();
            assert_eq!(asked, [DISPATCH, CANCEL_CLIP], "{uploading}");
            assert_eq!(host.core.borrow().cloud.host.read().unwrap().runs(), Vec::new(), "{uploading}");

            // Attached again after that, it is a job of its own, which nobody stops.
            let key = attach(&host, window, &folder, "a.mp4", CLIP);
            settle(&host);
            clock.advance_millis(1_000);
            settle(&host);
            let asked: Vec<String> = cloud.asked().into_iter().map(|(line, _)| line).collect();
            assert_eq!(asked, [DISPATCH, CANCEL_CLIP, DISPATCH], "{uploading}");
            assert!(matches!(transcript(&host, &key), Some(TranscriptPrefetchState::Transcribing { .. })));
        }
    }

    /// One account has one job for the same video, wherever it is attached.
    #[test]
    fn a_video_in_two_projects_keeps_its_job_until_both_have_taken_it_away() {
        let cloud = Cloud::start(|line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            CANCEL_CLIP => (200, clip_job("cancelled", &serde_json::Value::Null)),
            _ => (200, clip_job("running", &serde_json::Value::Null)),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, _) = application("two-projects", connected);
        let folder = Folder::new("two-projects");
        let stopped = || cloud.bodies(CANCEL_CLIP).len();
        let keys: Vec<(WindowId, PrefetchKey)> = ["one", "two"]
            .into_iter()
            .map(|project| {
                let window = host.open_window(Surface::Conversation).window();
                let project = folder.0.join(project);
                write(&project.join("README.md"), b"a project");
                let path = project.to_str().unwrap().to_owned();
                host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
                settle(&host);
                let key = attach(&host, window, &folder, "a.mp4", CLIP);
                if card(&host, window).is_some() {
                    answer(&host, window, ApprovalAnswer::AllowOnce).unwrap();
                }
                settle(&host);
                (window, key)
            })
            .collect();
        assert_ne!(keys[0].1, keys[1].1);
        assert_eq!(cloud.bodies(DISPATCH).len(), 1);
        for (at, (window, key)) in keys.iter().enumerate() {
            assert!(matches!(transcript(&host, key), Some(TranscriptPrefetchState::Transcribing { .. })), "{at}");
            let url = crate::bindings::conversation::file_attachment(&folder.0.join("a.mp4")).url;
            host.conversation_action(*window, ConversationAction::RemoveAttachment(url)).unwrap();
            settle(&host);
            clock.advance_millis(5_000);
            settle(&host);
            assert_eq!(stopped(), at, "the last one ends it");
        }
    }

    #[test]
    fn a_video_that_gets_no_transcript_goes_out_as_it_is() {
        const LOST: &str = "a.mp4 is gone";
        const LATER: &str = "another account";
        for (case, name, dispatched, status) in [
            ("no clip", "notes.mp4", 202, "completed"),
            ("sound alone", "a.m4a", 202, "completed"),
            ("no balance", "a.mp4", 402, "completed"),
            ("a job that fails", "a.mp4", 202, "failed"),
            ("a job without an answer", "a.mp4", 202, "completed"),
            (LOST, "a.mp4", 202, "completed"),
            (LATER, "a.mp4", 202, "running"),
        ] {
            let cloud = Cloud::start(move |line| match line {
                DISPATCH => (dispatched, clip_job("queued", &serde_json::Value::Null)),
                _ => (200, clip_job(status, &serde_json::Value::Null)),
            });
            let clock = clock();
            let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
            let (host, engine) = application("raw", connected);
            let (window, folder) = (host.open_window(Surface::Conversation).window(), Folder::new("raw"));
            let bytes = if case == "no clip" { b"not really a film" } else { CLIP };
            let key = attach(&host, window, &folder, name, bytes);
            if ["no clip", "sound alone"].contains(&case) {
                assert_eq!((card(&host, window), cloud.asked()), (None, Vec::new()), "{case}: nothing to ask for");
            } else {
                assert!(card(&host, window).is_some(), "{case}");
                if case == LOST {
                    write(&folder.0.join(name), PNG);
                }
                answer(&host, window, ApprovalAnswer::AllowOnce).unwrap();
                settle(&host);
                if case == LATER {
                    let mut core = host.core.borrow_mut();
                    let later = core.account.epoch().next();
                    core.account.set_epoch(later);
                    core.cloud.host.retain_consents(later);
                }
                clock.advance_millis(5_000);
                settle(&host);
                assert_eq!(cloud.bodies(DISPATCH).len(), usize::from(case != LOST), "{case}");
            }
            assert!(has_failed(&host, &key), "{case}: {:?}", transcript(&host, &key));
            send(&host, window, "look").unwrap();
            assert_eq!(texts_with_files(&engine, 0), (1, Vec::new()), "{case}");
        }
    }

    // ── what a conversation sends ───────────────────────────────────────────────────────────

    const KEYWORDS: &str = "GET /api/chat-archive/keywords";
    const TURNS: &str = "POST /api/chat-archive/turns";
    /// `ChatArchiveKeywordsResponseV1` as the website's consumer fixture has it.
    const KEYWORD_LIST: &str = include_str!(
        "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json"
    );

    fn keyword_list() -> Vec<u8> {
        let fixture: serde_json::Value = serde_json::from_str(KEYWORD_LIST).unwrap();
        fixture["value"].to_string().into_bytes()
    }

    /// Writes `text` into the composer of `window` and presses send.
    fn send(host: &DesktopHost, window: WindowId, text: &str) -> Result<(), HostError> {
        host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
        let sent = host.conversation_action(window, ConversationAction::Send);
        host.poll_background();
        host.flush_background();
        sent
    }

    #[test]
    fn a_message_with_a_blocked_word_does_not_leave_and_stays_in_the_composer() {
        let cloud = Cloud::start(|line| if line == KEYWORDS { (200, keyword_list()) } else { (404, Vec::new()) });
        let (host, engine) = application("moderated", connected(&cloud));
        let window = host.open_window(Surface::Conversation).window();
        let sent = || engine.0.lock().unwrap().iter().map(|prompt| prompt.text.clone()).collect::<Vec<_>>();

        // Without a list nothing is blocked, and nothing says that it was checked.
        send(&host, window, "前一个合成词后").unwrap();
        assert_eq!(sent(), ["前一个合成词后"]);

        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        let blocked = Err(HostError::OperationRefused(Message::AutomationRunBlocked));
        assert_eq!(send(&host, window, "前一个合成词后"), blocked);
        assert_eq!((sent().len(), host.draft(window).as_str()), (1, "前一个合成词后"), "it can be changed and sent");

        // The keys that send say the same, on both pages that share the draft.
        let mods = codepuppy_ui::host::Mods::CMD;
        let keys = KeyEvent { key: Key::Enter, mods };
        let pages =
            [(Surface::Conversation, feature_conversation::COMPOSER), (Surface::Models, feature_models::DRAFT_KEY)];
        for (surface, composer) in pages {
            host.set_surface(window, surface);
            host.record_intent_result(window, Ok(()));
            let is_text = host.handle_key(window, &keys, Some(composer));
            assert!(!is_text && host.run_key(window, &keys));
            host.poll_background();
            host.flush_background();
            assert_eq!(sent().len(), 1, "{surface:?} sent the blocked message");
            assert_eq!(host.job_error(window), blocked.clone().err(), "{surface:?} says why");
            assert_eq!(host.draft(window), "前一个合成词后");
        }
        send(&host, window, "别的话").unwrap();
        assert_eq!(sent(), ["前一个合成词后", "别的话"]);
    }

    /// The lane has no place as the account was looked at. Its words are read at the next look, also when nobody looks at
    /// the account again.
    #[test]
    fn the_words_of_an_account_are_read_once_the_lane_has_a_place() {
        let cloud = Cloud::start(|line| if line == KEYWORDS { (200, keyword_list()) } else { (404, Vec::new()) });
        let (host, _engine) = application("followed-late", connected(&cloud));
        let passes = || host.core.borrow().text_passes("前一个合成词后");
        let held = host.core.borrow_mut().fill_lane(LaneName::Cloud);
        host.core.borrow_mut().cloud_effect(CloudEffect::FollowAccount).unwrap();
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Cloud);
        assert!(passes(), "there was no place");
        host.poll_background();
        host.flush_background();
        assert!(!passes(), "its words were never read");
    }

    /// The engine reports one event of `session`.
    fn report(host: &DesktopHost, session: &SessionId, seq: u64, event: TimelineEvent) {
        let event = LiveEvent { generation: GENERATION, seq: EventSeq::new(seq), event };
        assert_eq!(host.session_live_event(session.clone(), event), LiveOutcome::Applied);
    }

    /// The parts of the user's message as the engine stored it, and those of the answer to it.
    fn said(host: &DesktopHost, prompt: &PromptSubmissionSnapshot, answer: &str, seq: u64, files: &[(&str, &str)]) {
        let (session, user) = (prompt.session_id.clone().unwrap(), prompt.message_id.clone());
        let assistant = MessageId::new(answer).unwrap();
        let text = |text: &str| PartPayload::Text(TextPart { text: text.to_owned() });
        let mut parts = vec![(user.clone(), text(&prompt.text))];
        parts.extend(files.iter().map(|(mime, url)| {
            let (mime, url, filename) = ((*mime).to_owned(), (*url).to_owned(), Some("a".into()));
            let file = AttachmentPart { mime, url, filename, ..AttachmentPart::default() };
            (user.clone(), PartPayload::Attachment(file))
        }));
        parts.push((assistant.clone(), text("the answer")));
        let started = |message_id, role| TimelineEvent::MessageStarted { message_id, role, turn_id: None };
        report(host, &session, seq, TimelineEvent::ExecutionStarted { turn_id: None });
        report(host, &session, seq + 1, started(user, MessageRole::User));
        report(host, &session, seq + 2, started(assistant, MessageRole::Assistant));
        for (index, (message_id, part)) in parts.into_iter().enumerate() {
            let part_id = PartId::new(format!("{}:{index}", message_id.as_str())).unwrap();
            report(host, &session, seq + 3 + index as u64, TimelineEvent::PartUpserted { message_id, part_id, part });
        }
        report(host, &session, seq + 50, TimelineEvent::ExecutionIdle);
        host.flush_background();
    }

    /// The `turn` field of an upload.
    fn turn_of(body: &str) -> serde_json::Value {
        let json = body.split("name=\"turn\"\r\n\r\n").nth(1).unwrap().split("\r\n--").next().unwrap();
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_finished_turn_is_archived_once_with_its_files_and_later_when_the_website_did_not_take_it() {
        let answers = Arc::new(Mutex::new(VecDeque::from([200, 500])));
        let next = Arc::clone(&answers);
        let cloud = Cloud::start(move |line| match line {
            TURNS => (next.lock().unwrap().pop_front().unwrap_or(200), b"{}".to_vec()),
            KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
            _ => (404, Vec::new()),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, engine) = application("archived", connected);
        let window = host.open_window(Surface::Conversation).window();
        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        clock.advance_millis(1_000);

        let folder = Folder::new("archived-files");
        write(&folder.0.join("图 1.png"), PNG);
        let picture = crate::bindings::conversation::file_attachment(&folder.0.join("图 1.png"));
        let file = picture.url.clone();
        host.attach_to_draft(window, picture, None).unwrap();
        send(&host, window, "look").unwrap();
        let first = engine.0.lock().unwrap()[0].clone();
        let files = [
            ("image/png", file.as_str()),
            ("application/pdf", "data:application/pdf;base64,aGk="),
            // Kinds the website does not keep stay here.
            ("text/plain", "data:text/plain;base64,aGk="),
        ];
        said(&host, &first, "msg_z1", 1, &files);
        let archived = cloud.bodies(TURNS);
        assert_eq!(archived.len(), 1, "{archived:?}");
        let message = |id: &str, role: &str, text: &str| {
            serde_json::json!({
                "engine_message_id": id, "role": role, "text": text, "provider_id": "codepuppy", "model_id": "fable",
            })
        };
        let kept = |kind: &str, mime: &str, bytes: &[u8]| {
            serde_json::json!({
                "message_index": 0, "kind": kind, "mime": mime, "byte_size": bytes.len(), "filename": "a",
                "content_hash": Sha256Digest::hash_bytes(bytes).to_hex(),
            })
        };
        let expected = serde_json::json!({
            "engine_session_id": first.session_id.as_ref().unwrap().as_str(),
            "messages": [
                message(first.message_id.as_str(), "user", "look"), message("msg_z1", "assistant", "the answer"),
            ],
            "attachments": [kept("image", "image/png", PNG), kept("file", "application/pdf", b"hi")],
        });
        assert_eq!(turn_of(&archived[0]), expected);
        assert!(archived[0].contains("png-bytes-for-test"), "with the bytes of its files");
        assert!(cloud.asked().contains(&(TURNS.to_owned(), String::from("Bearer ArchiveTurn"))));

        // The website is down: the conversation goes on, and the next turn takes this one along.
        send(&host, window, "again").unwrap();
        let second = engine.0.lock().unwrap()[1].clone();
        said(&host, &second, "msg_z2", 100, &[]);
        assert_eq!((cloud.bodies(TURNS).len(), host.job_error(window)), (2, None));
        send(&host, window, "more").unwrap();
        let third = engine.0.lock().unwrap()[2].clone();
        said(&host, &third, "msg_z3", 200, &[]);
        let sent: Vec<_> =
            cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
        assert_eq!(sent, ["look", "again", "again", "more"], "each turn until it was taken, in order");
        let req_ids = cloud.header_values(TURNS, "X-Request-Id");
        let idem_keys = cloud.header_values(TURNS, "Idempotency-Key");
        assert_eq!(req_ids[1], req_ids[2], "unclear archive retry must reuse the SAME X-Request-Id");
        assert_eq!(idem_keys[1], idem_keys[2], "unclear archive retry must reuse the SAME Idempotency-Key");
    }

    /// One look of the host may hand over a message that waited and hear that the engine has it.
    #[test]
    fn a_turn_whose_prompt_the_engine_had_before_the_host_looked_again_is_archived() {
        let cloud = Cloud::start(|line| match line {
            KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
            _ => (200, b"{}".to_vec()),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, engine) = application("archived-at-once", connected);
        let window = host.open_window(Surface::Conversation).window();
        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        clock.advance_millis(1_000);

        host.conversation_action(window, ConversationAction::EditDraft("look".to_owned())).unwrap();
        host.conversation_action(window, ConversationAction::Send).unwrap();
        {
            let mut core = host.core.borrow_mut();
            let saved = core.kernel.lane(LaneName::Host).finish();
            assert!(core.absorb_jobs(saved));
            let ended = core.kernel.lane(LaneName::Prompt).finish();
            assert!(core.absorb_jobs(ended));
        }
        let prompt = engine.0.lock().unwrap()[0].clone();
        assert!(host.core.borrow().conversation.snapshot().is_admitted(&prompt.message_id));
        said(&host, &prompt, "msg_z1", 1, &[]);
        let kept: Vec<_> = cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0].clone()).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!((&kept[0]["text"], &kept[0]["model_id"]), (&"look".into(), &"fable".into()));
    }

    /// The lane has no place as the last turn of a chat ends. It goes to the archive at the next look, and once: no other
    /// turn may ever end after it.
    #[test]
    fn the_last_turn_of_a_chat_is_archived_once_the_lane_has_a_place() {
        let cloud = Cloud::start(|line| match line {
            KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
            _ => (200, b"{}".to_vec()),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, engine) = application("archived-late", connected);
        let window = host.open_window(Surface::Conversation).window();
        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        clock.advance_millis(1_000);
        send(&host, window, "look").unwrap();
        let prompt = engine.0.lock().unwrap()[0].clone();
        // What it has done takes its places until somebody takes it back, which nobody does before the turn has ended.
        drop(host.core.borrow_mut().fill_lane(LaneName::Cloud));
        said(&host, &prompt, "msg_z1", 1, &[]);
        assert_eq!(cloud.bodies(TURNS), Vec::<String>::new(), "there was no place");
        for look in ["the first", "the second"] {
            host.poll_background();
            host.flush_background();
            let kept: Vec<_> =
                cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
            assert_eq!(kept, ["look"], "{look} look");
        }
    }

    #[test]
    fn only_turns_of_this_account_that_were_sent_from_here_are_archived() {
        let cloud = Cloud::start(|line| match line {
            KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
            _ => (200, b"{}".to_vec()),
        });
        let clock = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
        let (host, engine) = application("not-archived", connected);
        let window = host.open_window(Surface::Conversation).window();
        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        clock.advance_millis(1_000);

        // What the session held before: read again when it is opened, and no news to the archive.
        let old = SessionId::new("ses_old").unwrap();
        let message = |id: &str, role| HistoryMessage {
            id: MessageId::new(id).unwrap(),
            role,
            turn_id: None,
            facts: MessageFacts::default(),
            parts: vec![HistoryPart {
                id: PartId::new(format!("{id}:0")).unwrap(),
                payload: PartPayload::Text(TextPart { text: String::from("old") }),
            }],
        };
        let history = HistorySnapshot {
            generation: GENERATION,
            seq: EventSeq::new(1),
            messages: vec![message("msg_1", MessageRole::User), message("msg_2", MessageRole::Assistant)],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        host.session_history(old, history).unwrap();
        host.flush_background();

        // A turn asked for under one account is not the next one's to keep.
        send(&host, window, "look").unwrap();
        let prompt = engine.0.lock().unwrap()[0].clone();
        let later = host.core.borrow().account.epoch().next();
        host.core.borrow().cloud.host.retain_consents(later);
        said(&host, &prompt, "msg_z1", 1, &[]);
        assert_eq!(cloud.bodies(TURNS), Vec::<String>::new());

        // Nor is one that is still on its way as the account changes.
        host.conversation_action(window, ConversationAction::EditDraft("again".to_owned())).unwrap();
        host.conversation_action(window, ConversationAction::Send).unwrap();
        let next = later.next();
        host.core.borrow_mut().account.set_unconnected(next);
        host.core.borrow().cloud.host.retain_consents(next);
        host.poll_background();
        let kept = host.core.borrow().cloud.host.held().sent.len();
        assert_eq!(kept, 0, "it is no prompt of the next account");
    }

    /// A gateway that always renews credentials on demand for testing I-46 budget limits.
    struct RenewingGateway(Arc<ManualClock>);

    impl codepuppy_account::AccountGateway for RenewingGateway {
        fn open_authorize(
            &self,
            _: codepuppy_account::Edition,
            _: &str,
            _: &str,
        ) -> Result<(), codepuppy_account::GatewayError> {
            Err(codepuppy_account::GatewayError::Unavailable)
        }

        fn exchange(
            &self,
            _: &codepuppy_account::PkceExchange,
        ) -> Result<SignInGrant, codepuppy_account::GatewayError> {
            Err(codepuppy_account::GatewayError::Unavailable)
        }

        fn refresh(
            &self,
            _: &Redacted<String>,
        ) -> Result<codepuppy_account::RenewalOutcome, codepuppy_account::GatewayError> {
            Ok(codepuppy_account::RenewalOutcome::Renewed {
                credentials: grant(self.0.now_utc()).credentials,
                discovery: None,
            })
        }
    }

    #[test]
    fn i46_automatic_vision_lost_answer_never_pays_twice() {
        const VISION: &str = "POST /v1/tools/vision";
        let effects = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&effects);
        let cloud = Cloud::start(move |line| {
            if line == VISION {
                let n = count.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Server executes & charges (effect 1), then answer is lost (500).
                    (500, Vec::new())
                } else {
                    (200, br#"{"text":"second paid reading","model":"qwen","fallback_used":false}"#.to_vec())
                }
            } else {
                (404, Vec::new())
            }
        });
        let (host, project) = (connected(&cloud), Folder::new("vision-i46"));
        let call_ctx = CloudCallContext {
            directory: project.0.to_str().unwrap().to_owned(),
            session_id: String::from("ses_1"),
            agent: String::from("codepuppy-auto-vision"),
            call_id: String::from("auto-vision:1:deadbeef00001111"),
            message_id: String::from("turn-1"),
        };
        let input = JsonDocument::from_json_text(
            r#"{"image":"QUJD","mime":"image/jpeg","model":"qwen","fallback_on_refusal":false}"#,
        )
        .unwrap();
        let req = CloudCallRequest { call: call_ctx, tool: CloudCallTool::CloudVision, input };

        let first = failure(host.0.call(host.1, &req).reply);
        assert_eq!((first.code.as_str(), first.retryable), ("outcome-unknown", Some(false)));

        // Next context preparation for the same picture & turn MUST NOT start a second paid POST.
        let second_reply = host.0.call(host.1, &req).reply;
        assert_eq!(
            (cloud.bodies(VISION).len(), effects.load(Ordering::SeqCst)),
            (1, 1),
            "lost automatic vision answer must never pay twice"
        );
        let second = failure(second_reply);
        assert_eq!((second.code.as_str(), second.retryable), ("outcome-unknown", Some(false)));
    }

    #[test]
    fn i46_dispatch_has_one_budget_and_renewal_never_grants_extra_attempts() {
        let step = Arc::new(AtomicUsize::new(0));
        let effects = Arc::new(AtomicUsize::new(0));
        let step_c = Arc::clone(&step);
        let effects_c = Arc::clone(&effects);
        let cloud = Cloud::start(move |line| {
            if line != DISPATCH {
                return (404, Vec::new());
            }
            // Alternate definite 401 (0 effect) and 500/lost answer (1 effect).
            if step_c.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                (401, Vec::new())
            } else {
                effects_c.fetch_add(1, Ordering::SeqCst);
                (500, Vec::new())
            }
        });
        let clock = clock();
        let files = Arc::new(Files::default());
        let account = signed_in(clock.now_utc());
        let epoch = account.current_epoch();
        let uploads = Arc::new(UploadShelf::default());
        let transport = PlatformCloudTransport::new(
            Arc::new(cloud.clone()),
            Arc::new(At(BASE)),
            Arc::new(PerRoute(cloud.clone())),
            CloudRouteTable::desktop_baseline(),
            uploads.clone(),
        );
        let host = CloudHost {
            storage: files,
            transport: Some(Arc::new(Connection { transport, cloud: cloud.clone() })),
            limits: codepuppy_cloud::CheckedLimits::locked(),
            uploads,
            account: Some((account, Arc::new(RenewingGateway(Arc::clone(&clock))))),
            ids: Arc::new(SequentialIdMint::default()),
            clock,
            file_store: crate::composition::test_system_disk(record_file()).store,
            calls: CallsUnderWay::default(),
            held: Mutex::default(),
        };
        host.restored(host.restore(epoch)());
        let connected = (host, epoch);
        let project = Folder::new("budget-i46");
        let input = r#"{"kind":"code-review"}"#;

        let first = failure(called(&connected, &project.0, CloudCallTool::CloudDispatch, input));
        assert_eq!(first.code, "outcome-unknown");
        let first_posts = cloud.bodies(DISPATCH).len();
        assert!(
            first_posts <= 3,
            "ONE budget across the whole dispatch chain (including 401 renewal); got {first_posts} POSTs"
        );

        // Explicit user re-entry after budget exhausted sends at most 1 single same-key attempt, not another loop of 3.
        called(&connected, &project.0, CloudCallTool::CloudDispatch, input);
        let total_posts = cloud.bodies(DISPATCH).len();
        let keys: BTreeSet<_> = cloud.bodies(DISPATCH).iter().map(|body| key_of(body)).collect();
        assert_eq!((total_posts, keys.len()), (first_posts + 1, 1), "re-entry sends 1 same-key attempt, not 3");

        // AccountLine::send itself sends strictly ONCE and never loops or retries.
        let desk = connected.0.desk(connected.1).unwrap();
        let planner = CloudRequestPlanner::new(&desk.limits, &desk.consents);
        let req = planner
            .plan_tool_call(
                connected.1,
                RequestId::new("req_direct_once").unwrap(),
                &CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"direct"}"#.to_vec()),
            )
            .unwrap();
        let before = cloud.bodies(DISPATCH).len();
        let _ = CloudTransportPort::send(&desk.line, &req);
        assert_eq!(cloud.bodies(DISPATCH).len() - before, 1, "AccountLine::send must send once and count nothing");
    }

    #[test]
    fn i46_paid_image_account_change_during_download_freezes_write() {
        let project = Folder::new("image-switch-i46");
        let answer = generated(&png_digest());
        let switched: Arc<Mutex<Option<Arc<AccountService>>>> = Arc::new(Mutex::new(None));
        let switched_c = Arc::clone(&switched);
        let cloud = Cloud::start(move |line| {
            if line == GENERATE {
                (200, answer.clone())
            } else {
                // Account signs out / changes while the already-paid artifact is being downloaded.
                if let Some(acct) = switched_c.lock().unwrap().as_ref() {
                    let _ = acct.sign_out();
                }
                (200, PNG.to_vec())
            }
        });
        let connected = connected(&cloud);
        *switched.lock().unwrap() = connected.0.account.as_ref().map(|(service, _)| Arc::clone(service));
        let input = r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#;
        let raw_reply = called(&connected, &project.0, CloudCallTool::CloudImageGenerate, input);
        assert_eq!(
            project.files(),
            Vec::<String>::new(),
            "old account's image must not be written after account switch"
        );
        let reply = failure(raw_reply);
        assert_eq!(
            (reply.code.as_str(), reply.certainty),
            ("account-changed", Some(CloudCallCertainty::ChargedUnsaved))
        );
        assert!(
            reply.message.contains(ARTIFACT) && reply.message.contains("not saved here"),
            "paid image switched during download must report paid + artifact id + not saved here; got: {}",
            reply.message
        );
    }

    #[test]
    fn i46_unreadable_2xx_billable_body_reports_ran_result_lost() {
        const SEARCH: &str = "POST /v1/tools/web_search";
        let effects = Arc::new(AtomicUsize::new(0));
        let effects_c = Arc::clone(&effects);
        let cloud = Cloud::start(move |line| {
            if line == SEARCH {
                effects_c.fetch_add(1, Ordering::SeqCst);
                // 200 OK (billed!) but unreadable body.
                (200, b"<<<not json>>>".to_vec())
            } else {
                (404, Vec::new())
            }
        });
        let (connected, project) = (connected(&cloud), Folder::new("unreadable-2xx-i46"));
        let reply = failure(called(&connected, &project.0, CloudCallTool::CloudWebSearch, r#"{"query":"test"}"#));
        assert_eq!((cloud.bodies(SEARCH).len(), effects.load(Ordering::SeqCst)), (1, 1));
        assert_eq!((reply.certainty, reply.retryable), (Some(CloudCallCertainty::RanResultLost), Some(false)));
        assert!(reply.request_id.is_some(), "must preserve request_id on paid 2xx unreadable body");
        assert!(
            reply.message.contains("charged") || reply.message.contains("lost"),
            "2xx unreadable billable body must report done/paid result lost, not contract mismatch: {}",
            reply.message
        );
        // The same tool call again is told the same, and pays for no second search.
        let again = failure(called(&connected, &project.0, CloudCallTool::CloudWebSearch, r#"{"query":"test"}"#));
        assert_eq!((again.certainty, again.request_id), (reply.certainty, reply.request_id));
        assert_eq!((cloud.bodies(SEARCH).len(), effects.load(Ordering::SeqCst)), (1, 1));
    }

    #[test]
    fn i46_concurrent_vision_same_picture_across_turns_shares_one_reading() {
        const VISION: &str = "POST /v1/tools/vision";
        let arrived = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let effects = Arc::new(AtomicUsize::new(0));
        let arrived_c = Arc::clone(&arrived);
        let release_c = Arc::clone(&release);
        let effects_c = Arc::clone(&effects);
        let cloud = Cloud::start(move |line| {
            if line == VISION {
                let n = effects_c.fetch_add(1, Ordering::SeqCst);
                {
                    let (lock, cv) = &*arrived_c;
                    let mut count = lock.lock().unwrap();
                    *count += 1;
                    cv.notify_all();
                }
                if n == 0 {
                    let (lock, cv) = &*release_c;
                    let mut go = lock.lock().unwrap();
                    while !*go {
                        go = cv.wait(go).unwrap();
                    }
                }
                (200, br#"{"text":"shared reading","model":"qwen","fallback_used":false}"#.to_vec())
            } else {
                (404, Vec::new())
            }
        });
        let (host, epoch) = connected(&cloud);
        let host = Arc::new(host);
        let project = Folder::new("vision-concurrent-i46");
        let input = JsonDocument::from_json_text(
            r#"{"image":"QUJD","mime":"image/jpeg","model":"qwen","fallback_on_refusal":false}"#,
        )
        .unwrap();
        let make_req = |turn: usize| CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_shared"),
                agent: String::from("codepuppy-auto-vision"),
                call_id: format!("auto-vision:{turn}:deadbeef00001111"),
                message_id: format!("turn-{turn}"),
            },
            tool: CloudCallTool::CloudVision,
            input: input.clone(),
        };

        let h1 = Arc::clone(&host);
        let req1 = make_req(1);
        let t1 = std::thread::spawn(move || h1.call(epoch, &req1).reply);

        // Wait until Turn 1 is definitely in flight inside the server.
        {
            let (lock, cv) = &*arrived;
            let mut count = lock.lock().unwrap();
            while *count == 0 {
                count = cv.wait(count).unwrap();
            }
        }

        // Launch Turn 2 for the SAME picture while Turn 1 is in flight.
        let h2 = Arc::clone(&host);
        let req2 = make_req(2);
        let t2 = std::thread::spawn(move || h2.call(epoch, &req2).reply);

        // Give Turn 2 a brief moment to either join Turn 1 or erroneously hit the server, then release Turn 1.
        std::thread::sleep(Duration::from_millis(60));
        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let r1 = t1.join().unwrap();
        let r2 = t2.join().unwrap();
        assert!(matches!(r1, CloudCallReply::Succeeded { .. }), "turn 1: {r1:?}");
        assert!(matches!(r2, CloudCallReply::Succeeded { .. }), "turn 2: {r2:?}");
        assert_eq!(
            (cloud.bodies(VISION).len(), effects.load(Ordering::SeqCst)),
            (1, 1),
            "concurrent same picture across two turns must share ONE host reading"
        );

        // If the one shared in-flight reading loses its answer (500), BOTH Turn 1 and Turn 2 point to
        // that one run so subsequent calls for either turn make 0 extra POSTs!
        let arrived2 = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let release2 = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let effects2 = Arc::new(AtomicUsize::new(0));
        let arrived2_c = Arc::clone(&arrived2);
        let release2_c = Arc::clone(&release2);
        let effects2_c = Arc::clone(&effects2);
        let cloud2 = Cloud::start(move |line| {
            if line == VISION {
                let n = effects2_c.fetch_add(1, Ordering::SeqCst);
                {
                    let (lock, cv) = &*arrived2_c;
                    *lock.lock().unwrap() += 1;
                    cv.notify_all();
                }
                if n == 0 {
                    let (lock, cv) = &*release2_c;
                    let mut go = lock.lock().unwrap();
                    while !*go {
                        go = cv.wait(go).unwrap();
                    }
                    (500, Vec::new())
                } else {
                    (200, br#"{"text":"unexpected second","model":"qwen","fallback_used":false}"#.to_vec())
                }
            } else {
                (404, Vec::new())
            }
        });
        let (host2, epoch2) = connected(&cloud2);
        let host2 = Arc::new(host2);
        let req_a = make_req(1);
        let req_b = make_req(2);
        let h_a = Arc::clone(&host2);
        let req_a_c = req_a.clone();
        let ta = std::thread::spawn(move || h_a.call(epoch2, &req_a_c).reply);
        {
            let (lock, cv) = &*arrived2;
            let mut count = lock.lock().unwrap();
            while *count == 0 {
                count = cv.wait(count).unwrap();
            }
        }
        let h_b = Arc::clone(&host2);
        let req_b_c = req_b.clone();
        let tb = std::thread::spawn(move || h_b.call(epoch2, &req_b_c).reply);
        std::thread::sleep(Duration::from_millis(60));
        {
            let (lock, cv) = &*release2;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let fa = failure(ta.join().unwrap());
        let fb = failure(tb.join().unwrap());
        assert_eq!((fa.code.as_str(), fb.code.as_str()), ("outcome-unknown", "outcome-unknown"));
        assert_eq!(fa.request_id, fb.request_id, "both turns point to the SAME reading's request_id");
        // Re-asking either Turn 1 or Turn 2 makes 0 extra POSTs!
        let _ = failure(host2.call(epoch2, &req_a).reply);
        let _ = failure(host2.call(epoch2, &req_b).reply);
        assert_eq!(
            (cloud2.bodies(VISION).len(), effects2.load(Ordering::SeqCst)),
            (1, 1),
            "both turns point to the lost shared reading and never pay a second time"
        );
    }

    #[test]
    fn i46_cancel_during_dispatch_wait_stops_immediately_without_second_post() {
        let arrived = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let effects = Arc::new(AtomicUsize::new(0));
        let arrived_c = Arc::clone(&arrived);
        let effects_c = Arc::clone(&effects);
        let cloud = Cloud::start(move |line| {
            if line == DISPATCH {
                effects_c.fetch_add(1, Ordering::SeqCst);
                let (lock, cv) = &*arrived_c;
                *lock.lock().unwrap() += 1;
                cv.notify_all();
                // Attempt 1 loses answer -> domain enters 250ms retry pause before attempt 2.
                (500, Vec::new())
            } else {
                (404, Vec::new())
            }
        });
        let (host, epoch) = connected(&cloud);
        let host = Arc::new(host);
        let project = Folder::new("cancel-dispatch-wait-i46");
        let call_ctx = CloudCallContext {
            directory: project.0.to_str().unwrap().to_owned(),
            session_id: String::from("ses_cancel"),
            agent: String::from("build"),
            call_id: String::from("call_cancel_1"),
            message_id: String::from("msg_cancel_1"),
        };
        let req = CloudCallRequest {
            call: call_ctx.clone(),
            tool: CloudCallTool::CloudDispatch,
            input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
        };

        let started = std::time::Instant::now();
        let h1 = Arc::clone(&host);
        let handle = std::thread::spawn(move || h1.call_for(FRAME, epoch, &req).reply);

        // Wait until attempt 1 has arrived at the server and entered the 250ms wait.
        {
            let (lock, cv) = &*arrived;
            let guard = lock.lock().unwrap();
            let (count, _) = cv.wait_timeout_while(guard, COMES_WITHIN, |c| *c == 0).unwrap();
            assert!(*count > 0, "server never received attempt 1");
        }
        std::thread::sleep(Duration::from_millis(20));
        let cancel_at = std::time::Instant::now();
        host.calls().stop(FRAME);

        let reply = failure(handle.join().unwrap());
        let after_cancel = cancel_at.elapsed();
        assert_eq!(
            (cloud.bodies(DISPATCH).len(), effects.load(Ordering::SeqCst)),
            (1, 1),
            "cancelling during dispatch wait must send zero further POSTs (elapsed={:?})",
            started.elapsed()
        );
        assert!(
            after_cancel < Duration::from_millis(150),
            "cancelling must end the 250ms wait at once, took {after_cancel:?}"
        );
        assert_eq!(
            (reply.code.as_str(), reply.certainty),
            ("outcome-unknown", Some(CloudCallCertainty::OutcomeUnknown))
        );
        assert_eq!(host.read().unwrap().runs().len(), 1, "original unconfirmed run stays in ledger");
    }

    #[test]
    fn i46_archive_three_cases_and_per_chat_isolation() {
        // Case (b) Unclear (500) on Chat A must NOT block Chat B; nothing waiting in Chat A is dropped;
        // when Chat A retries on recovery, it resends with the SAME X-Request-Id & Idempotency-Key so a
        // server deduplicating by (engine_session_id, engine_message_id) records 1 effect, not 2.
        let step = Arc::new(AtomicUsize::new(0));
        let step_c = Arc::clone(&step);
        let cloud = Cloud::start_exchange(move |line| match line {
            TURNS => match step_c.fetch_add(1, Ordering::SeqCst) {
                // 0: Chat A turn 1 -> 500 (unclear)
                0 => Ok((500, Vec::new(), Vec::new())),
                // 1: Chat A turn 1 retry (still failing) -> Unreachable (case (a) certainly not arrived)
                1 => Err(TransportFailure::Unreachable),
                // 2+: Chat B turn 1, then Chat A turn 1 recovery, then Chat A turn 2 -> 200
                _ => Ok((200, Vec::new(), b"{}".to_vec())),
            },
            KEYWORDS => Ok((200, Vec::new(), br#"{"keywords":[]}"#.to_vec())),
            _ => Ok((404, Vec::new(), Vec::new())),
        });
        let clock1 = clock();
        let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock1));
        let (host, engine) = application("archive-per-chat-i46", connected);
        let chat_a = host.open_window(Surface::Conversation).window();
        let chat_b = host.open_window(Surface::Conversation).window();
        host.core.borrow_mut().follow_account_cloud().unwrap();
        host.flush_background();
        clock1.advance_millis(1_000);

        // Chat A turn 1 -> 500 (unclear).
        send(&host, chat_a, "chat-a-1").unwrap();
        let a1 = engine.0.lock().unwrap()[0].clone();
        said(&host, &a1, "msg_a1", 1, &[]);
        assert_eq!(cloud.bodies(TURNS).len(), 1);

        // Chat B turn 1 completes while Chat A turn 1 is still failing (Unreachable on pass 2):
        // Chat B MUST be archived in this very pass, NOT blocked behind Chat A!
        send(&host, chat_b, "chat-b-1").unwrap();
        let b1 = engine.0.lock().unwrap()[1].clone();
        assert_ne!(a1.session_id, b1.session_id, "two windows must be two distinct chats");
        said(&host, &b1, "msg_b1", 10, &[]);
        let texts: Vec<_> =
            cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
        assert!(
            texts.contains(&serde_json::json!("chat-b-1")),
            "Chat A failing must not block Chat B from archiving; got sent={texts:?}"
        );

        // Chat A turn 2 finishes after recovery: Chat A turn 1 is NOT dropped, resends with SAME X-Request-Id
        // and Idempotency-Key, and Chat A turn 2 follows in order!
        send(&host, chat_a, "chat-a-2").unwrap();
        let a2 = engine.0.lock().unwrap()[2].clone();
        said(&host, &a2, "msg_a2", 100, &[]);
        let texts: Vec<_> =
            cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
        assert_eq!(
            texts,
            ["chat-a-1", "chat-a-1", "chat-b-1", "chat-a-1", "chat-a-2"],
            "Chat B goes on while Chat A waits; Chat A retries its queued turn then turn 2"
        );
        let req_ids = cloud.header_values(TURNS, "X-Request-Id");
        let idem_keys = cloud.header_values(TURNS, "Idempotency-Key");
        assert_eq!((&req_ids[0], &req_ids[1], &req_ids[3]), (&req_ids[0], &req_ids[0], &req_ids[0]));
        assert_eq!((&idem_keys[0], &idem_keys[1], &idem_keys[3]), (&idem_keys[0], &idem_keys[0], &idem_keys[0]));

        // Case (c) Refused (400) on Chat A: done immediately, next turn proceeds.
        let step2 = Arc::new(AtomicUsize::new(0));
        let step2_c = Arc::clone(&step2);
        let cloud_refused = Cloud::start(move |line| match line {
            TURNS => {
                if step2_c.fetch_add(1, Ordering::SeqCst) == 0 {
                    (400, Vec::new())
                } else {
                    (200, b"{}".to_vec())
                }
            }
            KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
            _ => (404, Vec::new()),
        });
        let clock2 = clock();
        let connected2 = connected_with(&cloud_refused, Arc::new(Files::default()), Arc::clone(&clock2));
        let (host2, engine2) = application("archive-refused-i46", connected2);
        let w = host2.open_window(Surface::Conversation).window();
        host2.core.borrow_mut().follow_account_cloud().unwrap();
        host2.flush_background();
        clock2.advance_millis(1_000);
        send(&host2, w, "bad-turn").unwrap();
        let bad = engine2.0.lock().unwrap()[0].clone();
        said(&host2, &bad, "msg_bad", 1, &[]);
        send(&host2, w, "good-turn").unwrap();
        let good = engine2.0.lock().unwrap()[1].clone();
        said(&host2, &good, "msg_good", 100, &[]);
        let sent2: Vec<_> =
            cloud_refused.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
        assert_eq!(sent2, ["bad-turn", "good-turn"], "400 refused is done immediately and never resent");
    }

    #[test]
    fn i46_archive_lost_answer_never_sends_new_request_and_honors_retry_after() {
        // Part A: lost answer (500) with attachments -> next pass resends with the SAME X-Request-Id &
        // Idempotency-Key (never a new request id), and a server deduplicating by key records 1 effect
        // for turn 1 before archiving turn 2.
        {
            let attempts = Arc::new(AtomicUsize::new(0));
            let attempts_c = Arc::clone(&attempts);
            let cloud = Cloud::start(move |line| match line {
                TURNS => {
                    if attempts_c.fetch_add(1, Ordering::SeqCst) == 0 {
                        (500, Vec::new())
                    } else {
                        (200, b"{}".to_vec())
                    }
                }
                KEYWORDS => (200, br#"{"keywords":[]}"#.to_vec()),
                _ => (404, Vec::new()),
            });
            let clock = clock();
            let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
            let (host, engine) = application("archive-lost-i46", connected);
            let window = host.open_window(Surface::Conversation).window();
            host.core.borrow_mut().follow_account_cloud().unwrap();
            host.flush_background();
            clock.advance_millis(1_000);

            send(&host, window, "with-file").unwrap();
            let first = engine.0.lock().unwrap()[0].clone();
            said(&host, &first, "msg_a1", 1, &[("application/pdf", "data:application/pdf;base64,aGk=")]);
            assert_eq!(cloud.bodies(TURNS).len(), 1);

            // Recovery pass: resends turn 1 under the SAME X-Request-Id & Idempotency-Key, then archives turn 2.
            send(&host, window, "second").unwrap();
            let second = engine.0.lock().unwrap()[1].clone();
            said(&host, &second, "msg_a2", 100, &[]);
            let req_ids = cloud.header_values(TURNS, "X-Request-Id");
            let idem_keys = cloud.header_values(TURNS, "Idempotency-Key");
            assert_eq!(req_ids.len(), 3, "turn1(500), turn1(200 same-key), turn2(200): {req_ids:?}");
            assert_eq!(req_ids[0], req_ids[1], "lost archive answer must reuse original X-Request-Id");
            assert_eq!(idem_keys[0], idem_keys[1], "lost archive answer must reuse original Idempotency-Key");
            assert_ne!(req_ids[1], req_ids[2], "distinct turn 2 gets its own X-Request-Id");
            let sent: Vec<_> =
                cloud.bodies(TURNS).iter().map(|body| turn_of(body)["messages"][0]["text"].clone()).collect();
            assert_eq!(sent, ["with-file", "with-file", "second"]);
        }

        // Part B: 429 with Retry-After: 30 -> next turn 1s later skips sending; after 30s resends with SAME request_id.
        {
            let attempts = Arc::new(AtomicUsize::new(0));
            let attempts_c = Arc::clone(&attempts);
            let cloud = Cloud::start_with_headers(move |line| match line {
                TURNS => {
                    if attempts_c.fetch_add(1, Ordering::SeqCst) == 0 {
                        (429, vec![(String::from("Retry-After"), String::from("30"))], b"{}".to_vec())
                    } else {
                        (200, Vec::new(), b"{}".to_vec())
                    }
                }
                KEYWORDS => (200, Vec::new(), br#"{"keywords":[]}"#.to_vec()),
                _ => (404, Vec::new(), Vec::new()),
            });
            let clock = clock();
            let connected = connected_with(&cloud, Arc::new(Files::default()), Arc::clone(&clock));
            let (host, engine) = application("archive-429-i46", connected);
            let window = host.open_window(Surface::Conversation).window();
            host.core.borrow_mut().follow_account_cloud().unwrap();
            host.flush_background();
            clock.advance_millis(1_000);

            send(&host, window, "rate-limited").unwrap();
            let first = engine.0.lock().unwrap()[0].clone();
            said(&host, &first, "msg_r1", 1, &[]);
            assert_eq!(cloud.bodies(TURNS).len(), 1);

            // 1s later (< 30s Retry-After): next turn completes -> MUST wait, 0 extra requests!
            clock.advance_millis(1_000);
            send(&host, window, "too-soon").unwrap();
            let second = engine.0.lock().unwrap()[1].clone();
            said(&host, &second, "msg_r2", 100, &[]);
            assert_eq!(cloud.bodies(TURNS).len(), 1, "must honor 30s Retry-After wait");

            // After 30s elapsed: next turn triggers retry -> resends first turn with SAME X-Request-Id, then sends rest!
            clock.advance_millis(30_000);
            send(&host, window, "after-wait").unwrap();
            let third = engine.0.lock().unwrap()[2].clone();
            said(&host, &third, "msg_r3", 200, &[]);
            let req_ids = cloud.header_values(TURNS, "X-Request-Id");
            assert_eq!(req_ids.len(), 4, "first(429), first(200), second(200), third(200): {req_ids:?}");
            assert_eq!(req_ids[0], req_ids[1], "429 retry must reuse original X-Request-Id");
        }
    }

    #[test]
    fn i46_mismatched_reply_is_never_not_run() {
        let reply = failure(mismatched());
        assert_ne!(
            reply.certainty,
            Some(CloudCallCertainty::NotRun),
            "an answer that does not match its contract must never be reported as NotRun"
        );
        assert_eq!(reply.certainty, Some(CloudCallCertainty::OutcomeUnknown));
    }

    #[test]
    fn i46_engine_double_gone_stops_waiting_dispatch_within_a_second() {
        for let_go in [false, true] {
            let arrived = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
            let effects = Arc::new(AtomicUsize::new(0));
            let arrived_c = Arc::clone(&arrived);
            let effects_c = Arc::clone(&effects);
            let cloud = Cloud::start(move |line| {
                if line == DISPATCH {
                    effects_c.fetch_add(1, Ordering::SeqCst);
                    let (lock, cv) = &*arrived_c;
                    *lock.lock().unwrap() += 1;
                    cv.notify_all();
                    (500, Vec::new())
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) =
                application(if let_go { "engine-let-go-i46" } else { "engine-broke-i46" }, (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("engine-gone-i46");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_gone"),
                    agent: String::from("build"),
                    call_id: String::from("call_gone_1"),
                    message_id: String::from("msg_gone_1"),
                },
                tool: CloudCallTool::CloudDispatch,
                input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
            };

            let a1 = answers.clone();
            let e1 = engine.clone();
            let handle = std::thread::spawn(move || {
                match a1.answer_request(&e1, 77, &codepuppy_engine::SidecarInbound::CloudCall(req)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected reply: {other:?}"),
                }
            });

            {
                let (lock, cv) = &*arrived;
                let guard = lock.lock().unwrap();
                let (count, _) = cv.wait_timeout_while(guard, COMES_WITHIN, |c| *c == 0).unwrap();
                assert!(*count > 0, "server never received attempt 1");
            }
            std::thread::sleep(Duration::from_millis(20));
            let stopped_at = std::time::Instant::now();
            if let_go {
                answers.engine_let_go(GENERATION);
            } else {
                answers.engine_broke(GENERATION, codepuppy_extensions::supervisor::TripReason::SidecarUnexpectedExit);
            }

            let reply = failure(handle.join().unwrap());
            let elapsed = stopped_at.elapsed();
            assert_eq!(
                (cloud.bodies(DISPATCH).len(), effects.load(Ordering::SeqCst)),
                (1, 1),
                "engine end (let_go={let_go}) must stop waiting dispatch at 1 POST"
            );
            assert!(elapsed < Duration::from_secs(1), "must wake within a second, took {elapsed:?}");
            assert_eq!(reply.certainty, Some(CloudCallCertainty::OutcomeUnknown));
            assert_ne!(reply.certainty, Some(CloudCallCertainty::NotRun));
            assert_eq!(host.cloud_snapshot().unwrap().pending.len(), 1, "already-sent call stays in ledger");
        }
    }

    /// The frame was read, then the engine took it back and ended, and only then the thread that answers it came to run.
    #[test]
    fn a_call_taken_back_before_anybody_began_to_answer_it_is_never_sent() {
        for (is_taken_back, is_let_go) in [(true, false), (false, true), (true, true)] {
            let cloud = Cloud::start(|_| (202, br#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#.to_vec()));
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("taken-back", (cloud_host, epoch));
            let (answers, project) = (host.sidecar_answers(), Folder::new("taken-back"));
            let id = || String::from("id");
            let directory = project.0.to_str().unwrap().to_owned();
            let call = CloudCallContext { directory, session_id: id(), agent: id(), call_id: id(), message_id: id() };
            let input = JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap();
            let request = CloudCallRequest { call, tool: CloudCallTool::CloudDispatch, input };
            let (admitted, under_way) = (answers.admit().unwrap(), answers.accept_cloud_call(GENERATION, 77, epoch));
            if is_taken_back {
                answers.cancel_cloud_call(GENERATION, 77);
            }
            if is_let_go {
                answers.engine_let_go(GENERATION);
            }
            let (_, paid) = std::thread::scope(|scope| {
                scope.spawn(|| answers.answer_cloud_call(&admitted, &under_way, &request)).join().unwrap()
            });
            assert_eq!((cloud.bodies(DISPATCH).len(), paid), (0, None));
            assert_eq!(host.cloud_snapshot().unwrap().pending, [], "nothing is on record of what was never sent");
        }
    }

    #[test]
    fn i46_engine_double_cancel_frame_stops_waiting_dispatch_by_frame_id_only() {
        // Part A: `CloudCallCancelled { request: 10 }` stops waiting dispatch at 1 POST within 1s,
        // keeping the run in the ledger as OutcomeUnknown (never NotRun).
        {
            let arrived = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
            let effects = Arc::new(AtomicUsize::new(0));
            let arrived_c = Arc::clone(&arrived);
            let effects_c = Arc::clone(&effects);
            let cloud = Cloud::start(move |line| {
                if line == DISPATCH {
                    effects_c.fetch_add(1, Ordering::SeqCst);
                    let (lock, cv) = &*arrived_c;
                    *lock.lock().unwrap() += 1;
                    cv.notify_all();
                    (500, Vec::new())
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("frame-cancel-i46", (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("frame-cancel-i46");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_fc"),
                    agent: String::from("build"),
                    call_id: String::from("call_fc_1"),
                    message_id: String::from("msg_fc_1"),
                },
                tool: CloudCallTool::CloudDispatch,
                input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
            };
            let a1 = answers.clone();
            let e1 = engine.clone();
            let h1 = std::thread::spawn(move || {
                match a1.answer_request(&e1, 10, &codepuppy_engine::SidecarInbound::CloudCall(req)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected reply: {other:?}"),
                }
            });
            {
                let (lock, cv) = &*arrived;
                let guard = lock.lock().unwrap();
                let (count, _) = cv.wait_timeout_while(guard, COMES_WITHIN, |c| *c == 0).unwrap();
                assert!(*count > 0, "server never received attempt 1");
            }
            std::thread::sleep(Duration::from_millis(20));
            let stopped_at = std::time::Instant::now();
            assert_eq!(
                answers.answer_request(
                    &engine,
                    10,
                    &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 10 }
                ),
                None
            );
            let reply = failure(h1.join().unwrap());
            assert!(stopped_at.elapsed() < Duration::from_secs(1));
            assert_eq!((cloud.bodies(DISPATCH).len(), effects.load(Ordering::SeqCst)), (1, 1));
            assert_eq!(reply.certainty, Some(CloudCallCertainty::OutcomeUnknown));
            assert_eq!(host.cloud_snapshot().unwrap().pending.len(), 1);
        }

        // Part B (Order 4 item 1): Two frames (11 & 12) of the SAME operation (identical account,
        // session, message, call, input) are two waiters on ONE operation: ONE idempotency key on
        // the wire, ONE budget; stopping frame 11 wakes frame 11 within 1s while frame 12 finishes.
        {
            let arrived = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
            let arrived_c = Arc::clone(&arrived);
            let wire_attempts = Arc::new(AtomicUsize::new(0));
            let wire_c = Arc::clone(&wire_attempts);
            let executed = Arc::new(AtomicUsize::new(0));
            let executed_c = Arc::clone(&executed);
            let cloud = Cloud::start(move |line| {
                if line == DISPATCH {
                    let n = wire_c.fetch_add(1, Ordering::SeqCst) + 1;
                    let (lock, cv) = &*arrived_c;
                    *lock.lock().unwrap() = n;
                    cv.notify_all();
                    if n == 1 {
                        (500, Vec::new())
                    } else {
                        executed_c.fetch_add(1, Ordering::SeqCst);
                        (202, br#"{"schema_version":1,"job_id":"job_frame12","status":"queued"}"#.to_vec())
                    }
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("frame-cancel-pair-i46", (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("frame-cancel-pair-i46");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_pair"),
                    agent: String::from("build"),
                    call_id: String::from("same_call_id"),
                    message_id: String::from("same_msg_id"),
                },
                tool: CloudCallTool::CloudDispatch,
                input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
            };
            let (a1, e1, r1) = (answers.clone(), engine.clone(), req.clone());
            let (a2, e2, r2) = (answers.clone(), engine.clone(), req);
            let h1 = std::thread::spawn(move || {
                match a1.answer_request(&e1, 11, &codepuppy_engine::SidecarInbound::CloudCall(r1)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected reply: {other:?}"),
                }
            });
            {
                let (lock, cv) = &*arrived;
                let guard = lock.lock().unwrap();
                let (count, _) = cv.wait_timeout_while(guard, COMES_WITHIN, |c| *c < 1).unwrap();
                assert!(*count >= 1, "first attempt never arrived");
            }
            let h2 = std::thread::spawn(move || {
                match a2.answer_request(&e2, 12, &codepuppy_engine::SidecarInbound::CloudCall(r2)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected reply: {other:?}"),
                }
            });
            std::thread::sleep(Duration::from_millis(30));
            let cancel_at = std::time::Instant::now();
            answers.answer_request(&engine, 11, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 11 });
            let r1_reply = failure(h1.join().unwrap());
            assert!(cancel_at.elapsed() < Duration::from_secs(1), "stopped frame 11 must wake within 1s");
            assert_eq!(r1_reply.certainty, Some(CloudCallCertainty::OutcomeUnknown));
            match h2.join().unwrap() {
                CloudCallReply::Succeeded { output, .. } => {
                    assert!(output.to_json_text().contains("job_frame12"), "frame 12 must finish: {output:?}");
                }
                other => panic!("cancelling frame 11 must not stop waiting frame 12: {other:?}"),
            }
            let keys: std::collections::BTreeSet<_> = cloud.bodies(DISPATCH).iter().map(|body| key_of(body)).collect();
            assert_eq!(
                keys.len(),
                1,
                "two frames of the same operation must share ONE idempotency key on the wire: {:?}",
                cloud.bodies(DISPATCH)
            );
            assert_eq!(
                (cloud.bodies(DISPATCH).len(), executed.load(Ordering::SeqCst)),
                (2, 1),
                "1 lost POST + 1 same-key retry POST = 2 wire attempts, 1 executed job"
            );
        }
    }

    #[test]
    fn i46_engine_double_stop_one_of_two_shared_vision_keeps_other_running() {
        const VISION_PATH: &str = "POST /v1/tools/vision";
        let vision_body = || {
            JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap()
        };

        // Case 1: Follower (frame 21) stops while leader (frame 20) is waiting on the cloud ->
        // follower wakes within 1s as OutcomeUnknown (never NotRun), leader completes Succeeded, 1 request / 1 effect.
        {
            let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
            let gate_c = Arc::clone(&gate);
            let effects = Arc::new(AtomicUsize::new(0));
            let effects_c = Arc::clone(&effects);
            let cloud = Cloud::start(move |line| {
                if line == VISION_PATH {
                    effects_c.fetch_add(1, Ordering::SeqCst);
                    let (lock, cv) = &*gate_c;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "gate never released");
                    (200, br#"{"text":"shared cat","model":"qwen","fallback_used":false}"#.to_vec())
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("shared-vision-stop-follower-i46", (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("shared-vision-stop-follower");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req_of = |turn: &str| CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_sv"),
                    agent: String::from("build"),
                    call_id: format!("call_{turn}"),
                    message_id: format!("msg_{turn}"),
                },
                tool: CloudCallTool::CloudVision,
                input: vision_body(),
            };
            let (a1, e1, r1) = (answers.clone(), engine.clone(), req_of("turn1"));
            let h1 = std::thread::spawn(move || {
                match a1.answer_request(&e1, 20, &codepuppy_engine::SidecarInbound::CloudCall(r1)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected leader reply: {other:?}"),
                }
            });
            {
                let (lock, cv) = &*gate;
                let st = lock.lock().unwrap();
                let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
                assert!(st.0, "leader never hit server");
            }
            let (a2, e2, r2) = (answers.clone(), engine.clone(), req_of("turn2"));
            let h2 = std::thread::spawn(move || {
                match a2.answer_request(&e2, 21, &codepuppy_engine::SidecarInbound::CloudCall(r2)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected follower reply: {other:?}"),
                }
            });
            std::thread::sleep(Duration::from_millis(30));
            let stopped_at = std::time::Instant::now();
            answers.answer_request(&engine, 21, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 21 });
            let f2 = failure(h2.join().unwrap());
            assert!(stopped_at.elapsed() < Duration::from_secs(1), "stopped follower must wake within 1s");
            assert_eq!(f2.certainty, Some(CloudCallCertainty::OutcomeUnknown));
            assert_ne!(f2.certainty, Some(CloudCallCertainty::NotRun));

            // Now release the cloud response -> leader completes cleanly!
            {
                let (lock, cv) = &*gate;
                lock.lock().unwrap().1 = true;
                cv.notify_all();
            }
            match h1.join().unwrap() {
                CloudCallReply::Succeeded { output, .. } => {
                    assert!(output.to_json_text().contains("shared cat"));
                }
                other => panic!("surviving leader must receive the reading: {other:?}"),
            }
            assert_eq!((cloud.bodies(VISION_PATH).len(), effects.load(Ordering::SeqCst)), (1, 1));
        }

        // Case 2: Leader (frame 30) stops while follower (frame 31) still waits ->
        // the shared reading keeps going and follower completes Succeeded with 1 request / 1 effect.
        {
            let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
            let gate_c = Arc::clone(&gate);
            let effects = Arc::new(AtomicUsize::new(0));
            let effects_c = Arc::clone(&effects);
            let cloud = Cloud::start(move |line| {
                if line == VISION_PATH {
                    effects_c.fetch_add(1, Ordering::SeqCst);
                    let (lock, cv) = &*gate_c;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "gate never released");
                    (200, br#"{"text":"leader stopped follower lives","model":"qwen","fallback_used":false}"#.to_vec())
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("shared-vision-stop-leader-i46", (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("shared-vision-stop-leader");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req_of = |turn: &str| CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_sv2"),
                    agent: String::from("build"),
                    call_id: format!("call_{turn}"),
                    message_id: format!("msg_{turn}"),
                },
                tool: CloudCallTool::CloudVision,
                input: vision_body(),
            };
            let (a1, e1, r1) = (answers.clone(), engine.clone(), req_of("turn1"));
            let h1 = std::thread::spawn(move || {
                match a1.answer_request(&e1, 30, &codepuppy_engine::SidecarInbound::CloudCall(r1)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected leader reply: {other:?}"),
                }
            });
            {
                let (lock, cv) = &*gate;
                let st = lock.lock().unwrap();
                let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
                assert!(st.0, "leader never hit server");
            }
            let (a2, e2, r2) = (answers.clone(), engine.clone(), req_of("turn2"));
            let h2 = std::thread::spawn(move || {
                match a2.answer_request(&e2, 31, &codepuppy_engine::SidecarInbound::CloudCall(r2)) {
                    Some(codepuppy_engine::HostReply::CloudCall(reply)) => reply,
                    other => panic!("unexpected follower reply: {other:?}"),
                }
            });
            std::thread::sleep(Duration::from_millis(30));
            answers.answer_request(&engine, 30, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 30 });
            {
                let (lock, cv) = &*gate;
                lock.lock().unwrap().1 = true;
                cv.notify_all();
            }
            match h2.join().unwrap() {
                CloudCallReply::Succeeded { output, .. } => {
                    assert!(output.to_json_text().contains("leader stopped follower lives"));
                }
                other => panic!("surviving follower must receive the reading: {other:?}"),
            }
            // Leader's already-sent HTTP exchange finished, and because uncancelled follower frame 31
            // received and handed over the answer, `PendingRuns` is now empty!
            assert!(matches!(h1.join().unwrap(), CloudCallReply::Succeeded { .. }));
            assert!(host.cloud_snapshot().unwrap().pending.is_empty(), "follower frame 31 handed over answer");
            assert_eq!((cloud.bodies(VISION_PATH).len(), effects.load(Ordering::SeqCst)), (1, 1));
        }

        // Case 3 (OBS 4 falsifiability): If the ONLY live frame (frame 32) cancels while HTTP is in flight,
        // `can_hand_over(GENERATION, 32)` is false (because hub-bridge dropped pending request 32), so
        // the arriving 200 OK stays in `PendingRuns` as `Answered` ("done, not handed over")!
        {
            let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
            let gate_c = Arc::clone(&gate);
            let cloud = Cloud::start(move |line| {
                if line == VISION_PATH {
                    let (lock, cv) = &*gate_c;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "gate never released");
                    (200, br#"{"text":"kept on frame cancel","model":"qwen","fallback_used":false}"#.to_vec())
                } else {
                    (404, Vec::new())
                }
            });
            let (cloud_host, epoch) = connected(&cloud);
            let (host, _engine) = application("shared-vision-frame-cancel-kept-i46", (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let project = Folder::new("shared-vision-frame-cancel-kept");
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_sv3"),
                    agent: String::from("build"),
                    call_id: String::from("call_only"),
                    message_id: String::from("msg_only"),
                },
                tool: CloudCallTool::CloudVision,
                input: vision_body(),
            };
            let (a1, e1, r1) = (answers.clone(), engine.clone(), req.clone());
            let h1 = std::thread::spawn(move || {
                a1.answer_request(&e1, 32, &codepuppy_engine::SidecarInbound::CloudCall(r1))
            });
            {
                let (lock, cv) = &*gate;
                let st = lock.lock().unwrap();
                let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
                assert!(st.0);
            }
            answers.answer_request(&engine, 32, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 32 });
            {
                let (lock, cv) = &*gate;
                lock.lock().unwrap().1 = true;
                cv.notify_all();
            }
            let _ = h1.join().unwrap();
            assert_eq!(
                host.cloud_snapshot().unwrap().pending.len(),
                1,
                "cancelled frame never received handover -> paid 200 OK stays in ledger"
            );
            // Re-asking on a live frame 33 delivers it from ledger with 0 extra POSTs and clears ledger!
            let r2 = answers.answer_request(&engine, 33, &codepuppy_engine::SidecarInbound::CloudCall(req));
            assert!(matches!(r2, Some(codepuppy_engine::HostReply::CloudCall(CloudCallReply::Succeeded { .. }))));
            assert_eq!(cloud.bodies(VISION_PATH).len(), 1);
            assert!(host.cloud_snapshot().unwrap().pending.is_empty());
        }
    }

    #[test]
    fn i46_post_answer_storage_failure_across_tools_through_cloud_host() {
        /// Real folder store wrapper that fails all writes once armed right after a 2xx cloud answer.
        struct FailAfterAnswerStore {
            inner: Arc<codepuppy_storage::CloudStateFileStore>,
            fail_writes: AtomicBool,
        }
        impl codepuppy_cloud::CloudStoragePorts for FailAfterAnswerStore {
            fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
                self.inner.read(file)
            }
            fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
                if self.fail_writes.load(Ordering::SeqCst) {
                    return Err(MutationFailure::definite(StorageFailure::Interrupted));
                }
                codepuppy_cloud::CloudStoragePorts::write(self.inner.as_ref(), file, bytes)
            }
        }

        let project = Folder::new("post-answer-fail-host-i46");
        write(&project.0.join("clip.mp4"), CLIP);
        let image_body = generated(&png_digest());

        // 1. Production routes (`desktop_baseline`, NO lookup route!): crash BEFORE disk heals ->
        //    first call hands on Succeeded; restart on that unhealed folder sends ZERO extra POSTs
        //    and honestly reports `OutcomeUnknown` (NOT `RanResultLost` and NOT `NotRun`)!
        for (name, tool, input) in [
            ("img", CloudCallTool::CloudImageGenerate, r#"{"prompt":"sun"}"#),
            (
                "vis",
                CloudCallTool::CloudVision,
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            ),
            ("search", CloudCallTool::CloudWebSearch, r#"{"query":"rust"}"#),
            (
                "video",
                CloudCallTool::CloudVideoUnderstand,
                r#"{"source":{"kind":"path","path":"clip.mp4"},"question":"what?"}"#,
            ),
        ] {
            let unhealed_dir = Folder::new(&format!("prod-unhealed-{name}"));
            let store = Arc::new(FailAfterAnswerStore {
                inner: folder_store(&unhealed_dir.0),
                fail_writes: AtomicBool::new(false),
            });
            let store_c = Arc::clone(&store);
            let effects = Arc::new(AtomicUsize::new(0));
            let eff_c = Arc::clone(&effects);
            let img_b = image_body.clone();
            let cloud = Cloud::start(move |line| match line {
                "POST /v1/tools/image_generate" => {
                    eff_c.fetch_add(1, Ordering::SeqCst);
                    store_c.fail_writes.store(true, Ordering::SeqCst);
                    (200, img_b.clone())
                }
                line if line == format!("GET /v1/cloud/artifacts/{ARTIFACT}/content") => (200, PNG.to_vec()),
                "POST /v1/tools/vision" => {
                    eff_c.fetch_add(1, Ordering::SeqCst);
                    store_c.fail_writes.store(true, Ordering::SeqCst);
                    (200, br#"{"text":"sunny","model":"qwen","fallback_used":false}"#.to_vec())
                }
                "POST /v1/tools/web_search" => {
                    eff_c.fetch_add(1, Ordering::SeqCst);
                    store_c.fail_writes.store(true, Ordering::SeqCst);
                    (200, br#"{"results":[{"title":"ok"}]}"#.to_vec())
                }
                DISPATCH => {
                    eff_c.fetch_add(1, Ordering::SeqCst);
                    store_c.fail_writes.store(true, Ordering::SeqCst);
                    (202, clip_job("queued", &serde_json::Value::Null))
                }
                _ => (404, Vec::new()),
            });
            let (host1, epoch1) =
                connected_store(&cloud, store as Arc<dyn codepuppy_cloud::CloudStoragePorts>, clock());
            let pair1 = (host1, epoch1);
            let first = called(&pair1, &project.0, tool, input);
            assert!(
                matches!(first, CloudCallReply::Succeeded { .. }),
                "{name}: paid 2xx answer must not be lost: {first:?}"
            );
            assert_eq!(effects.load(Ordering::SeqCst), 1);

            // Independent restart on `unhealed_dir` (disk still has `PreCommitted`, production has NO lookup route!):
            let restarted = connected_store(&cloud, folder_store(&unhealed_dir.0), clock());
            let after_crash = failure(called(&restarted, &project.0, tool, input));
            assert_eq!(
                effects.load(Ordering::SeqCst),
                1,
                "{name}: restart on unhealed folder must send 0 extra paid POSTs"
            );
            assert_eq!(
                (after_crash.code.as_str(), after_crash.certainty),
                ("outcome-unknown", Some(CloudCallCertainty::OutcomeUnknown)),
                "{name}: production has no lookup route, so unhealed precommit reports OutcomeUnknown"
            );
        }

        // 2. Separate folder for live self-heal + restart AFTER heal (accepted video job):
        let healed_dir = Folder::new("prod-healed-video");
        let store2 =
            Arc::new(FailAfterAnswerStore { inner: folder_store(&healed_dir.0), fail_writes: AtomicBool::new(false) });
        let s2c = Arc::clone(&store2);
        let s2_heal = Arc::clone(&store2);
        let eff2 = Arc::new(AtomicUsize::new(0));
        let e2c = Arc::clone(&eff2);
        let cloud2 = Cloud::start(move |line| match line {
            DISPATCH => {
                e2c.fetch_add(1, Ordering::SeqCst);
                s2c.fail_writes.store(true, Ordering::SeqCst);
                (202, clip_job("queued", &serde_json::Value::Null))
            }
            _ => (404, Vec::new()),
        });
        let pair2 = connected_store(&cloud2, store2 as Arc<dyn codepuppy_cloud::CloudStoragePorts>, clock());
        let video_in = r#"{"source":{"kind":"path","path":"clip.mp4"},"question":"what?"}"#;
        assert!(matches!(
            called(&pair2, &project.0, CloudCallTool::CloudVideoUnderstand, video_in),
            CloudCallReply::Succeeded { .. }
        ));
        assert!(pair2.0.read().unwrap().snapshot().unsaved);
        // Same call on live instance once write works again -> attaches job_clip AND heals disk!
        s2_heal.fail_writes.store(false, Ordering::SeqCst);
        assert!(matches!(
            called(&pair2, &project.0, CloudCallTool::CloudVideoUnderstand, video_in),
            CloudCallReply::Succeeded { .. }
        ));
        assert!(!pair2.0.read().unwrap().snapshot().unsaved);
        // Fresh restart on `healed_dir` AFTER heal -> finds `Accepted(job_clip)` on disk with 0 extra POSTs!
        let restarted_healed = connected_store(&cloud2, folder_store(&healed_dir.0), clock());
        assert!(matches!(
            called(&restarted_healed, &project.0, CloudCallTool::CloudVideoUnderstand, video_in),
            CloudCallReply::Succeeded { .. }
        ));
        assert_eq!(eff2.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn i46_order4_2_late_paid_answer_after_engine_exit_stays_on_disk_for_next_engine() {
        const VISION_PATH: &str = "POST /v1/tools/vision";
        let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let gate_c = Arc::clone(&gate);
        let executed = Arc::new(AtomicUsize::new(0));
        let exec_c = Arc::clone(&executed);
        let cloud = Cloud::start(move |line| {
            if line == VISION_PATH {
                exec_c.fetch_add(1, Ordering::SeqCst);
                let (lock, cv) = &*gate_c;
                let mut st = lock.lock().unwrap();
                st.0 = true;
                cv.notify_all();
                let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                assert!(next.1, "gate timed out");
                (200, br#"{"text":"kept after engine exit","model":"qwen","fallback_used":false}"#.to_vec())
            } else {
                (404, Vec::new())
            }
        });
        let store_dir = Folder::new("order4-2-late-paid");
        let project = Folder::new("order4-2-proj");
        let (cloud_host1, epoch1) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host1, _) = application("order4-2-e1", (cloud_host1, epoch1));
        let answers1 = host1.sidecar_answers();
        let engine1 = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(1),
            account_epoch: epoch1,
            fence: None,
        };
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_late"),
                agent: String::from("codepuppy-auto-vision"),
                call_id: String::from("auto-vision:1:pic_late"),
                message_id: String::from("turn-1"),
            },
            tool: CloudCallTool::CloudVision,
            input: JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap(),
        };
        let (a1, e1, r1) = (answers1.clone(), engine1.clone(), req.clone());
        let h1 =
            std::thread::spawn(move || a1.answer_request(&e1, 51, &codepuppy_engine::SidecarInbound::CloudCall(r1)));
        {
            let (lock, cv) = &*gate;
            let st = lock.lock().unwrap();
            let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
            assert!(st.0, "POST never reached server");
        }
        // Engine 1 exits BEFORE the 200 OK arrives -> answer cannot be handed over to Engine 1!
        answers1.engine_broke(
            EngineGeneration::new(1),
            codepuppy_extensions::supervisor::TripReason::SidecarUnexpectedExit,
        );
        {
            let (lock, cv) = &*gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        let _ = h1.join().unwrap();

        // Restart store on the SAME folder + start Engine 2 asking for the SAME operation:
        // must receive the kept 200 OK ("done, not handed over") with ZERO second POST, then clear ledger!
        let (cloud_host2, epoch2) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host2, _) = application("order4-2-e2", (cloud_host2, epoch2));
        let answers2 = host2.sidecar_answers();
        let engine2 = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(2),
            account_epoch: epoch2,
            fence: None,
        };
        let reply2 = match answers2.answer_request(&engine2, 52, &codepuppy_engine::SidecarInbound::CloudCall(req)) {
            Some(codepuppy_engine::HostReply::CloudCall(r)) => r,
            other => panic!("unexpected reply: {other:?}"),
        };
        assert_eq!(
            (cloud.bodies(VISION_PATH).len(), executed.load(Ordering::SeqCst)),
            (1, 1),
            "rebuilt engine after restart must reuse kept 200 OK with 1 wire POST and 1 execution"
        );
        match reply2 {
            CloudCallReply::Succeeded { output, .. } => {
                assert!(output.to_json_text().contains("kept after engine exit"));
            }
            other => panic!("next engine must receive the kept paid answer: {other:?}"),
        }
        assert!(host2.cloud_snapshot().unwrap().pending.is_empty(), "handed over to Engine 2 -> leaves ledger");
    }

    #[test]
    fn i46_order4_3_shared_vision_joiner_persists_on_join_across_crash_restart() {
        const VISION_PATH: &str = "POST /v1/tools/vision";
        let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let gate_c = Arc::clone(&gate);
        let executed = Arc::new(AtomicUsize::new(0));
        let exec_c = Arc::clone(&executed);
        let cloud = Cloud::start(move |line| {
            if line == VISION_PATH {
                exec_c.fetch_add(1, Ordering::SeqCst);
                let (lock, cv) = &*gate_c;
                let mut st = lock.lock().unwrap();
                st.0 = true;
                cv.notify_all();
                let (next, _) = cv.wait_timeout_while(st, Duration::from_secs(30), |s| !s.1).unwrap();
                assert!(next.1, "gate timed out");
                (200, br#"{"text":"shared","model":"qwen","fallback_used":false}"#.to_vec())
            } else {
                (404, Vec::new())
            }
        });
        let store_dir = Folder::new("order4-3-live");
        let crash_dir = Folder::new("order4-3-crash-copy");
        let project = Folder::new("order4-3-proj");
        let live_store = folder_store(&store_dir.0);
        let (cloud_host1, epoch1) = connected_store(&cloud, live_store.clone(), clock());
        let (host1, _) = application("order4-3-live-app", (cloud_host1, epoch1));
        let answers1 = host1.sidecar_answers();
        let engine1 =
            super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: epoch1, fence: None };
        let req_of = |ses: &str, call: &str| CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: ses.to_owned(),
                agent: String::from("codepuppy-auto-vision"),
                call_id: call.to_owned(),
                message_id: String::from("turn-1"),
            },
            tool: CloudCallTool::CloudVision,
            input: JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap(),
        };
        let req_a = req_of("ses_A", "auto-vision:1:pic_shared");
        let req_b = req_of("ses_B", "auto-vision:1:pic_shared");

        let (a1, e1, ra) = (answers1.clone(), engine1.clone(), req_a);
        let ha =
            std::thread::spawn(move || a1.answer_request(&e1, 61, &codepuppy_engine::SidecarInbound::CloudCall(ra)));
        {
            let (lock, cv) = &*gate;
            let st = lock.lock().unwrap();
            let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
            assert!(st.0, "A never hit server");
        }
        let pending_runs = || match live_store.read(CloudStateFile::PendingRuns).unwrap() {
            RawReadOutcome::Bytes(on_disk) => Some(on_disk),
            _ => None,
        };
        let of_a = pending_runs();
        let (a2, e2, rb) = (answers1.clone(), engine1.clone(), req_b.clone());
        let hb =
            std::thread::spawn(move || a2.answer_request(&e2, 62, &codepuppy_engine::SidecarInbound::CloudCall(rb)));
        // B has joined once what is on the disk is no longer that of A alone.
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while pending_runs() == of_a {
            assert!(std::time::Instant::now() < until, "B never joined");
            std::thread::sleep(Duration::from_millis(5));
        }

        // Host crashes BEFORE cloud answer arrives: copy on-disk pending-runs.json to `crash_dir`,
        // then open a new store process on `crash_dir` and recover B FIRST!
        let crash_store = folder_store(&crash_dir.0);
        if let RawReadOutcome::Bytes(on_disk) = live_store.read(CloudStateFile::PendingRuns).unwrap() {
            crash_store.commit(CloudStateFile::PendingRuns, &on_disk).unwrap();
        }
        // Release live threads cleanly so nothing leaks.
        {
            let (lock, cv) = &*gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        let _ = (ha.join().unwrap(), hb.join().unwrap());
        assert_eq!((cloud.bodies(VISION_PATH).len(), executed.load(Ordering::SeqCst)), (1, 1));

        // New store process on the crashed folder: B runs FIRST and must NOT send a second POST!
        let (restarted_host, epoch2) = connected_store(&cloud, crash_store, clock());
        let b_after_crash = failure(restarted_host.call(epoch2, &req_b).reply);
        assert_eq!(
            (cloud.bodies(VISION_PATH).len(), executed.load(Ordering::SeqCst)),
            (1, 1),
            "joiner B must be persisted at join time so restart sends 0 extra POSTs"
        );
        assert_eq!(b_after_crash.certainty, Some(CloudCallCertainty::OutcomeUnknown));
        assert!(b_after_crash.request_id.is_some());
    }

    #[test]
    fn i46_order4_4_refusal_on_repeated_dispatch_keeps_outcome_unknown_and_original_id() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let taken_in = Arc::new(AtomicUsize::new(0));
        let taken_c = Arc::clone(&taken_in);
        let cloud = Cloud::start(move |line| {
            if line == DISPATCH {
                let n = attempts_c.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    // Server actually accepted & executed attempt #1, but 202 response was lost!
                    taken_c.fetch_add(1, Ordering::SeqCst);
                    (500, Vec::new())
                } else if n <= 3 {
                    (500, Vec::new())
                } else {
                    // Repeated user/model entry gets 403 Forbidden before key lookup!
                    (403, br#"{"error":{"code":"forbidden","message":"token scope denied"}}"#.to_vec())
                }
            } else {
                (404, Vec::new())
            }
        });
        let store_dir = Folder::new("order4-4-store");
        let project = Folder::new("order4-4-proj");
        let (host, epoch) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_o4_4"),
                agent: String::from("build"),
                call_id: String::from("call_o4_4"),
                message_id: String::from("msg_o4_4"),
            },
            tool: CloudCallTool::CloudDispatch,
            input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
        };

        let first = failure(host.call(epoch, &req).reply);
        assert_eq!(first.certainty, Some(CloudCallCertainty::OutcomeUnknown));
        let orig_id = first.request_id.clone().expect("first unknown outcome must carry request_id");
        assert_eq!((cloud.bodies(DISPATCH).len(), taken_in.load(Ordering::SeqCst)), (3, 1));

        // Explicit re-entry refused with 403: says NOTHING about attempt #1 -> must stay OutcomeUnknown with orig_id!
        let second = failure(host.call(epoch, &req).reply);
        assert_eq!((cloud.bodies(DISPATCH).len(), taken_in.load(Ordering::SeqCst)), (4, 1));
        assert_eq!(
            second.certainty,
            Some(CloudCallCertainty::OutcomeUnknown),
            "refusal of repeated sending must NEVER report NotRun while original dispatch is unknown"
        );
        assert_eq!(second.request_id.as_deref(), Some(orig_id.as_str()));
        assert_eq!(second.code, "forbidden");
        assert_eq!(host.read().unwrap().runs().len(), 1, "original unknown run remains in ledger");
    }

    #[test]
    fn i46_order4_5_attempt_budget_persists_before_each_send_across_write_fail_and_restart() {
        struct FailAfterThirdSend {
            inner: Arc<codepuppy_storage::CloudStateFileStore>,
            fail_writes: AtomicBool,
        }
        impl codepuppy_cloud::CloudStoragePorts for FailAfterThirdSend {
            fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
                self.inner.read(file)
            }
            fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
                if self.fail_writes.load(Ordering::SeqCst) {
                    return Err(MutationFailure::definite(StorageFailure::Interrupted));
                }
                codepuppy_cloud::CloudStoragePorts::write(self.inner.as_ref(), file, bytes)
            }
        }

        let store_dir = Folder::new("order4-5-budget-store");
        let project = Folder::new("order4-5-proj");
        let toggle =
            Arc::new(FailAfterThirdSend { inner: folder_store(&store_dir.0), fail_writes: AtomicBool::new(false) });
        let toggle_c = Arc::clone(&toggle);
        let wire = Arc::new(AtomicUsize::new(0));
        let wire_c = Arc::clone(&wire);
        let cloud = Cloud::start(move |line| {
            if line == DISPATCH {
                let n = wire_c.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 3 {
                    // Fail the final post-send Unconfirmed ledger write right after 3rd attempt arrives!
                    toggle_c.fail_writes.store(true, Ordering::SeqCst);
                }
                (500, Vec::new())
            } else {
                (404, Vec::new())
            }
        });

        let (host1, epoch1) = connected_store(&cloud, toggle, clock());
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_o4_5"),
                agent: String::from("build"),
                call_id: String::from("call_o4_5"),
                message_id: String::from("msg_o4_5"),
            },
            tool: CloudCallTool::CloudDispatch,
            input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
        };
        let r1 = failure(host1.call(epoch1, &req).reply);
        assert_eq!(r1.certainty, Some(CloudCallCertainty::OutcomeUnknown));
        assert_eq!(wire.load(Ordering::SeqCst), 3);

        // Restart: new CloudStateFileStore on the SAME folder (disk working again), user submits same task ->
        // at most ONE additional attempt (total 4, NEVER 6) under the SAME idempotency key!
        let (host2, epoch2) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let r2 = failure(host2.call(epoch2, &req).reply);
        assert_eq!(r2.certainty, Some(CloudCallCertainty::OutcomeUnknown));
        assert_eq!(
            wire.load(Ordering::SeqCst),
            4,
            "persisted budget across write-fail + restart must cap explicit re-entry to 1 extra POST (total 4, not 6)"
        );
        let keys: std::collections::BTreeSet<_> = cloud.bodies(DISPATCH).iter().map(|body| key_of(body)).collect();
        assert_eq!(keys.len(), 1);
    }

    #[test]
    fn i46_order4_6_storage_full_before_first_send_is_not_run_while_after_send_is_unknown() {
        struct FullToggle {
            inner: Arc<codepuppy_storage::CloudStateFileStore>,
            full: AtomicBool,
        }
        impl codepuppy_cloud::CloudStoragePorts for FullToggle {
            fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
                self.inner.read(file)
            }
            fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
                if self.full.load(Ordering::SeqCst) {
                    return Err(MutationFailure::definite(StorageFailure::StorageFull));
                }
                codepuppy_cloud::CloudStoragePorts::write(self.inner.as_ref(), file, bytes)
            }
        }

        const VISION_PATH: &str = "POST /v1/tools/vision";
        let executed = Arc::new(AtomicUsize::new(0));
        let exec_c = Arc::clone(&executed);
        let cloud = Cloud::start(move |line| match line {
            VISION_PATH => {
                exec_c.fetch_add(1, Ordering::SeqCst);
                (200, br#"{"text":"ok after space freed","model":"qwen","fallback_used":false}"#.to_vec())
            }
            DISPATCH => (500, Vec::new()),
            _ => (404, Vec::new()),
        });
        let store_dir = Folder::new("order4-6-store");
        let project = Folder::new("order4-6-proj");
        let store = Arc::new(FullToggle { inner: folder_store(&store_dir.0), full: AtomicBool::new(true) });
        let (host, epoch) =
            connected_store(&cloud, Arc::clone(&store) as Arc<dyn codepuppy_cloud::CloudStoragePorts>, clock());
        let vision_req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_o4_6"),
                agent: String::from("codepuppy-auto-vision"),
                call_id: String::from("auto-vision:1:pic_full"),
                message_id: String::from("turn-1"),
            },
            tool: CloudCallTool::CloudVision,
            input: JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap(),
        };

        // 1. Disk full BEFORE first sending -> 0 POSTs, NotRun, retryable=true!
        let pre_send_err = failure(host.call(epoch, &vision_req).reply);
        assert_eq!((cloud.bodies(VISION_PATH).len(), executed.load(Ordering::SeqCst)), (0, 0));
        assert_eq!(
            pre_send_err.certainty,
            Some(CloudCallCertainty::NotRun),
            "disk full before FIRST send must report NotRun so turn is not frozen"
        );
        assert_eq!(pre_send_err.retryable, Some(true));

        // Free space -> same turn's vision call succeeds!
        store.full.store(false, Ordering::SeqCst);
        let recovered = host.call(epoch, &vision_req).reply;
        assert!(matches!(recovered, CloudCallReply::Succeeded { .. }), "expected success: {recovered:?}");
        assert_eq!((cloud.bodies(VISION_PATH).len(), executed.load(Ordering::SeqCst)), (1, 1));

        // 2. Disk full AFTER an ambiguous send (on repeated entry) -> OutcomeUnknown, retryable=false!
        let dispatch_req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_o4_6"),
                agent: String::from("build"),
                call_id: String::from("call_o4_6_d"),
                message_id: String::from("msg_o4_6_d"),
            },
            tool: CloudCallTool::CloudDispatch,
            input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
        };
        let first_d = failure(host.call(epoch, &dispatch_req).reply);
        let orig_id = first_d.request_id.clone().unwrap();
        store.full.store(true, Ordering::SeqCst);
        let post_send_err = failure(host.call(epoch, &dispatch_req).reply);
        assert_eq!(post_send_err.certainty, Some(CloudCallCertainty::OutcomeUnknown));
        assert_eq!(post_send_err.retryable, Some(false));
        assert_eq!(post_send_err.request_id.as_deref(), Some(orig_id.as_str()));
    }

    #[test]
    fn i46_order4_7_stop_during_precommit_write_sends_zero_posts_and_reports_not_run() {
        struct GateFirstWrite {
            inner: Arc<codepuppy_storage::CloudStateFileStore>,
            gate: Arc<(Mutex<(bool, bool)>, std::sync::Condvar)>,
            armed: AtomicBool,
        }
        impl codepuppy_cloud::CloudStoragePorts for GateFirstWrite {
            fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
                self.inner.read(file)
            }
            fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
                if self.armed.swap(false, Ordering::SeqCst) {
                    let (lock, cv) = &*self.gate;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "precommit write gate timed out");
                }
                codepuppy_cloud::CloudStoragePorts::write(self.inner.as_ref(), file, bytes)
            }
        }

        for tool in [CloudCallTool::CloudImageGenerate, CloudCallTool::CloudDispatch] {
            let wire = Arc::new(AtomicUsize::new(0));
            let wire_c = Arc::clone(&wire);
            let cloud = Cloud::start(move |_| {
                wire_c.fetch_add(1, Ordering::SeqCst);
                (200, br#"{"ok":true}"#.to_vec())
            });
            let store_dir = Folder::new(&format!("order4-7-{tool:?}"));
            let project = Folder::new(&format!("order4-7-proj-{tool:?}"));
            let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
            let store = Arc::new(GateFirstWrite {
                inner: folder_store(&store_dir.0),
                gate: Arc::clone(&gate),
                armed: AtomicBool::new(true),
            });
            let (cloud_host, epoch) = connected_store(&cloud, store, clock());
            let (host, _) = application(&format!("order4-7-app-{tool:?}"), (cloud_host, epoch));
            let answers = host.sidecar_answers();
            let engine = super::super::sidecar_answers::AskingEngine {
                generation: GENERATION,
                account_epoch: epoch,
                fence: None,
            };
            let input = match tool {
                CloudCallTool::CloudImageGenerate => r#"{"prompt":"cat"}"#,
                _ => r#"{"kind":"code-review"}"#,
            };
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_o4_7"),
                    agent: String::from("build"),
                    call_id: format!("call_o4_7_{tool:?}"),
                    message_id: String::from("msg_o4_7"),
                },
                tool,
                input: JsonDocument::from_json_text(input).unwrap(),
            };
            let (a1, e1) = (answers.clone(), engine.clone());
            let h1 = std::thread::spawn(move || {
                match a1.answer_request(&e1, 71, &codepuppy_engine::SidecarInbound::CloudCall(req)) {
                    Some(codepuppy_engine::HostReply::CloudCall(r)) => r,
                    other => panic!("unexpected reply: {other:?}"),
                }
            });
            {
                let (lock, cv) = &*gate;
                let st = lock.lock().unwrap();
                let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
                assert!(st.0, "{tool:?}: never entered precommit write");
            }
            // Cancel frame arrives WHILE pre-commit storage write is blocked, BEFORE first send!
            answers.answer_request(&engine, 71, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 71 });
            {
                let (lock, cv) = &*gate;
                lock.lock().unwrap().1 = true;
                cv.notify_all();
            }
            let reply = failure(h1.join().unwrap());
            assert_eq!(wire.load(Ordering::SeqCst), 0, "{tool:?}: stopped before first send must send ZERO POSTs");
            assert_eq!(reply.certainty, Some(CloudCallCertainty::NotRun), "{tool:?}: must report NotRun");
            assert!(host.cloud_snapshot().unwrap().pending.is_empty(), "{tool:?}: unsent precommit removed");
        }
    }

    #[track_caller]
    fn settle_customization_window(rt: &mut codepuppy_ui::host::Runtime<crate::WindowShell>) {
        let deadline = std::time::Instant::now() + COMES_WITHIN;
        for _ in 0..2 {
            loop {
                rt.state.flush_background();
                rt.invalidate();
                rt.settle_all();
                rt.frame(1.0 / 60.0);
                if rt.state.host().pending_background_jobs() == 0 {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "window background jobs did not settle");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn open_customization_window(host: &DesktopHost) -> codepuppy_ui::host::Runtime<crate::WindowShell> {
        let mut rt = host
            .open_window(Surface::Customization)
            .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
        rt.frame(0.0);
        settle_customization_window(&mut rt);
        rt
    }

    fn window_has_text(rt: &codepuppy_ui::host::Runtime<crate::WindowShell>, needle: &str) -> bool {
        rt.elements().iter().any(|el| el.text.as_deref().is_some_and(|t| t.contains(needle)))
    }

    fn window_has_key(rt: &codepuppy_ui::host::Runtime<crate::WindowShell>, key: &str) -> bool {
        rt.find(key).is_some()
    }

    fn press_window(rt: &mut codepuppy_ui::host::Runtime<crate::WindowShell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| {
            let shown: Vec<_> = rt.elements().into_iter().filter_map(|e| Some((e.key?, e.text))).collect();
            panic!("{key} not drawn in {shown:?}")
        });
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle_customization_window(rt);
    }

    #[test]
    fn i46_p0_9_not_sent_for_every_tool_reports_not_run_leaves_ledger_and_recognizes_picture_when_online() {
        let online = Arc::new(AtomicBool::new(false));
        let online_c = Arc::clone(&online);
        let executed = Arc::new(AtomicUsize::new(0));
        let exec_c = Arc::clone(&executed);
        let cloud = Cloud::start_exchange(move |line| {
            if !online_c.load(Ordering::SeqCst) {
                return Err(TransportFailure::Unreachable);
            }
            exec_c.fetch_add(1, Ordering::SeqCst);
            let body = match line {
                "POST /v1/tools/vision" => {
                    br#"{"text":"recognized once online","model":"qwen","fallback_used":false}"#.to_vec()
                }
                "POST /v1/cloud/jobs" => br#"{"schema_version":1,"job_id":"job_p0_9","status":"queued"}"#.to_vec(),
                GENERATE => generated(&png_digest()),
                _ => PNG.to_vec(),
            };
            Ok((200, Vec::new(), body))
        });
        let store_dir = Folder::new("p0-9-never-sent");
        let project = Folder::new("p0-9-proj");
        let (cloud_host, epoch) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host, _) = application("p0-9-app", (cloud_host, epoch));
        let answers = host.sidecar_answers();
        let engine =
            super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: epoch, fence: None };

        let tools = [
            (
                CloudCallTool::CloudVision,
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            ),
            (CloudCallTool::CloudWebSearch, r#"{"query":"rust"}"#),
            (CloudCallTool::CloudWebFetch, r#"{"url":"https://example.com"}"#),
            (CloudCallTool::CloudDecide, r#"{"question":"proceed?"}"#),
            (CloudCallTool::CloudImageGenerate, r#"{"prompt":"a cat"}"#),
            (CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#),
        ];
        for (idx, (tool, input)) in tools.into_iter().enumerate() {
            let req = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_p0_9"),
                    agent: String::from("codepuppy-auto-vision"),
                    call_id: format!("call_p0_9_{idx}"),
                    message_id: String::from("turn_p0_9"),
                },
                tool,
                input: JsonDocument::from_json_text(input).unwrap(),
            };
            let reply = match answers.answer_request(
                &engine,
                900 + idx as u64,
                &codepuppy_engine::SidecarInbound::CloudCall(req),
            ) {
                Some(codepuppy_engine::HostReply::CloudCall(r)) => failure(r),
                other => panic!("{tool:?}: unexpected reply {other:?}"),
            };
            assert_eq!(
                reply.certainty,
                Some(CloudCallCertainty::NotRun),
                "{tool:?}: proven never-sent request must report NotRun (nothing charged), got {reply:?}"
            );
            assert_eq!(reply.retryable, Some(true), "{tool:?}: not-sent call must be retryable");
        }
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert!(
            host.cloud_snapshot().unwrap().pending.is_empty(),
            "not-sent operations must leave the ledger immediately"
        );
        let listed = {
            let core = host.core.borrow();
            core.cloud.host.read().unwrap().activity(&core.cloud_account().unwrap())
        };
        assert!(listed.is_empty(), "not-sent operations must leave the cloud work list");

        // Network returns: the EXACT same Vision picture & turn (`call_p0_9_0`) is recognized on the next try!
        online.store(true, Ordering::SeqCst);
        let vision_again = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_9"),
                agent: String::from("codepuppy-auto-vision"),
                call_id: String::from("call_p0_9_0"),
                message_id: String::from("turn_p0_9"),
            },
            tool: CloudCallTool::CloudVision,
            input: JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap(),
        };
        match answers.answer_request(&engine, 950, &codepuppy_engine::SidecarInbound::CloudCall(vision_again)) {
            Some(codepuppy_engine::HostReply::CloudCall(CloudCallReply::Succeeded { output, .. })) => {
                assert!(output.to_json_text().contains("recognized once online"));
            }
            other => panic!("picture must be recognized once network is back: {other:?}"),
        }
        assert_eq!(executed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn i46_p0_4_paid_unsaved_image_stays_across_restart_and_refetches_free_by_button_and_automatically() {
        // Part A: paid image whose download fails stays in ledger across restart and is fetched free via page Retry button.
        let can_download = Arc::new(AtomicBool::new(false));
        let can_dl = Arc::clone(&can_download);
        let paid_generations = Arc::new(AtomicUsize::new(0));
        let paid_c = Arc::clone(&paid_generations);
        let cloud = Cloud::start_exchange(move |line| {
            if line == GENERATE {
                paid_c.fetch_add(1, Ordering::SeqCst);
                return Ok((200, Vec::new(), generated(&png_digest())));
            }
            if line.starts_with("GET /v1/cloud/artifacts/") {
                if !can_dl.load(Ordering::SeqCst) {
                    return Err(TransportFailure::Unreachable);
                }
                return Ok((200, Vec::new(), PNG.to_vec()));
            }
            Ok((404, Vec::new(), Vec::new()))
        });
        let store_dir = Folder::new("p0-4-unsaved-btn");
        let project = Folder::new("p0-4-proj-btn");
        let shared_clock = clock();
        let (cloud_host1, epoch1) = connected_store(&cloud, folder_store(&store_dir.0), Arc::clone(&shared_clock));
        let (host1, _) = application("p0-4-app1", (cloud_host1, epoch1));
        let answers1 = host1.sidecar_answers();
        let engine1 =
            super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: epoch1, fence: None };
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_4"),
                agent: String::from("build"),
                call_id: String::from("call_p0_4_img"),
                message_id: String::from("msg_p0_4"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"a cat","output_path":"assets/cat.png"}"#).unwrap(),
        };
        let first_failure =
            match answers1.answer_request(&engine1, 401, &codepuppy_engine::SidecarInbound::CloudCall(req)) {
                Some(codepuppy_engine::HostReply::CloudCall(r)) => failure(r),
                other => panic!("expected ChargedUnsaved failure, got {other:?}"),
            };
        assert_eq!(first_failure.certainty, Some(CloudCallCertainty::ChargedUnsaved));
        assert_eq!(paid_generations.load(Ordering::SeqCst), 1);
        assert_eq!(
            host1.cloud_snapshot().unwrap().pending.len(),
            1,
            "paid image whose bytes could not be saved must NOT be handed over or deleted from the ledger"
        );
        drop(host1);

        // Restart a brand-new host on the SAME folder while download is still down, open Customization window:
        let (cloud_host2, epoch2) = connected_store(&cloud, folder_store(&store_dir.0), Arc::clone(&shared_clock));
        let (host2, _) = application("p0-4-app2", (cloud_host2, epoch2));
        let mut rt = open_customization_window(&host2);
        assert!(window_has_text(&rt, "云端生成图片"), "list of cloud work must show unsaved paid image after restart");
        assert!(
            window_has_key(&rt, "cloud-task/0:failure-way"),
            "unsaved paid image row must offer the cloud task Retry button"
        );

        // Restore artifact download and press the Retry button -> fetched at ZERO extra generation cost!
        can_download.store(true, Ordering::SeqCst);
        press_window(&mut rt, "cloud-task/0:failure-way");
        assert_eq!(read(&project.0.join("assets/cat.png")), PNG, "Retry button must fetch and save the paid image");
        assert_eq!(
            paid_generations.load(Ordering::SeqCst),
            1,
            "re-fetching paid image must cost ZERO extra generations"
        );
        assert!(window_has_text(&rt, "cat.png"), "user sees the saved file on the row");
        assert!(host2.cloud_snapshot().unwrap().pending.is_empty(), "saved image leaves pending ledger under rule (b)");

        // Part B: automatic background re-fetch across restart ("by itself") without pressing any button!
        can_download.store(false, Ordering::SeqCst);
        let store_auto = Folder::new("p0-4-unsaved-auto");
        let project_auto = Folder::new("p0-4-proj-auto");
        let auto_clock = clock();
        let (ch_a1, ep_a1) = connected_store(&cloud, folder_store(&store_auto.0), Arc::clone(&auto_clock));
        let (host_a1, _) = application("p0-4-auto1", (ch_a1, ep_a1));
        let req_auto = CloudCallRequest {
            call: CloudCallContext {
                directory: project_auto.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_4_auto"),
                agent: String::from("build"),
                call_id: String::from("call_p0_4_auto"),
                message_id: String::from("msg_p0_4_auto"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"auto cat","output_path":"assets/auto.png"}"#).unwrap(),
        };
        let _ = host_a1.sidecar_answers().answer_request(
            &super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: ep_a1, fence: None },
            402,
            &codepuppy_engine::SidecarInbound::CloudCall(req_auto),
        );
        assert_eq!(paid_generations.load(Ordering::SeqCst), 2);
        assert!(!project_auto.0.join("assets/auto.png").exists());
        drop(host_a1);

        // Network recovers; new process starts on the SAME folder -> fetches automatically by itself!
        can_download.store(true, Ordering::SeqCst);
        let (ch_a2, ep_a2) = connected_store(&cloud, folder_store(&store_auto.0), Arc::clone(&auto_clock));
        let (host_a2, _) = application("p0-4-auto2", (ch_a2, ep_a2));
        let _rt_auto = open_customization_window(&host_a2);
        assert_eq!(
            read(&project_auto.0.join("assets/auto.png")),
            PNG,
            "unsaved paid image must be fetched automatically across restart at zero extra cost"
        );
        assert_eq!(paid_generations.load(Ordering::SeqCst), 2, "automatic re-fetch must cost ZERO extra generations");
        assert!(
            host_a2.cloud_snapshot().unwrap().pending.is_empty(),
            "automatically saved image leaves pending ledger under rule (b)"
        );
    }

    #[test]
    fn i46_p0_6_paid_answer_after_stop_or_engine_end_is_shown_across_restart_and_equal_wishes_stay_two() {
        let img_gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let vis_gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let ig = Arc::clone(&img_gate);
        let vg = Arc::clone(&vis_gate);
        let paid_images = Arc::new(AtomicUsize::new(0));
        let paid_visions = Arc::new(AtomicUsize::new(0));
        let paid_dispatches = Arc::new(AtomicUsize::new(0));
        let pi = Arc::clone(&paid_images);
        let pv = Arc::clone(&paid_visions);
        let pd = Arc::clone(&paid_dispatches);
        let cloud = Cloud::start(move |line| match line {
            GENERATE => {
                let n = pi.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    let (lock, cv) = &*ig;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "image gate timed out");
                }
                (200, generated(&png_digest()))
            }
            "POST /v1/tools/vision" => {
                let n = pv.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    let (lock, cv) = &*vg;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "vision gate timed out");
                }
                (200, br#"{"text":"orphaned paid vision answer","model":"qwen","fallback_used":false}"#.to_vec())
            }
            "POST /v1/cloud/jobs" => {
                let n = pd.fetch_add(1, Ordering::SeqCst) + 1;
                (202, format!(r#"{{"schema_version":1,"job_id":"job_wish_{n}","status":"queued"}}"#).into_bytes())
            }
            _ => (200, PNG.to_vec()),
        });
        let store_dir = Folder::new("p0-6-undelivered");
        let project = Folder::new("p0-6-proj");
        let (ch1, ep1) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host1, _) = application("p0-6-app1", (ch1, ep1));
        let answers1 = host1.sidecar_answers();
        let engine1 = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(1),
            account_epoch: ep1,
            fence: None,
        };

        // 1. User presses Stop while ImageGenerate is already on the wire; image finishes & writes to disk.
        let img_req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_6"),
                agent: String::from("build"),
                call_id: String::from("wish_img_1"),
                message_id: String::from("msg_1"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"equal cat","output_path":"assets/stopped.png"}"#)
                .unwrap(),
        };
        let (a_i, e_i, r_i) = (answers1.clone(), engine1.clone(), img_req);
        let t_img = std::thread::spawn(move || {
            a_i.answer_request(&e_i, 601, &codepuppy_engine::SidecarInbound::CloudCall(r_i))
        });
        {
            let (lock, cv) = &*img_gate;
            let st = lock.lock().unwrap();
            let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
            assert!(st.0);
        }
        answers1.answer_request(&engine1, 601, &codepuppy_engine::SidecarInbound::CloudCallCancelled { request: 601 });
        {
            let (lock, cv) = &*img_gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        let _ = t_img.join().unwrap();

        // 2. Engine 1 exits while Vision is on the wire; Vision finishes & is paid.
        let vis_req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_6"),
                agent: String::from("build"),
                call_id: String::from("wish_vis_1"),
                message_id: String::from("msg_2"),
            },
            tool: CloudCallTool::CloudVision,
            input: JsonDocument::from_json_text(
                r#"{"image":"QUJD","mime":"image/png","model":"qwen","fallback_on_refusal":false}"#,
            )
            .unwrap(),
        };
        let (a_v, e_v, r_v) = (answers1.clone(), engine1, vis_req);
        let t_vis = std::thread::spawn(move || {
            a_v.answer_request(&e_v, 602, &codepuppy_engine::SidecarInbound::CloudCall(r_v))
        });
        {
            let (lock, cv) = &*vis_gate;
            let st = lock.lock().unwrap();
            let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
            assert!(st.0);
        }
        answers1.engine_broke(
            EngineGeneration::new(1),
            codepuppy_extensions::supervisor::TripReason::SidecarUnexpectedExit,
        );
        {
            let (lock, cv) = &*vis_gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        let _ = t_vis.join().unwrap();
        drop(host1);

        // 3. Restart on the SAME folder: both paid undelivered answers must appear in the cloud work list & window!
        let (ch2, ep2) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host2, _) = application("p0-6-app2", (ch2, ep2));
        let mut rt = open_customization_window(&host2);
        assert!(
            window_has_text(&rt, "stopped.png") && window_has_text(&rt, "assets/stopped.png"),
            "paid image after stop must show the place of the written file across restart"
        );
        assert!(
            window_has_text(&rt, "orphaned paid vision answer"),
            "paid answer after engine exit must be shown across restart"
        );

        // 4. Two equal wishes stay two: a second call with the SAME content and a new call_id is NOT joined by content!
        let answers2 = host2.sidecar_answers();
        let engine2 = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(2),
            account_epoch: ep2,
            fence: None,
        };
        let second_img = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_p0_6"),
                agent: String::from("build"),
                call_id: String::from("wish_img_2"),
                message_id: String::from("msg_3"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"equal cat","output_path":"assets/stopped.png"}"#)
                .unwrap(),
        };
        let r2 = answers2.answer_request(&engine2, 603, &codepuppy_engine::SidecarInbound::CloudCall(second_img));
        assert!(matches!(r2, Some(codepuppy_engine::HostReply::CloudCall(CloudCallReply::Succeeded { .. }))));
        assert_eq!(paid_images.load(Ordering::SeqCst), 2, "two equal image wishes must stay two operations");

        for (frame, call_id) in [(604_u64, "wish_disp_1"), (605_u64, "wish_disp_2")] {
            let disp = CloudCallRequest {
                call: CloudCallContext {
                    directory: project.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_p0_6"),
                    agent: String::from("build"),
                    call_id: String::from(call_id),
                    message_id: String::from("msg_disp"),
                },
                tool: CloudCallTool::CloudDispatch,
                input: JsonDocument::from_json_text(r#"{"kind":"code-review"}"#).unwrap(),
            };
            let _ = answers2.answer_request(&engine2, frame, &codepuppy_engine::SidecarInbound::CloudCall(disp));
        }
        assert_eq!(paid_dispatches.load(Ordering::SeqCst), 2, "two equal dispatch wishes must stay two operations");

        // 5. User takes (copies) and puts aside the two undelivered rows -> they leave the ledger on disk!
        settle_customization_window(&mut rt);
        let copy_key = (0..4).map(|i| format!("cloud-task/copy#{i}")).find(|k| window_has_key(&rt, k)).unwrap();
        press_window(&mut rt, &copy_key);
        assert!(window_has_text(&rt, "已复制"), "user can copy the undelivered paid text answer");
        while let Some(dismiss) = (0..4).map(|i| format!("cloud-task/dismiss#{i}")).find(|k| window_has_key(&rt, k)) {
            press_window(&mut rt, &dismiss);
        }
        let remaining_sync = host2
            .cloud_snapshot()
            .unwrap()
            .pending
            .into_iter()
            .filter(|r| r.tool != FirstPartyCloudTool::Dispatch)
            .count();
        assert_eq!(remaining_sync, 0, "putting them aside removes the undelivered paid rows from the ledger");
    }

    /// Lets the window go on until nothing is on its way, or something came `max_absorptions` times: what is tried
    /// again without end shows by how often it comes, and not by how long it takes.
    #[track_caller]
    fn settle_window_bounded(
        rt: &mut codepuppy_ui::host::Runtime<crate::WindowShell>,
        max_absorptions: usize,
    ) -> usize {
        let deadline = std::time::Instant::now() + COMES_WITHIN;
        let mut absorptions = 0;
        loop {
            rt.invalidate();
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            if rt.state.host().run_due_work() {
                absorptions += 1;
                if absorptions >= max_absorptions {
                    break;
                }
                continue;
            }
            if rt.state.host().pending_background_jobs() == 0 {
                rt.invalidate();
                rt.settle_all();
                rt.frame(1.0 / 60.0);
                if !rt.state.host().run_due_work() && rt.state.host().pending_background_jobs() == 0 {
                    break;
                }
            }
            let pending = rt.state.host().pending_background_jobs();
            assert!(std::time::Instant::now() < deadline, "{pending} still on their way after {absorptions} came");
            std::thread::sleep(Duration::from_millis(5));
        }
        absorptions
    }

    /// It was paid for, so it does not vanish: whoever dispatched it, its row says that nothing of it is left, and goes
    /// when the user takes it away.
    #[test]
    fn a_task_the_cloud_does_not_know_any_more_is_shown_until_the_user_puts_it_aside() {
        let cloud = Cloud::start(|line| match line {
            DISPATCH => (202, clip_job("queued", &serde_json::Value::Null)),
            _ => (404, Vec::new()),
        });
        let store = Folder::new("gone-store");
        let (connected, epoch) = connected_store(&cloud, folder_store(&store.0), clock());
        let (host, _) = application("gone-1", (connected, epoch));
        let engine = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(1),
            account_epoch: epoch,
            fence: None,
        };
        for (frame, tool, input) in [
            (1, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#),
            (2, CloudCallTool::CloudStatus, r#"{"job_id":"job_clip"}"#),
        ] {
            let request = CloudCallRequest {
                call: CloudCallContext {
                    directory: store.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_gone"),
                    agent: String::from("build"),
                    call_id: format!("call_{frame}"),
                    message_id: String::from("msg_1"),
                },
                tool,
                input: JsonDocument::from_json_text(input).unwrap(),
            };
            let answers = host.sidecar_answers();
            answers.answer_request(&engine, frame, &codepuppy_engine::SidecarInbound::CloudCall(request)).unwrap();
        }
        drop(host);

        let (host, _) = application("gone-2", connected_store(&cloud, folder_store(&store.0), clock()));
        let mut window = open_customization_window(&host);
        assert_eq!(cloud.bodies(CLIP_JOB).len(), 1, "it is not asked about again");
        assert!(window_has_text(&window, "云端已没有这个任务的结果"));
        press_window(&mut window, "cloud-task/dismiss#0");
        assert!(host.cloud_snapshot().unwrap().pending.is_empty());
        assert!(!window_has_text(&window, "云端已没有这个任务的结果"));
    }

    #[test]
    fn i46_paid_image_missing_folder_pauses_on_tries_shows_reason_survives_restart_and_recovers() {
        let can_download = Arc::new(AtomicBool::new(false));
        let can_dl = Arc::clone(&can_download);
        let paid_generations = Arc::new(AtomicUsize::new(0));
        let paid_c = Arc::clone(&paid_generations);
        let artifact_gets = Arc::new(AtomicUsize::new(0));
        let gets_c = Arc::clone(&artifact_gets);
        let cloud = Cloud::start_exchange(move |line| {
            if line == GENERATE {
                paid_c.fetch_add(1, Ordering::SeqCst);
                return Ok((200, Vec::new(), generated(&png_digest())));
            }
            if line.starts_with("GET /v1/cloud/artifacts/") {
                gets_c.fetch_add(1, Ordering::SeqCst);
                if !can_dl.load(Ordering::SeqCst) {
                    return Err(TransportFailure::Unreachable);
                }
                return Ok((200, Vec::new(), PNG.to_vec()));
            }
            Ok((404, Vec::new(), Vec::new()))
        });
        let store_dir = Folder::new("p0-folder-away-store");
        let parent = Folder::new("p0-folder-away-parent");
        let project = parent.0.join("proj");
        use crate::application::input::tests::run_tool;
        run_tool("/bin/mkdir", &["-p", "proj"], &parent.0);
        let shared_clock = clock();

        // 1. Paid image fails initial artifact download -> unsaved paid image recorded on disk.
        let (ch1, ep1) = connected_store(&cloud, folder_store(&store_dir.0), Arc::clone(&shared_clock));
        let (host1, _) = application("p0-folder-away-1", (ch1, ep1));
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.to_str().unwrap().to_owned(),
                session_id: String::from("ses_folder_away"),
                agent: String::from("build"),
                call_id: String::from("call_folder_away"),
                message_id: String::from("msg_folder_away"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"offline drive cat","output_path":"assets/cat.png"}"#)
                .unwrap(),
        };
        let _ = host1.sidecar_answers().answer_request(
            &super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: ep1, fence: None },
            801,
            &codepuppy_engine::SidecarInbound::CloudCall(req),
        );
        assert_eq!((paid_generations.load(Ordering::SeqCst), host1.cloud_snapshot().unwrap().pending.len()), (1, 1));
        drop(host1);

        // 2. Move the destination project folder away while network is back; clock stands still!
        run_tool("/bin/mv", &["proj", "disconnected"], &parent.0);
        can_download.store(true, Ordering::SeqCst);
        artifact_gets.store(0, Ordering::SeqCst);

        let (ch2, ep2) = connected_store(&cloud, folder_store(&store_dir.0), Arc::clone(&shared_clock));
        let (host2, _) = application("p0-folder-away-2", (ch2, ep2));
        let mut rt2 = host2
            .open_window(Surface::Customization)
            .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
        let absorptions = settle_window_bounded(&mut rt2, 12);
        assert_eq!(
            rt2.state.host().pending_background_jobs(),
            0,
            "missing folder must pause on Tries instead of looping endlessly (absorptions={absorptions})"
        );
        // With the clock standing still, another wake starts zero further attempts and zero cloud requests.
        host2.on_system_wake();
        assert_eq!(settle_window_bounded(&mut rt2, 12), 0, "with clock standing still, attempts must stay at one");
        assert_eq!(
            artifact_gets.load(Ordering::SeqCst),
            0,
            "nothing may be fetched from the cloud before the folder is there"
        );
        assert!(
            window_has_text(&rt2, "磁盘没有读写成功，请重试"),
            "page must name the local disk reason while folder is away"
        );
        assert!(window_has_key(&rt2, "cloud-task/0:failure-way"), "row must offer Retry");
        assert!(window_has_key(&rt2, "cloud-task/dismiss#0"), "row must offer put-aside");
        drop((rt2, host2));

        // 3. Restart on the SAME folder while project folder is still away (clock advanced so Tries is not even needed to read persisted reason):
        let (ch3, ep3) = connected_store(&cloud, folder_store(&store_dir.0), Arc::clone(&shared_clock));
        let (host3, _) = application("p0-folder-away-3", (ch3, ep3));
        let mut rt3 = host3
            .open_window(Surface::Customization)
            .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
        let _ = settle_window_bounded(&mut rt3, 12);
        assert_eq!(rt3.state.host().pending_background_jobs(), 0);
        assert_eq!(artifact_gets.load(Ordering::SeqCst), 0);
        assert!(window_has_text(&rt3, "磁盘没有读写成功，请重试"), "after restart, row must still show its reason");

        // 4. Folder comes back and the clock goes on: saved by itself, no second charge, gone from the ledger!
        run_tool("/bin/mv", &["disconnected", "proj"], &parent.0);
        shared_clock.advance_millis(1_100);
        host3.on_system_wake();
        let _ = settle_window_bounded(&mut rt3, 12);
        assert_eq!(read(&project.join("assets/cat.png")), PNG, "saved automatically once folder returns");
        assert_eq!(paid_generations.load(Ordering::SeqCst), 1, "no second charge");
        assert_eq!(artifact_gets.load(Ordering::SeqCst), 1, "fetched once after folder returned");
        assert!(host3.cloud_snapshot().unwrap().pending.is_empty(), "gone from the ledger once saved");

        // 5. Named path that now leaves the project: failed with its reason, zero cloud fetches, kept across restart, retry & put aside.
        {
            can_download.store(false, Ordering::SeqCst);
            let sym_store = Folder::new("p0-outside-store");
            let sym_proj = Folder::new("p0-outside-proj");
            let outside = Folder::new("p0-outside-target");
            let sym_clock = clock();
            let (chs1, eps1) = connected_store(&cloud, folder_store(&sym_store.0), Arc::clone(&sym_clock));
            let (hs1, _) = application("p0-outside-1", (chs1, eps1));
            let req_out = CloudCallRequest {
                call: CloudCallContext {
                    directory: sym_proj.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_outside"),
                    agent: String::from("build"),
                    call_id: String::from("call_outside"),
                    message_id: String::from("msg_outside"),
                },
                tool: CloudCallTool::CloudImageGenerate,
                input: JsonDocument::from_json_text(r#"{"prompt":"link cat","output_path":"assets/link.png"}"#)
                    .unwrap(),
            };
            let _ = hs1.sidecar_answers().answer_request(
                &super::super::sidecar_answers::AskingEngine {
                    generation: GENERATION,
                    account_epoch: eps1,
                    fence: None,
                },
                802,
                &codepuppy_engine::SidecarInbound::CloudCall(req_out),
            );
            drop(hs1);

            run_tool("/bin/ln", &["-s", outside.0.to_str().unwrap(), "assets"], &sym_proj.0);
            can_download.store(true, Ordering::SeqCst);
            artifact_gets.store(0, Ordering::SeqCst);

            let (chs2, eps2) = connected_store(&cloud, folder_store(&sym_store.0), Arc::clone(&sym_clock));
            let (hs2, _) = application("p0-outside-2", (chs2, eps2));
            let mut rts2 = hs2
                .open_window(Surface::Customization)
                .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
            let _ = settle_window_bounded(&mut rts2, 12);
            assert_eq!(rts2.state.host().pending_background_jobs(), 0);
            assert_eq!(artifact_gets.load(Ordering::SeqCst), 0, "outside path must fetch nothing from cloud");
            assert!(window_has_text(&rts2, "结果未能保存到本机"), "failed with its reason");
            assert!(window_has_key(&rts2, "cloud-task/0:failure-way") && window_has_key(&rts2, "cloud-task/dismiss#0"));
            drop((rts2, hs2));

            let (chs3, eps3) = connected_store(&cloud, folder_store(&sym_store.0), Arc::clone(&sym_clock));
            let (hs3, _) = application("p0-outside-3", (chs3, eps3));
            let mut rts3 = hs3
                .open_window(Surface::Customization)
                .headless((1280.0, 2600.0), codepuppy_ui::host::Env::new(false, 2.0));
            let _ = settle_window_bounded(&mut rts3, 12);
            assert!(window_has_text(&rts3, "结果未能保存到本机"), "kept across restart");
            press_window(&mut rts3, "cloud-task/0:failure-way");
            let _ = settle_window_bounded(&mut rts3, 12);
            assert_eq!(artifact_gets.load(Ordering::SeqCst), 0, "retry while still outside fetches nothing");
            press_window(&mut rts3, "cloud-task/dismiss#0");
            assert!(hs3.cloud_snapshot().unwrap().pending.is_empty(), "put aside clears it");
        }
    }

    #[test]
    fn i46_background_tick_and_retry_button_during_engine_image_delivery_start_no_second_fetch() {
        let dl_gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let dg = Arc::clone(&dl_gate);
        let paid_generations = Arc::new(AtomicUsize::new(0));
        let paid_c = Arc::clone(&paid_generations);
        let artifact_gets = Arc::new(AtomicUsize::new(0));
        let gets_c = Arc::clone(&artifact_gets);
        let cloud = Cloud::start(move |line| {
            if line == GENERATE {
                paid_c.fetch_add(1, Ordering::SeqCst);
                return (200, generated(&png_digest()));
            }
            if line.starts_with("GET /v1/cloud/artifacts/") {
                let n = gets_c.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    let (lock, cv) = &*dg;
                    let mut st = lock.lock().unwrap();
                    st.0 = true;
                    cv.notify_all();
                    let (next, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.1).unwrap();
                    assert!(next.1, "engine artifact download gate timed out");
                }
                return (200, PNG.to_vec());
            }
            (404, Vec::new())
        });
        let store_dir = Folder::new("p0-one-delivery-store");
        let project = Folder::new("p0-one-delivery-proj");
        let (ch, ep) = connected_store(&cloud, folder_store(&store_dir.0), clock());
        let (host, _) = application("p0-one-delivery-app", (ch, ep));
        let answers = host.sidecar_answers();
        let engine =
            super::super::sidecar_answers::AskingEngine { generation: GENERATION, account_epoch: ep, fence: None };
        let req = CloudCallRequest {
            call: CloudCallContext {
                directory: project.0.to_str().unwrap().to_owned(),
                session_id: String::from("ses_one_delivery"),
                agent: String::from("build"),
                call_id: String::from("call_one_delivery"),
                message_id: String::from("msg_one_delivery"),
            },
            tool: CloudCallTool::CloudImageGenerate,
            input: JsonDocument::from_json_text(r#"{"prompt":"single delivery","output_path":"assets/once.png"}"#)
                .unwrap(),
        };
        let (a_c, e_c) = (answers, engine);
        let t_engine = std::thread::spawn(move || {
            a_c.answer_request(&e_c, 811, &codepuppy_engine::SidecarInbound::CloudCall(req))
        });
        {
            let (lock, cv) = &*dl_gate;
            let st = lock.lock().unwrap();
            let (st, _) = cv.wait_timeout_while(st, COMES_WITHIN, |s| !s.0).unwrap();
            assert!(st.0, "engine never entered artifact download");
        }

        // Engine's own delivery is mid-fetch (`Answered`, unsaved): trigger background ticks & Retry button!
        let mut rt = open_customization_window(&host);
        host.on_system_wake();
        settle_customization_window(&mut rt);
        assert!(window_has_key(&rt, "cloud-task/0:failure-way"), "Retry button is shown for unsaved image");
        press_window(&mut rt, "cloud-task/0:failure-way");
        let gets_during_engine_delivery = artifact_gets.load(Ordering::SeqCst);

        // Release engine's delivery before asserting so `t_engine` always joins cleanly even when RED.
        {
            let (lock, cv) = &*dl_gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        let engine_reply = t_engine.join().unwrap();
        assert!(matches!(engine_reply, Some(codepuppy_engine::HostReply::CloudCall(CloudCallReply::Succeeded { .. }))));
        assert_eq!(
            gets_during_engine_delivery, 1,
            "background tick and Retry button during engine's own delivery must start NO second fetch"
        );
        assert_eq!(artifact_gets.load(Ordering::SeqCst), 1);
        assert_eq!(paid_generations.load(Ordering::SeqCst), 1);
        assert_eq!(read(&project.0.join("assets/once.png")), PNG);
    }

    #[test]
    fn pressing_dismiss_on_a_stale_cloud_task_row_never_puts_aside_another_task() {
        let next_job = AtomicUsize::new(0);
        let cloud = Cloud::start(move |line| match line {
            DISPATCH => {
                let n = next_job.fetch_add(1, Ordering::SeqCst) + 1;
                let body = serde_json::json!({
                    "job_id": format!("job_gone_{n}"),
                    "status": "queued",
                });
                (202, serde_json::to_vec(&body).unwrap())
            }
            _ => (404, Vec::new()),
        });
        let store = Folder::new("stale-dismiss-store");
        let (connected, epoch) = connected_store(&cloud, folder_store(&store.0), clock());
        let (host, _) = application("stale-dismiss-1", (connected, epoch));
        let engine = super::super::sidecar_answers::AskingEngine {
            generation: EngineGeneration::new(1),
            account_epoch: epoch,
            fence: None,
        };
        let answers = host.sidecar_answers();
        for (frame, tool, input) in [
            (1, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#),
            (2, CloudCallTool::CloudStatus, r#"{"job_id":"job_gone_1"}"#),
            (3, CloudCallTool::CloudDispatch, r#"{"kind":"research"}"#),
            (4, CloudCallTool::CloudStatus, r#"{"job_id":"job_gone_2"}"#),
        ] {
            let request = CloudCallRequest {
                call: CloudCallContext {
                    directory: store.0.to_str().unwrap().to_owned(),
                    session_id: String::from("ses_stale_dismiss"),
                    agent: String::from("build"),
                    call_id: format!("call_{frame}"),
                    message_id: String::from("msg_1"),
                },
                tool,
                input: JsonDocument::from_json_text(input).unwrap(),
            };
            answers.answer_request(&engine, frame, &codepuppy_engine::SidecarInbound::CloudCall(request)).unwrap();
        }
        drop(host);

        let (host, _) = application("stale-dismiss-2", connected_store(&cloud, folder_store(&store.0), clock()));
        let mut w1 = open_customization_window(&host);
        let mut w2 = open_customization_window(&host);
        let w2_id = w2.state.window();
        let before: Vec<_> = host.cloud_snapshot().unwrap().pending.into_iter().map(|run| run.request_id).collect();
        assert_eq!(before.len(), 2, "both undelivered paid tasks start shown");

        // Window 1 clears row 0 (the first task); before Window 2 redraws, Window 2 clicks its drawn row 0.
        press_window(&mut w1, "cloud-task/dismiss#0");
        let after_first: Vec<_> =
            host.cloud_snapshot().unwrap().pending.into_iter().map(|run| run.request_id).collect();
        assert_eq!(after_first.len(), 1);
        let surviving = after_first[0].clone();

        host.customization_intent(w2_id, UiIntent::Choose { listbox: "cloud-task/dismiss", index: 0 }).unwrap();
        let after_stale_press: Vec<_> =
            host.cloud_snapshot().unwrap().pending.into_iter().map(|run| run.request_id).collect();
        let _ = &mut w2;
        assert_eq!(after_stale_press, vec![surviving]);
    }
}
