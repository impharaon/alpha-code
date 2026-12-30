//! Family 4: what the document tools of the engine ask their host and hear from it. The bodies are the TypeScript
//! ones (`packages/util/src/codepuppy-document.ts`); every one of them names the generation of its engine as a
//! number beside the envelope's own.

use std::path::Path;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use super::connectors::ConnectorLaunchFailure;
use super::{PinnedFileKey, WireError};

fn is_absolute(path: &str) -> bool {
    Path::new(path).is_absolute() && !path.contains('\0')
}

/// Whether `id` can name a record in a folder (`documentRecordId`).
fn is_record_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn positive(page: u64) -> bool {
    page > 0
}

const fn valid(whole: bool, what: &'static str) -> Result<(), WireError> {
    if whole { Ok(()) } else { Err(WireError::InvalidField(what)) }
}

fn same_generation(named: u64, generation: EngineGeneration) -> Result<(), WireError> {
    valid(named == generation.get(), "sidecarGeneration")
}

// ── what is spoken of ────────────────────────────────────────────────────────────────────────

/// Where a chat works, as the engine names it (`Location.Ref`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DocumentPlace {
    pub directory: String,
    #[serde(rename = "workspaceID", default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

impl DocumentPlace {
    fn check(&self) -> Result<(), WireError> {
        let named = self.workspace.as_ref().is_none_or(|workspace| !workspace.is_empty());
        valid(is_absolute(&self.directory) && named, "document location")
    }
}

/// The chat that asks (`DocumentCaller`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentCaller {
    pub location: DocumentPlace,
    #[serde(rename = "sessionID")]
    pub session: String,
}

impl DocumentCaller {
    fn check(&self) -> Result<(), WireError> {
        self.location.check()?;
        valid(!self.session.is_empty(), "document session")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentKind {
    Docx,
    Xlsx,
    Pptx,
    Pdf,
    Html,
    Design,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentViewport {
    pub width: u32,
    pub height: u32,
}

/// A document the pages of which are wanted as pictures (`RenderRequest`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentRenderRequest {
    pub kind: DocumentKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<DocumentViewport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_path: Option<String>,
}

impl DocumentRenderRequest {
    pub fn check(&self) -> Result<(), WireError> {
        let maybe_absolute = |path: &Option<String>| path.as_deref().is_none_or(is_absolute);
        let follows = matches!(self.kind, DocumentKind::Docx | DocumentKind::Pptx);
        let whole = is_absolute(&self.path)
            && maybe_absolute(&self.output_path)
            && self.output_path.is_some() == (self.kind == DocumentKind::Design)
            && maybe_absolute(&self.template_path)
            && (self.template_path.is_none() || follows)
            && self.dpi.as_ref().and_then(Number::as_f64).is_none_or(|dpi| dpi > 0.0)
            && self.viewport.is_none_or(|viewport| viewport.width > 0 && viewport.height > 0);
        valid(whole, "document render request")
    }
}

/// A document and what was made of it, by their content (`DocumentArtifactRecord`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentArtifact {
    pub check_id: String,
    pub kind: DocumentKind,
    pub source_path: String,
    pub source_sha256: Sha256Digest,
    pub artifact_path: String,
    pub artifact_sha256: Sha256Digest,
}

impl DocumentArtifact {
    pub fn check(&self) -> Result<(), WireError> {
        let whole = !self.check_id.is_empty() && is_absolute(&self.source_path) && is_absolute(&self.artifact_path);
        valid(whole, "document artifact")
    }
}

/// Something about a page of a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentIssue {
    pub page: u64,
    pub detail: String,
}

/// A page nobody looked at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninspectedPage {
    pub page: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaError {
    pub sheet: String,
    pub cell: String,
    pub formula: String,
    pub error: String,
}

/// What came out as a sheet was calculated anew.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormulaCheck {
    pub recalculation_id: String,
    pub errors: Vec<FormulaError>,
}

/// What the model says it saw on the pages of a document (`DocumentCheckReport`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCheckReport {
    pub check_id: String,
    pub render_id: String,
    /// 0, or 1 for the one correction.
    pub revision: u8,
    #[serde(rename = "final")]
    pub is_final: bool,
    pub inspected_pages: Vec<u64>,
    pub uninspected: Vec<UninspectedPage>,
    pub observations: Vec<DocumentIssue>,
    pub fixes: Vec<String>,
    pub remaining: Vec<DocumentIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula_check: Option<FormulaCheck>,
}

