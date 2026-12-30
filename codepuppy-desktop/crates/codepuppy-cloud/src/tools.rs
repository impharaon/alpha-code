//! The ten first-party cloud tools (ADR-055#cloud; `CLOUD_NATIVE_TOOLS` in
//! `packages/schema/src/codepuppy-cloud-tools.ts`) and the only request shape they leave the
//! domain in. A first-party call is a [`DirectCloudHttpRequest`] carrying its account epoch,
//! request id, credential purpose and, when it mutates, an idempotency key derived from the
//! request id. No type here describes an MCP server, so there is no path to register one.

use std::collections::BTreeSet;
use std::fmt;

use codepuppy_contracts::entities::{
    AccountEpoch, AutomationId, CloudAuthMode, CloudJobId, CloudScheduleId, IdError, ProjectId, RequestId,
};
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};

use crate::chosen_files;
use crate::envelope;
use crate::limits::CheckedLimits;
use crate::tasks::{PreparedTask, TaskOrder};
use crate::video_archive::{ClipRequest, VideoSource};
use crate::{DomainError, limits::PayloadRejection};

/// A first-party cloud tool. Serialised as its model-visible tool name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FirstPartyCloudTool {
    #[serde(rename = "cloud_web_search")]
    WebSearch,
    #[serde(rename = "cloud_web_fetch")]
    WebFetch,
    #[serde(rename = "cloud_vision")]
    Vision,
    #[serde(rename = "cloud_image_generate")]
    ImageGenerate,
    #[serde(rename = "cloud_decide")]
    Decide,
    #[serde(rename = "cloud_account_status")]
    AccountStatus,
    #[serde(rename = "cloud_dispatch")]
    Dispatch,
    #[serde(rename = "cloud_status")]
    Status,
    #[serde(rename = "cloud_cancel")]
    Cancel,
    #[serde(rename = "cloud_video_understand")]
    VideoUnderstand,
}

impl FirstPartyCloudTool {
    /// All ten tools: six synchronous, then the four asynchronous and video tools.
    pub const ALL: [FirstPartyCloudTool; 10] = [
        Self::WebSearch,
        Self::WebFetch,
        Self::Vision,
        Self::ImageGenerate,
        Self::Decide,
        Self::AccountStatus,
        Self::Dispatch,
        Self::Status,
        Self::Cancel,
        Self::VideoUnderstand,
    ];

    /// The model-visible tool name.
    pub const fn tool_name(self) -> &'static str {
        match self {
            Self::WebSearch => "cloud_web_search",
            Self::WebFetch => "cloud_web_fetch",
            Self::Vision => "cloud_vision",
            Self::ImageGenerate => "cloud_image_generate",
            Self::Decide => "cloud_decide",
            Self::AccountStatus => "cloud_account_status",
            Self::Dispatch => "cloud_dispatch",
            Self::Status => "cloud_status",
            Self::Cancel => "cloud_cancel",
            Self::VideoUnderstand => "cloud_video_understand",
        }
    }

    /// The tool named `name`, if it is first-party.
    pub fn from_tool_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.tool_name() == name)
    }

    /// Free read-only status queries (`CLOUD_READ_ONLY_TOOLS`).
    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::AccountStatus | Self::Status)
    }

    /// Calls that are charged and therefore go through the pending-runs ledger.
    pub const fn is_billable(self) -> bool {
        !matches!(self, Self::AccountStatus | Self::Status | Self::Cancel)
    }

    /// Calls the cloud accepts as a job and finishes later.
    pub const fn is_async_job(self) -> bool {
        matches!(self, Self::Dispatch | Self::VideoUnderstand)
    }

    /// Calls addressed to an existing job.
    pub const fn targets_job(self) -> bool {
        matches!(self, Self::Status | Self::Cancel)
    }

    /// The route the tool is sent on.
    pub const fn route(self) -> CloudRoute {
        match self {
            Self::WebSearch => CloudRoute::WebSearch,
            Self::WebFetch => CloudRoute::WebFetch,
            Self::Vision => CloudRoute::Vision,
            Self::ImageGenerate => CloudRoute::ImageGenerate,
            Self::Decide => CloudRoute::Decide,
            Self::AccountStatus => CloudRoute::AccountStatus,
            Self::Dispatch => CloudRoute::JobDispatch,
            Self::Status => CloudRoute::JobStatus,
            Self::Cancel => CloudRoute::JobCancel,
            Self::VideoUnderstand => CloudRoute::VideoUnderstand,
        }
    }
}