impl DocumentCheckReport {
    pub fn check(&self) -> Result<(), WireError> {
        let issues = self.observations.iter().chain(&self.remaining).map(|issue| issue.page);
        let pages = self.inspected_pages.iter().copied().chain(self.uninspected.iter().map(|page| page.page));
        let named = |formula: &FormulaCheck| is_record_id(&formula.recalculation_id);
        let whole = is_record_id(&self.check_id)
            && is_record_id(&self.render_id)
            && self.revision <= 1
            && issues.chain(pages).all(positive)
            && self.formula_check.as_ref().is_none_or(named);
        valid(whole, "document check report")
    }
}

/// How far a check is that waits for the office program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeferredCheckState {
    WaitingRuntime,
    /// The engine was told, and has not said yet that it goes on with it.
    Admitting,
    Admitted,
    Complete,
}

/// A document that was finished before it could be looked at, and is looked at later (`DeferredDocumentCheck`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeferredDocumentCheck {
    pub id: String,
    pub location: DocumentPlace,
    #[serde(rename = "sessionID")]
    pub session: String,
    /// The message the engine puts into the chat then. It is the same however often it is told.
    #[serde(rename = "notificationID")]
    pub notification: String,
    pub request: DocumentRenderRequest,
    pub source_sha256: Sha256Digest,
    pub artifact: DocumentArtifact,
    pub revision: u8,
    pub state: DeferredCheckState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<DocumentCheckReport>,
}

impl DeferredDocumentCheck {
    pub fn caller(&self) -> DocumentCaller {
        DocumentCaller { location: self.location.clone(), session: self.session.clone() }
    }

    pub fn check(&self) -> Result<(), WireError> {
        self.caller().check()?;
        self.request.check()?;
        self.artifact.check()?;
        self.report.as_ref().map(DocumentCheckReport::check).transpose()?;
        let whole = is_record_id(&self.id) && !self.notification.is_empty() && self.revision <= 1;
        valid(whole, "deferred document check")
    }

    /// The same as it is kept until the office program is there.
    #[must_use]
    pub fn kept(&self) -> Self {
        self.becomes(DeferredCheckState::WaitingRuntime)
    }

    /// Whether its chat is still to hear of it. One that was told and said nothing may have gone before it could.
    pub const fn is_to_be_told(&self) -> bool {
        matches!(self.state, DeferredCheckState::WaitingRuntime | DeferredCheckState::Admitting)
    }

    /// The same as its chat is told of it.
    #[must_use]
    pub fn told(&self) -> Self {
        self.becomes(DeferredCheckState::Admitting)
    }

    /// Whether an answer of the engine is about it.
    pub const fn awaits_admission(&self) -> bool {
        matches!(self.state, DeferredCheckState::Admitting)
    }

    /// What becomes of it as the engine says `admission` to it. It is over where nobody can look at it any more: the chat
    /// is gone, and with it whoever wanted to know, or the document is, which `is_there` says. `None` where it stays as
    /// it is: the chat has another message under the name of this one.
    pub fn after(&self, admission: &CheckAdmission, is_there: impl FnOnce() -> bool) -> Option<Self> {
        if !self.awaits_admission() {
            return None;
        }
        let state = match admission {
            CheckAdmission::SessionMissing { .. } => DeferredCheckState::Complete,
            CheckAdmission::Admitted { notification, .. } if *notification == self.notification => {
                if is_there() {
                    DeferredCheckState::Admitted
                } else {
                    DeferredCheckState::Complete
                }
            }
            CheckAdmission::Admitted { .. } | CheckAdmission::Conflict { .. } => return None,
        };
        Some(self.becomes(state))
    }

    /// The same once the model said in `report` what it saw. It is over with the last one.
    #[must_use]
    pub fn reported(&self, report: DocumentCheckReport) -> Self {
        let state = if report.is_final { DeferredCheckState::Complete } else { self.state };
        Self { report: Some(report), ..self.becomes(state) }
    }

    fn becomes(&self, state: DeferredCheckState) -> Self {
        Self { state, ..self.clone() }
    }
}

/// What is done to have the office program there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentRuntimeStage {
    Download,
    Extract,
    Verify,
}

/// Whether the office program that draws and calculates documents is there (`DocumentRuntimeState`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "lowercase")]
pub enum DocumentRuntimeState {
    Preparing {
        stage: DocumentRuntimeStage,
        #[serde(skip_serializing_if = "Option::is_none")]
        received: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
    },
    Ready {
        version: String,
        executable: String,
    },
    Failed {
        failure: ConnectorLaunchFailure,
    },
}

impl DocumentRuntimeState {
    pub const fn preparing(stage: DocumentRuntimeStage) -> Self {
        Self::Preparing { stage, received: None, total: None }
    }

    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// One attempt to have an office program tried out in the fence of the engine (`DocumentRuntimeVerifyRef`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeTrialRef {
    pub task_id: String,
    pub sidecar_generation: u64,
    pub registration_id: String,
    pub location: DocumentPlace,
    pub pin_id: PinnedFileKey,
    pub pin_sha256: Sha256Digest,
}

/// Which program is tried out, and where (`DocumentRuntimeVerifyTask`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeTrial {
    pub reference: OfficeTrialRef,
    pub runtime_root: String,
    pub job_root: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OfficeTrialFault {
    Spawn,
    Conversion,
    InvalidResult,
    Timeout,
}

/// What became of it (`DocumentRuntimeVerifyReceipt`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum OfficeTrialOutcome {
    Completed {
        version: String,
        pdf_path: String,
        pdf_sha256: Sha256Digest,
        page_count: u64,
    },
    Failed {
        reason: OfficeTrialFault,
        detail: String,
        exit_code: Option<i64>,
        stderr: String,
    },
    /// Whoever was asked to stop says so, whatever the reason.
    Cancelled {},
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OfficeTrialReceipt {
    #[serde(flatten)]
    pub reference: OfficeTrialRef,
    #[serde(flatten)]
    pub outcome: OfficeTrialOutcome,
}

/// What the engine says to a check it was told of (`DocumentCheckAdmission`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum CheckAdmission {
    Admitted {
        #[serde(rename = "checkId")]
        check: String,
        #[serde(rename = "notificationID")]
        notification: String,
    },
    SessionMissing {
        #[serde(rename = "checkId")]
        check: String,
    },
    Conflict {
        #[serde(rename = "checkId")]
        check: String,
    },
}

impl CheckAdmission {
    pub fn check_id(&self) -> &str {
        let (Self::Admitted { check, .. } | Self::SessionMissing { check } | Self::Conflict { check }) = self;
        check
    }
}

// ── what the engine asks ─────────────────────────────────────────────────────────────────────

/// A page of HTML to be drawn (`DocumentHost.chromiumRender`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRender {
    pub caller: DocumentCaller,
    pub check_id: String,
    pub revision: u8,
    pub request: DocumentRenderRequest,
    pub source_sha256: Sha256Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRecord {
    pub caller: DocumentCaller,
    pub check_id: String,
    pub report: DocumentCheckReport,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserFilesQuestion {
    pub caller: DocumentCaller,
    /// A file the user may have named in the chat.
    #[serde(default)]
    pub template_path: Option<String>,
}

/// What the document tools ask (`DocumentHostRequest`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case")]
pub enum DocumentRequest {
    /// What a connector that works on sheets is told of the office program.
    PythonEnvironment {
        location: DocumentPlace,
    },
    Environment {
        caller: DocumentCaller,
    },
    #[serde(rename = "chromiumRender")]
    RenderPage {
        input: Box<PageRender>,
    },
    Defer {
        input: Box<DeferredDocumentCheck>,
    },
    #[serde(rename = "recordCheck")]
    RecordCheck {
        input: Box<CheckRecord>,
    },
    /// A folder is open, and what tries out the office program there goes by this name.
    #[serde(rename_all = "camelCase")]
    VerifyRegister {
        location: DocumentPlace,
        registration_id: String,
    },
    #[serde(rename_all = "camelCase")]
    VerifyUnregister {
        location: DocumentPlace,
        registration_id: String,
    },
    /// A folder is open whose chats go on with checks that waited.
    ReadyRegister {
        location: DocumentPlace,
    },
    ReadyUnregister {
        location: DocumentPlace,
    },
    /// The files the user gave to the chat or named in it.
    UserFiles {
        input: UserFilesQuestion,
    },
    /// Refused in words: somebody waits for an answer.
    #[serde(skip)]
    Malformed,
}

impl DocumentRequest {
    fn check(&self) -> Result<(), WireError> {
        match self {
            Self::PythonEnvironment { location }
            | Self::ReadyRegister { location }
            | Self::ReadyUnregister { location } => location.check(),
            Self::Environment { caller } => caller.check(),
            Self::RenderPage { input } => {
                input.caller.check()?;
                input.request.check()?;
                valid(is_record_id(&input.check_id) && input.revision <= 1, "document render")
            }
            Self::Defer { input } => input.check(),
            Self::RecordCheck { input } => {
                input.caller.check()?;
                input.report.check()?;
                valid(input.check_id == input.report.check_id, "document check report")
            }
            Self::VerifyRegister { location, registration_id }
            | Self::VerifyUnregister { location, registration_id } => {
                location.check()?;
                valid(is_record_id(registration_id), "document registration")
            }
            Self::UserFiles { input } => {
                input.caller.check()?;
                valid(input.template_path.as_deref().is_none_or(is_absolute), "template path")
            }
            Self::Malformed => Err(WireError::InvalidField("document request")),
        }
    }
}

/// `{ type, id, sidecarGeneration, request }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentRequestBody {
    sidecar_generation: u64,
    request: serde_json::Value,
}