/// HTTP method of a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
    Patch,
    Delete,
}

/// Which locked size limit a request body is held to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PayloadClass {
    /// Status, cancel and other small control requests.
    Control,
    /// Synchronous tool requests.
    NonStreaming,
    /// A cloud job envelope with its input.
    ServiceEnvelope,
    /// A chat archive turn's JSON part.
    ArchiveTurn,
}

/// Every direct HTTP cloud route the desktop sends. The adapter maps each to its URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudRoute {
    WebSearch,
    WebFetch,
    Vision,
    ImageGenerate,
    Decide,
    AccountStatus,
    JobDispatch,
    JobStatus,
    JobCancel,
    VideoUnderstand,
    ArchiveTurn,
    ArchiveKeywords,
    WalletTicket,
    LedgerPage,
    /// What the account has, for display.
    AccountOverview,
    /// The schedules the cloud keeps for the account.
    Schedules,
    ScheduleMake,
    ScheduleChange,
    ScheduleEnd,
    /// The jobs those schedules started.
    FiredJobs,
    /// What became of every time one of them was due.
    ScheduleRuns,
    /// What a job made.
    JobFiles,
    /// The permit for files the user agreed to send. Whatever sends them asks for it itself.
    UploadPermit,
}

impl CloudRoute {
    pub const fn method(self) -> HttpMethod {
        match self {
            Self::AccountStatus
            | Self::JobStatus
            | Self::ArchiveKeywords
            | Self::LedgerPage
            | Self::AccountOverview
            | Self::Schedules
            | Self::FiredJobs
            | Self::ScheduleRuns
            | Self::JobFiles => HttpMethod::Get,
            Self::ScheduleChange => HttpMethod::Patch,
            Self::ScheduleEnd => HttpMethod::Delete,
            _ => HttpMethod::Post,
        }
    }

    /// The only credential purpose the route accepts. Archive routes take the archive
    /// credential and never the platform one, and the reverse.
    pub const fn required_auth(self) -> CloudAuthMode {
        match self {
            Self::ArchiveTurn | Self::ArchiveKeywords => CloudAuthMode::ArchiveAccess,
            _ => CloudAuthMode::PlatformAccess,
        }
    }

    pub const fn payload_class(self) -> PayloadClass {
        match self {
            Self::WebSearch | Self::WebFetch | Self::Vision | Self::ImageGenerate | Self::Decide => {
                PayloadClass::NonStreaming
            }
            Self::VideoUnderstand => PayloadClass::NonStreaming,
            Self::JobDispatch | Self::ScheduleMake | Self::ScheduleChange => PayloadClass::ServiceEnvelope,
            Self::ArchiveTurn => PayloadClass::ArchiveTurn,
            Self::AccountStatus
            | Self::JobStatus
            | Self::JobCancel
            | Self::ArchiveKeywords
            | Self::WalletTicket
            | Self::LedgerPage
            | Self::AccountOverview
            | Self::Schedules
            | Self::ScheduleEnd
            | Self::FiredJobs
            | Self::ScheduleRuns
            | Self::JobFiles
            | Self::UploadPermit => PayloadClass::Control,
        }
    }

    /// True when sending has an effect on the server; such requests carry an idempotency key.
    pub const fn mutating(self) -> bool {
        !matches!(self.method(), HttpMethod::Get)
    }
}

/// Server-side deduplication key: `cp-` followed by the full SHA-256 of the request id.
/// Every resend of one request carries the same key; a new intent mints a new request id.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// The key of `request`.
    pub fn for_request(request: &RequestId) -> Self {
        Self::of(request.as_str())
    }

    /// The key every attempt to have the cloud start `automation` goes under.
    pub fn for_automation(automation: &AutomationId) -> Self {
        Self::of(automation.as_str())
    }

    pub(crate) fn of(id: &str) -> Self {
        Self(format!("cp-{}", Sha256Digest::hash_bytes(id.as_bytes()).to_hex()))
    }

    /// Accepts the `[A-Za-z0-9._-]{8,128}` form the platform requires.
    pub fn parse(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if !(8..=128).contains(&value.len()) {
            return Err(IdError::Malformed);
        }
        if value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')) {
            Ok(Self(value))
        } else {
            Err(IdError::Malformed)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<IdempotencyKey> for String {
    fn from(value: IdempotencyKey) -> Self {
        value.0
    }
}

impl fmt::Debug for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IdempotencyKey({:?})", self.0)
    }
}