impl DocumentRequestBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<DocumentRequest, WireError> {
        same_generation(self.sidecar_generation, generation)?;
        let asked = serde_json::from_value::<DocumentRequest>(self.request).ok();
        Ok(asked.filter(|asked| asked.check().is_ok()).unwrap_or(DocumentRequest::Malformed))
    }
}

/// `{ type, id, sidecarGeneration }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentCancelBody {
    sidecar_generation: u64,
}

impl DocumentCancelBody {
    pub(super) fn check(&self, generation: EngineGeneration) -> Result<(), WireError> {
        same_generation(self.sidecar_generation, generation)
    }
}

/// `{ type, receipt }`.
#[derive(Deserialize)]
pub(super) struct TrialReceiptBody {
    receipt: OfficeTrialReceipt,
}

impl TrialReceiptBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<OfficeTrialReceipt, WireError> {
        same_generation(self.receipt.reference.sidecar_generation, generation)?;
        Ok(self.receipt)
    }
}

/// `{ type, sidecarGeneration, location, admission }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CheckAdmissionBody {
    sidecar_generation: u64,
    location: DocumentPlace,
    admission: CheckAdmission,
}

impl CheckAdmissionBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<(DocumentPlace, CheckAdmission), WireError> {
        same_generation(self.sidecar_generation, generation)?;
        Ok((self.location, self.admission))
    }
}

// ── what the engine is told ──────────────────────────────────────────────────────────────────

/// Where a connector finds what counts of the office program (`DocumentPythonEnvironment`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DocumentPythonEnvironment {
    #[serde(rename = "CODEPUPPY_DOCUMENT_HOST")]
    pub host: String,
}

/// What a chat makes documents with (`DocumentEnvironment`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentEnvironment {
    pub python: String,
    pub node: String,
    pub node_modules: String,
    pub skills: String,
    pub templates: String,
    pub fonts: String,
    pub work_root: String,
    pub render_state: DocumentRuntimeState,
    pub python_environment: DocumentPythonEnvironment,
}

/// The tool of this computer that reads a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentReader {
    Word,
    Excel,
    Powerpoint,
    Pdf,
}

/// A file the user gave to a chat, or named in it (`DocumentUserFile`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "via", rename_all = "kebab-case")]
pub enum DocumentUserFile {
    Attachment {
        #[serde(rename = "messageID")]
        message: String,
        path: String,
        size: u64,
        reader: DocumentReader,
    },
    MessagePath {
        #[serde(rename = "messageID")]
        message: String,
        path: String,
    },
}

/// Why the pages of a document are not there (`RenderResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RenderFault {
    InvalidInput,
    SourceMissing,
    Runtime,
    Raster,
    SourceChanged,
    Timeout,
}

/// The answer to a [`DocumentRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentAnswer {
    Done,
    PythonEnvironment(DocumentPythonEnvironment),
    Environment(Box<DocumentEnvironment>),
    UserFiles(Vec<DocumentUserFile>),
    /// The receipt of the pictures, as it lies beside them (`RenderReceipt`).
    Rendered(Value),
    NotRendered {
        code: RenderFault,
        detail: String,
        /// What was made all the same (`DocumentArtifactRecord`).
        artifact: Option<Value>,
    },
    Failed(String),
}