/// A local file a request uploads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadIntent {
    pub digest: Sha256Digest,
    pub byte_size: u64,
}

impl UploadIntent {
    /// Refuses `bytes` that are no longer the file this upload was planned and agreed for.
    pub fn verify(&self, bytes: &[u8]) -> Result<(), DomainError> {
        let same_size = u64::try_from(bytes.len()).is_ok_and(|size| size == self.byte_size);
        if same_size && Sha256Digest::hash_bytes(bytes) == self.digest {
            Ok(())
        } else {
            Err(DomainError::UploadChanged)
        }
    }
}

/// What the user agreed to send to the cloud: single files by digest, and the projects whose tasks
/// may be dispatched (ADR-021#data). Each consent is bound to one account epoch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UploadConsentLedger {
    granted: BTreeSet<(AccountEpoch, Sha256Digest)>,
    projects: BTreeSet<(AccountEpoch, ProjectId)>,
}

impl UploadConsentLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that the user agreed to upload the file `digest` under `epoch`.
    pub fn grant(&mut self, epoch: AccountEpoch, digest: Sha256Digest) {
        self.granted.insert((epoch, digest));
    }

    /// Records that the user agreed to dispatch tasks of `project` under `epoch`.
    pub fn grant_project(&mut self, epoch: AccountEpoch, project: ProjectId) {
        self.projects.insert((epoch, project));
    }

    /// The user sends `task`. What it has of a project they chose with the folder of that project, and with that press they
    /// agreed for the project, under the account the task is of. Nobody asks them beside it. Returns all they agreed to by
    /// then, which is what the task is sent with.
    pub fn agree(&mut self, task: &PreparedTask) -> Self {
        if let Some(project) = task.project() {
            self.grant_project(task.epoch(), project.clone());
        }
        self.clone()
    }

    /// Forgets every consent given under another epoch.
    pub fn retain_epoch(&mut self, epoch: AccountEpoch) {
        self.granted.retain(|(granted, _)| *granted == epoch);
        self.projects.retain(|(granted, _)| *granted == epoch);
    }

    pub fn covers(&self, epoch: AccountEpoch, digest: &Sha256Digest) -> bool {
        self.granted.contains(&(epoch, *digest))
    }

    pub fn covers_project(&self, epoch: AccountEpoch, project: &ProjectId) -> bool {
        self.projects.contains(&(epoch, project.clone()))
    }
}

/// One call of a first-party tool as the extension hands it to the domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudToolCall {
    pub tool: FirstPartyCloudTool,
    /// The typed request document, already serialised.
    pub body: Vec<u8>,
    /// Local files the call uploads.
    pub uploads: Vec<UploadIntent>,
    /// The job a status or cancel call addresses.
    pub job: Option<CloudJobId>,
    /// The video a video understanding call is about; its digest is one of `uploads`.
    pub video: Option<VideoSource>,
    /// The task has files the user chose. No model says so of its own.
    pub has_files: bool,
    /// The clip a model asks about, as it named it. It is not sent: the host reads the file and
    /// [`Self::with_clip`] puts it into the call.
    pub clip: Option<ClipRequest>,
    /// The wall-clock budget a dispatched job asks for.
    pub wall_clock_s: Option<u64>,
    /// The project the user explicitly dispatches a task of; its first dispatch needs consent.
    pub project: Option<ProjectId>,
    /// The kind of work an account status call asks the admission of.
    pub task: Option<String>,
    /// Where in the session's project the caller wants the generated image. It is not sent: the host
    /// checks it before the call leaves, and writes the file.
    pub save_to: Option<String>,
    /// Content of the file that stands there as the call begins. It is not sent.
    pub save_over: Option<Sha256Digest>,
    /// Where what a dispatched task makes belongs. It is not sent: the ledger keeps it with the run.
    pub order: Option<TaskOrder>,
    /// Stable digest identifying the caller's operation scope (e.g. automatic vision turn + picture),
    /// so repeating the same unresolved paid call reconciles or stays unknown instead of paying twice.
    pub caller: Option<Sha256Digest>,
}

impl CloudToolCall {
    /// A call with only a body.
    pub fn new(tool: FirstPartyCloudTool, body: impl Into<Vec<u8>>) -> Self {
        Self {
            tool,
            body: body.into(),
            uploads: Vec::new(),
            job: None,
            video: None,
            has_files: false,
            clip: None,
            wall_clock_s: None,
            project: None,
            task: None,
            save_to: None,
            save_over: None,
            order: None,
            caller: None,
        }
    }

    fn well_formed(&self) -> bool {
        let job_ok = self.tool.targets_job() == self.job.is_some();
        let video_ok = match (&self.video, self.tool) {
            (Some(video), FirstPartyCloudTool::VideoUnderstand) => {
                self.uploads.iter().any(|upload| upload.digest == video.digest)
            }
            (None, FirstPartyCloudTool::VideoUnderstand) => false,
            (Some(_), _) => false,
            (None, _) => true,
        };
        let dispatches = self.tool == FirstPartyCloudTool::Dispatch;
        let order_ok = self.order.is_none()
            || dispatches
            || (self.tool == FirstPartyCloudTool::ImageGenerate
                && self.order.as_ref().is_some_and(|o| o.kind.is_none() && o.session.is_none()));
        let dispatch_ok = dispatches || (self.wall_clock_s.is_none() && self.project.is_none() && !self.has_files);
        let task_ok = self.task.is_none() || self.tool == FirstPartyCloudTool::AccountStatus;
        let save_ok = self.save_to.is_none() || self.tool == FirstPartyCloudTool::ImageGenerate;
        job_ok && video_ok && dispatch_ok && order_ok && task_ok && save_ok
    }
}

/// The only shape a first-party cloud request leaves the domain in. Fields are read-only;
/// only a [`CloudRequestPlanner`] builds one, after the limits, consent and credential checks.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectCloudHttpRequest {
    epoch: AccountEpoch,
    request_id: RequestId,
    auth: CloudAuthMode,
    idempotency_key: Option<IdempotencyKey>,
    route: CloudRoute,
    tool: Option<FirstPartyCloudTool>,
    job: Option<CloudJobId>,
    schedule: Option<CloudScheduleId>,
    query: Vec<(&'static str, String)>,
    body: Vec<u8>,
    uploads: Vec<UploadIntent>,
    agreed: Option<String>,
}

impl DirectCloudHttpRequest {
    /// The same for `schedule`, on a route that is about one.
    pub(crate) fn about(self, schedule: CloudScheduleId) -> Self {
        Self { schedule: Some(schedule), ..self }
    }

    pub const fn epoch(&self) -> AccountEpoch {
        self.epoch
    }

    pub const fn request_id(&self) -> &RequestId {
        &self.request_id
    }

    pub const fn auth(&self) -> CloudAuthMode {
        self.auth
    }

    pub const fn idempotency_key(&self) -> Option<&IdempotencyKey> {
        self.idempotency_key.as_ref()
    }

    pub const fn route(&self) -> CloudRoute {
        self.route
    }

    pub const fn method(&self) -> HttpMethod {
        self.route.method()
    }

    pub const fn tool(&self) -> Option<FirstPartyCloudTool> {
        self.tool
    }

    pub const fn job(&self) -> Option<&CloudJobId> {
        self.job.as_ref()
    }

    pub const fn schedule(&self) -> Option<&CloudScheduleId> {
        self.schedule.as_ref()
    }

    pub fn query(&self) -> &[(&'static str, String)] {
        &self.query
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn uploads(&self) -> &[UploadIntent] {
        &self.uploads
    }

    /// The list of files the user had to agree to. The request goes with a permit for exactly this text.
    pub fn agreed(&self) -> Option<&str> {
        self.agreed.as_deref()
    }
}

impl fmt::Debug for DirectCloudHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectCloudHttpRequest")
            .field("epoch", &self.epoch)
            .field("request_id", &self.request_id)
            .field("auth", &self.auth)
            .field("idempotency_key", &self.idempotency_key)
            .field("route", &self.route)
            .field("tool", &self.tool)
            .field("job", &self.job)
            .field("schedule", &self.schedule)
            .field("query", &self.query)
            .field("body_bytes", &self.body.len())
            .field("uploads", &self.uploads.len())
            .field("is_agreed", &self.agreed.is_some())
            .finish()
    }
}