#[derive(Serialize)]
#[serde(untagged)]
enum AnswerValue<'a> {
    Done(()),
    PythonEnvironment(&'a DocumentPythonEnvironment),
    Environment(&'a DocumentEnvironment),
    UserFiles(&'a [DocumentUserFile]),
    Rendered {
        status: &'static str,
        receipt: &'a Value,
    },
    NotRendered {
        status: &'static str,
        code: RenderFault,
        detail: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        artifact: Option<&'a Value>,
    },
}

/// The members of `codepuppy.document.host.reply` beside its `type` and `id`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentAnswerBody<'a> {
    sidecar_generation: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<AnswerValue<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
}

impl DocumentAnswer {
    pub(super) fn body(&self, generation: EngineGeneration) -> DocumentAnswerBody<'_> {
        let value = match self {
            Self::Done => AnswerValue::Done(()),
            Self::PythonEnvironment(environment) => AnswerValue::PythonEnvironment(environment),
            Self::Environment(environment) => AnswerValue::Environment(environment),
            Self::UserFiles(files) => AnswerValue::UserFiles(files),
            Self::Rendered(receipt) => AnswerValue::Rendered { status: "rendered", receipt },
            Self::NotRendered { code, detail, artifact } => {
                AnswerValue::NotRendered { status: "failed", code: *code, detail, artifact: artifact.as_ref() }
            }
            Self::Failed(detail) => {
                let sidecar_generation = generation.get();
                return DocumentAnswerBody { sidecar_generation, ok: false, value: None, detail: Some(detail) };
            }
        };
        DocumentAnswerBody { sidecar_generation: generation.get(), ok: true, value: Some(value), detail: None }
    }
}

/// What the engine hears of its documents without having asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentNotice {
    /// Where the office program stands; the later one has the higher `sequence`.
    RuntimeChanged { sequence: u64, state: DocumentRuntimeState },
    /// Try it out.
    Verify(OfficeTrial),
    /// Stop trying.
    VerifyCancelled(OfficeTrialRef),
    /// A document can be looked at now.
    CheckReady(Box<DeferredDocumentCheck>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrialWire<'a> {
    kind: &'static str,
    #[serde(flatten)]
    reference: &'a OfficeTrialRef,
    runtime_root: &'a str,
    job_root: &'a str,
}

/// A notice as its TypeScript message, `type` included.
#[derive(Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub(super) enum DocumentNoticeBody<'a> {
    #[serde(rename = "codepuppy.document.runtime.changed")]
    RuntimeChanged { sidecar_generation: u64, sequence: u64, state: &'a DocumentRuntimeState },
    #[serde(rename = "codepuppy.document.runtime.verify")]
    Verify { task: TrialWire<'a> },
    #[serde(rename = "codepuppy.document.runtime.verify.cancel")]
    VerifyCancelled {
        #[serde(rename = "ref")]
        reference: &'a OfficeTrialRef,
    },
    #[serde(rename = "codepuppy.document.check-ready")]
    CheckReady { sidecar_generation: u64, check: &'a DeferredDocumentCheck },
}

impl DocumentNotice {
    pub(super) const fn kind(&self) -> &'static str {
        use super::kind;
        match self {
            Self::RuntimeChanged { .. } => kind::DOCUMENT_RUNTIME_CHANGED,
            Self::Verify(_) => kind::DOCUMENT_VERIFY,
            Self::VerifyCancelled(_) => kind::DOCUMENT_VERIFY_CANCEL,
            Self::CheckReady(_) => kind::DOCUMENT_CHECK_READY,
        }
    }

    pub(super) fn body(&self, generation: EngineGeneration) -> DocumentNoticeBody<'_> {
        let sidecar_generation = generation.get();
        match self {
            Self::RuntimeChanged { sequence, state } => {
                DocumentNoticeBody::RuntimeChanged { sidecar_generation, sequence: *sequence, state }
            }
            Self::Verify(OfficeTrial { reference, runtime_root, job_root }) => DocumentNoticeBody::Verify {
                task: TrialWire { kind: "libreoffice", reference, runtime_root, job_root },
            },
            Self::VerifyCancelled(reference) => DocumentNoticeBody::VerifyCancelled { reference },
            Self::CheckReady(check) => DocumentNoticeBody::CheckReady { sidecar_generation, check },
        }
    }
}