/// What a request should be; validated by [`CloudRequestPlanner::plan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestSpec {
    pub epoch: AccountEpoch,
    pub request_id: RequestId,
    pub route: CloudRoute,
    pub auth: CloudAuthMode,
    pub tool: Option<FirstPartyCloudTool>,
    pub job: Option<CloudJobId>,
    pub query: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub uploads: Vec<UploadIntent>,
}

/// Builds requests from checked limits and the user's upload consents.
#[derive(Clone, Copy, Debug)]
pub struct CloudRequestPlanner<'a> {
    limits: &'a CheckedLimits,
    consents: &'a UploadConsentLedger,
}

impl<'a> CloudRequestPlanner<'a> {
    pub const fn new(limits: &'a CheckedLimits, consents: &'a UploadConsentLedger) -> Self {
        Self { limits, consents }
    }

    pub const fn limits(&self) -> &'a CheckedLimits {
        self.limits
    }

    /// Plans one tool call under `epoch` as request `request_id`. Tools always use the
    /// platform credential. A dispatched task is checked and completed here, so none leaves
    /// without the ADR-021 checks.
    pub fn plan_tool_call(
        &self,
        epoch: AccountEpoch,
        request_id: RequestId,
        call: &CloudToolCall,
    ) -> Result<DirectCloudHttpRequest, DomainError> {
        if !call.well_formed() {
            return Err(DomainError::InvalidCall);
        }
        if let Some(seconds) = call.wall_clock_s {
            self.limits.check_job_wall_clock(seconds)?;
        }
        if call.project.as_ref().is_some_and(|project| !self.consents.covers_project(epoch, project)) {
            return Err(DomainError::ProjectConsentMissing);
        }
        let body = if call.tool == FirstPartyCloudTool::Dispatch {
            envelope::seal(&call.body, &IdempotencyKey::for_request(&request_id), call.has_files)?
        } else {
            call.body.clone()
        };
        let agreed = call.has_files.then(|| chosen_files::agreed(&call.body)).flatten();
        let request = self.plan(RequestSpec {
            epoch,
            request_id,
            route: call.tool.route(),
            auth: CloudAuthMode::PlatformAccess,
            tool: Some(call.tool),
            job: call.job.clone(),
            query: call.task.iter().map(|task| ("task", task.clone())).collect(),
            body,
            uploads: call.uploads.clone(),
        })?;
        Ok(DirectCloudHttpRequest { agreed, ..request })
    }

    /// Plans the question what the account of `epoch` has: its balance, its plan and its usage.
    pub fn plan_account_overview(
        &self,
        epoch: AccountEpoch,
        request_id: RequestId,
    ) -> Result<DirectCloudHttpRequest, DomainError> {
        self.plan(RequestSpec {
            epoch,
            request_id,
            route: CloudRoute::AccountOverview,
            auth: CloudAuthMode::PlatformAccess,
            tool: None,
            job: None,
            query: Vec::new(),
            body: Vec::new(),
            uploads: Vec::new(),
        })
    }

    /// The credential, payload size and upload consent checks every request passes, in order.
    pub(crate) fn plan(&self, spec: RequestSpec) -> Result<DirectCloudHttpRequest, DomainError> {
        let required = spec.route.required_auth();
        if spec.auth != required {
            return Err(DomainError::AuthModeMismatch { route: spec.route, required, given: spec.auth });
        }
        let bytes = u64::try_from(spec.body.len())
            .map_err(|_| PayloadRejection::PayloadTooLarge { limit: 0, actual: u64::MAX })?;
        self.limits.check_payload(spec.route.payload_class(), bytes)?;
        if spec.uploads.iter().any(|upload| !self.consents.covers(spec.epoch, &upload.digest)) {
            return Err(DomainError::UploadConsentMissing);
        }
        let idempotency_key = spec.route.mutating().then(|| IdempotencyKey::for_request(&spec.request_id));
        Ok(DirectCloudHttpRequest {
            epoch: spec.epoch,
            request_id: spec.request_id,
            auth: spec.auth,
            idempotency_key,
            route: spec.route,
            tool: spec.tool,
            job: spec.job,
            schedule: None,
            query: spec.query,
            body: spec.body,
            uploads: spec.uploads,
            agreed: None,
        })
    }
}
