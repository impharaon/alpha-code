//! The form of a cloud task: what the ability asks for, what the platform says before the task is sent and
//! how far it is after that, as [`feature_customization::cloud_task`] draws it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_cloud::chosen_files::{FilePreview, FilesRefusal, Finding, NO_PERMIT, UploadPreview};
use codepuppy_cloud::delivery::{DiskFailure, LocalIoFailure};
use codepuppy_cloud::{
    AccountNow, Admission, AdmissionCache, AdmissionSaid, CloudFailure, Delivery, DispatchOutcome,
    DomainError as CloudError, EnvelopeRefusal, FirstPartyCloudTool, JobPhase, Lacks, PreparedTask, RunActivity,
    RunPhase, Stopping, TaskAdmission, TaskControl, TaskField, TaskForm, Verdict,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudJobId, RequestId};
use codepuppy_platform::filesystem::ReviewOf;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, grouped};
use codepuppy_workspace::GitError;
use feature_customization::cloud_task::{
    CloudFileView, CloudFilesView, CloudTaskCancel, CloudTaskControl, CloudTaskFailure, CloudTaskField, CloudTaskGate,
    CloudTaskStep, CloudTaskVerdict, CloudTaskView, CloudTaskWay,
};

use crate::application::cloud::tasks::{ShownTask, TaskKey, TaskPage, TaskStep};

/// Lines of a text that takes several.
const ROWS: u8 = 6;

pub(crate) fn trouble(words: Message, way: Option<CloudTaskWay>) -> CloudTaskFailure {
    CloudTaskFailure { words: words.into(), way }
}

pub(crate) fn unknown_send() -> CloudTaskFailure {
    trouble(Message::CloudTaskUnknownSend, Some(CloudTaskWay::Retry))
}

pub(crate) fn no_folder() -> CloudTaskFailure {
    trouble(Message::CloudTaskNoFolder, None)
}

/// Why there are no changes of code to send; `None` when there is nothing that changed.
pub(crate) fn no_changes(failure: Option<&GitError>) -> CloudTaskFailure {
    let words = match failure {
        None => Message::CloudReviewNothing,
        Some(GitError::Missing) => Message::WorkspaceGitMissing,
        Some(GitError::TooLarge) => Message::CloudTaskTooLarge,
        Some(_) => Message::CloudReviewUnread,
    };
    trouble(words, None)
}

/// Why the files the user chose were not sent.
pub(crate) fn no_files(refusal: FilesRefusal) -> CloudTaskFailure {
    let words = match refusal {
        FilesRefusal::TooMany => Message::CloudFilesTooMany,
        FilesRefusal::TooMuch => Message::CloudFilesTooMuch,
        FilesRefusal::TooLarge => Message::CloudFilesTooLarge,
        FilesRefusal::NotText => Message::CloudFilesNotText,
        FilesRefusal::Unread => Message::CloudFilesUnread,
    };
    trouble(words, None)
}

/// What a code of the platform means for whoever wants a task (`cloud-failure-copy.ts`).
pub(crate) fn trouble_of(code: &str) -> Option<CloudTaskFailure> {
    let (words, way) = match code {
        "not-authenticated" | "unauthorized" => (Message::CloudTaskSignInFirst, Some(CloudTaskWay::SignIn)),
        "account_allowance_exhausted" => (Message::CloudTaskAllowance, Some(CloudTaskWay::PayOver)),
        "account_wallet_insufficient" => (Message::CloudTaskWallet, Some(CloudTaskWay::TopUp)),
        "account_suspended" => (Message::CloudTaskSuspended, None),
        NO_PERMIT => (Message::CloudFilesNoPermit, None),
        "pipeline_kind_retired" => (Message::CloudTaskRetired, None),
        "pipeline_input_invalid" | "unknown_pipeline_kind" => (Message::CloudTaskChanged, None),
        _ => return None,
    };
    Some(trouble(words, way))
}

/// Why the platform did not take a request.
pub(crate) fn refused(failure: &CloudFailure) -> CloudTaskFailure {
    let known = match failure {
        CloudFailure::Unauthorized => trouble_of("unauthorized"),
        CloudFailure::PaymentRequired { code } | CloudFailure::InvalidRequest { code } => {
            code.as_deref().and_then(trouble_of)
        }
        _ => None,
    };
    known.unwrap_or_else(|| trouble(Message::CloudTaskRefused, None))
}

pub(crate) fn stop_failure(came: &Stopping) -> Option<CloudTaskFailure> {
    match came {
        Stopping::Accepted | Stopping::Unknown | Stopping::Refused(CloudFailure::RateLimited) => None,
        Stopping::Ended => Some(trouble(Message::CloudTaskCancelRejected, None)),
        Stopping::Refused(failure) => Some(refused(failure)),
    }
}

/// What of a project went with a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Went {
    /// These changes of it.
    Changes(ReviewOf),
    /// Files that nothing was found in, so nobody was asked about them.
    Files,
}

/// What came of a task that was to be sent.
pub(crate) enum Sent {
    Taken {
        request: RequestId,
        went: Option<Went>,
    },
    /// The user is asked about its files first.
    Asks(Box<PreparedTask>, UploadPreview),
    Failed(CloudTaskFailure),
    /// Its account has left: nobody is there to be told.
    Left,
    Error(CloudError),
}

pub(crate) fn sent(outcome: Result<DispatchOutcome, CloudError>, went: Option<Went>, catalog: &I18nCatalog) -> Sent {
    Sent::Failed(match outcome {
        Ok(DispatchOutcome::Accepted { request_id, .. }) => return Sent::Taken { request: request_id, went },
        Ok(DispatchOutcome::Refused { failure, .. }) => refused(&failure),
        Ok(DispatchOutcome::NotReceived { .. }) => trouble(Message::CloudTaskUnreachable, None),
        Ok(DispatchOutcome::DiscardedStaleEpoch { .. }) | Err(CloudError::StaleEpoch) => return Sent::Left,
        Ok(_) => unknown_send(),
        Err(CloudError::Refused(failure)) => refused(&failure),
        Err(CloudError::Envelope(EnvelopeRefusal::TooLarge { .. }) | CloudError::Payload(_)) => {
            trouble(Message::CloudTaskTooLarge, None)
        }
        Err(CloudError::Envelope(EnvelopeRefusal::Secrets { first, .. })) => {
            let words = catalog.filled(Message::CloudTaskSecrets, &first.field);
            CloudTaskFailure { words: ChoiceLabel::Text(words), way: None }
        }
        Err(error) => return Sent::Error(error),
    })
}

/// What a form is drawn from.
pub(crate) struct Shown<'a> {
    pub(crate) key: &'a TaskKey,
    pub(crate) form: &'a TaskForm,
    pub(crate) page: &'a TaskPage,
    pub(crate) gate: CloudTaskGate,
    pub(crate) admission: Option<&'a Admission>,
    /// The task it sent or recovered, as long as the ledger has it.
    pub(crate) run: Option<&'a RunActivity>,
    /// The user just wanted it to end.
    pub(crate) is_stop_asked: bool,
    /// The page has more than one form.
    pub(crate) is_named: bool,
    /// The page says itself what goes to the cloud.
    pub(crate) is_told: bool,
    /// Who looks at it: nobody else is asked about the files of an account.
    pub(crate) current: &'a AccountNow,
}

/// What the work of `kind` is called, in the words of the released client (`main/activity-ipc.ts`). The platform may
/// know more of them than this build, and the number of a job tells nobody which one it is.
pub(crate) fn kind_name(kind: Option<&str>) -> Message {
    match kind {
        Some("research") => Message::CloudKindResearch,
        Some("code-review") => Message::CloudKindReview,
        Some("docs") => Message::CloudKindDocs,
        Some("office-report") => Message::CloudKindReport,
        Some("data-analysis") => Message::CloudKindData,
        Some("bugfix") => Message::CloudKindBugfix,
        Some("migration") => Message::CloudKindMigration,
        Some("video-understanding") => Message::CloudKindVideo,
        _ => Message::CloudKindOther,
    }
}

pub(crate) fn tool_name(tool: FirstPartyCloudTool, kind: Option<&str>) -> Message {
    match tool {
        FirstPartyCloudTool::ImageGenerate => Message::ToolTitleCloudImageGenerate,
        FirstPartyCloudTool::Vision => Message::ToolTitleCloudVision,
        FirstPartyCloudTool::WebSearch => Message::ToolTitleCloudWebSearch,
        FirstPartyCloudTool::WebFetch => Message::ToolTitleCloudWebFetch,
        FirstPartyCloudTool::Decide => Message::ToolTitleCloudDecide,
        FirstPartyCloudTool::VideoUnderstand => Message::ToolTitleCloudVideoUnderstand,
        FirstPartyCloudTool::Dispatch => kind_name(kind),
        FirstPartyCloudTool::AccountStatus => Message::ToolTitleCloudAccountStatus,
        FirstPartyCloudTool::Status => Message::ToolTitleCloudStatus,
        FirstPartyCloudTool::Cancel => Message::ToolTitleCloudCancel,
    }
}

/// `fen` in yuan.
pub(crate) fn yuan(fen: i64) -> String {
    let (sign, fen) = (if fen < 0 { "-" } else { "" }, fen.unsigned_abs());
    format!("{sign}{}.{:02}", fen / 100, fen % 100)
}

fn label(field: &TaskField) -> ChoiceLabel {
    let known = match field.name.as_str() {
        "question" => Message::CloudTaskQuestion,
        "code" => Message::CloudTaskCode,
        "topic" => Message::CloudTaskTopic,
        "type" => Message::CloudTaskDocType,
        name => return ChoiceLabel::Text(field.label.clone().unwrap_or_else(|| name.to_owned())),
    };
    field.label.clone().map_or_else(|| known.into(), ChoiceLabel::Text)
}

fn said_as(label: &ChoiceLabel, catalog: &I18nCatalog) -> String {
    match label {
        ChoiceLabel::Message(message) => catalog.text_or_key(message).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

fn field(own: &TaskField, values: &BTreeMap<String, String>) -> CloudTaskField {
    let typed = values.get(&own.name).cloned();
    let control = match &own.control {
        TaskControl::Text { is_long: false, .. } => CloudTaskControl::Line(typed.unwrap_or_default()),
        TaskControl::Text { .. } => CloudTaskControl::Text { value: typed.unwrap_or_default(), rows: ROWS },
        TaskControl::Choice { options, default } => {
            let chosen = typed.as_ref().or(default.as_ref());
            CloudTaskControl::Choice {
                options: options.clone(),
                chosen: chosen.and_then(|chosen| options.iter().position(|(value, _)| value == chosen)),
                may_be_none: default.is_none(),
            }
        }
    };
    CloudTaskField {
        name: own.name.clone(),
        label: label(own),
        help: own.help.clone(),
        is_required: own.is_required,
        control,
    }
}

fn hold(admission: &TaskAdmission, catalog: &I18nCatalog) -> Option<String> {
    admission.hold_fen.map(|fen| catalog.filled(Message::CloudTaskHold, &yuan(fen)))
}

/// What the account has: nothing before it was asked about, and dots while it is.
fn account(said: Option<&TaskAdmission>) -> Vec<(Message, Option<ChoiceLabel>)> {
    let row = |label: Message, value: Option<String>| (label, value.map(ChoiceLabel::Text));
    let paid = said.map(|said| if said.overflow { Message::CloudTaskOn } else { Message::CloudTaskOff });
    let mut rows = vec![row(Message::CloudTaskBalance, said.map(|said| format!("¥{}", yuan(said.available_fen))))];
    let week = said.map(|said| said.week);
    if week != Some(None) {
        let numbers = |(left, most)| format!("{} / {}", grouped(left), grouped(most));
        rows.push(row(Message::AccountWeekQuota, week.flatten().map(numbers)));
    }
    rows.push((Message::CloudTaskPaysOver, paid.map(ChoiceLabel::from)));
    rows
}

fn verdict(said: &AdmissionSaid, catalog: &I18nCatalog) -> Option<CloudTaskVerdict> {
    let general = || CloudTaskFailure { words: Message::CloudTaskRefused.into(), way: None };
    let refused = |code: &str| trouble_of(code).unwrap_or_else(general);
    Some(match said {
        AdmissionSaid::Asked | AdmissionSaid::Nothing => return None,
        AdmissionSaid::SignedOut => CloudTaskVerdict { refused: Some(refused("unauthorized")), hold: None },
        AdmissionSaid::Refused(code) => CloudTaskVerdict { refused: Some(refused(code)), hold: None },
        AdmissionSaid::Told(told) => match told.verdict.as_ref()? {
            Verdict::Taken => CloudTaskVerdict { refused: None, hold: hold(told, catalog) },
            Verdict::Refused(code) => {
                // How much would be set aside says how much is missing.
                let hold = hold(told, catalog).filter(|_| code == "account_wallet_insufficient");
                CloudTaskVerdict { refused: Some(refused(code)), hold }
            }
        },
    })
}

pub(crate) const fn disk_words(failure: LocalIoFailure) -> Message {
    match failure.disk() {
        DiskFailure::NoSpace => Message::WorkspaceDiskFull,
        DiskFailure::PermissionDenied => Message::WorkspaceFileNoPermission,
        DiskFailure::ParentBlocked => Message::AppDataBlocked,
        DiskFailure::Other => Message::WorkspaceDiskFailed,
    }
}

fn step_of_ended(run: &RunActivity, is_copied: bool) -> CloudTaskStep {
    let has_arrived = run.delivery == Some(Delivery::Saved) || run.answer.is_some() || !run.saved_files.is_empty();
    if !has_arrived {
        return CloudTaskStep::Open;
    }
    let folder = if run.phase == RunPhase::Answered {
        match (&run.order, run.saved_files.first()) {
            (Some(order), Some(first)) => format!("{}/{first}", order.folder.as_str()),
            _ => String::new(),
        }
    } else {
        let Some(order) = run.order.as_ref() else { return CloudTaskStep::Open };
        let job = run.job.as_ref().map_or("", |job| job.as_str());
        format!("{}/.codepuppy/runs/{job}", order.folder.as_str())
    };
    CloudTaskStep::Done { folder, answer: run.answer.clone(), files: run.saved_files.clone(), is_copied }
}

fn step_of_run(run: &RunActivity, is_copied: bool, is_stop_asked: bool) -> (CloudTaskStep, Option<CloudTaskFailure>) {
    let failed = |words: Message| Some(CloudTaskFailure { words: words.into(), way: None });
    let retry = |words: Message| Some(CloudTaskFailure { words: words.into(), way: Some(CloudTaskWay::Retry) });
    let cancel = match (run.is_stopping, is_stop_asked) {
        (true, _) => CloudTaskCancel::Stopping,
        (_, true) => CloudTaskCancel::Asked,
        _ => CloudTaskCancel::No,
    };
    let running = |said: Message, cancel| (CloudTaskStep::Running { said, cancel }, None);
    let ended = || step_of_ended(run, is_copied);
    match (run.phase, run.delivery) {
        (RunPhase::Job(JobPhase::Completed) | RunPhase::Answered, Some(Delivery::Saved)) => (ended(), None),
        (RunPhase::Job(JobPhase::Completed) | RunPhase::Answered, Some(Delivery::LocalBlocked(failure))) => {
            (ended(), retry(disk_words(failure)))
        }
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Failed))
        | (RunPhase::Answered, Some(Delivery::Failed | Delivery::Fetching | Delivery::Retrying)) => {
            (ended(), retry(Message::CloudTaskSaveFailed))
        }
        (RunPhase::Answered, None) => (ended(), None),
        (RunPhase::Job(JobPhase::Completed), _) => running(Message::CloudTaskCompleted, CloudTaskCancel::Over),
        (_, Some(Delivery::Gone)) => (CloudTaskStep::Open, failed(Message::CloudTaskGone)),
        (RunPhase::Job(JobPhase::Failed | JobPhase::Cancelled), _) => (
            CloudTaskStep::Open,
            run.failure.as_deref().and_then(trouble_of).or_else(|| failed(Message::CloudTaskRunFailed)),
        ),
        (RunPhase::NotReceived, _) => (CloudTaskStep::Open, failed(Message::CloudTaskUnreachable)),
        (RunPhase::Unconfirmed, _) => (CloudTaskStep::Open, retry(Message::CloudTaskUnknownSend)),
        (RunPhase::Job(JobPhase::Running | JobPhase::Blocked | JobPhase::Cancelling), _) => {
            running(Message::CloudTaskProgress, cancel)
        }
        (RunPhase::Accepted | RunPhase::Job(JobPhase::Queued), _) => running(Message::CloudTaskQueued, cancel),
    }
}

/// How far the task is, and why it came to nothing.
fn step(shown: &Shown<'_>) -> (CloudTaskStep, Option<CloudTaskFailure>) {
    match (&shown.page.step, shown.run) {
        (TaskStep::Choosing { .. } | TaskStep::Sending, _) => (CloudTaskStep::Sending, None),
        (TaskStep::Open | TaskStep::Asking { .. } | TaskStep::Sent { .. }, Some(run)) => {
            step_of_run(run, shown.page.is_copied, shown.is_stop_asked)
        }
        (TaskStep::Open | TaskStep::Asking { .. } | TaskStep::Sent { .. }, None) => (CloudTaskStep::Open, None),
    }
}

/// `bytes` as the released client writes them (`upload-consent-dialog.tsx`).
fn size(bytes: u64) -> String {
    let tenths = |unit: u64| (bytes * 10 + unit / 2) / unit;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..10_240 => format!("{}.{} KB", tenths(1024) / 10, tenths(1024) % 10),
        10_240..1_048_576 => format!("{} KB", (bytes + 512) / 1024),
        _ => format!("{}.{} MB", tenths(1_048_576) / 10, tenths(1_048_576) % 10),
    }
}

/// What the user reads of the files that wait for them to agree.
fn asks(preview: &UploadPreview, catalog: &I18nCatalog) -> CloudFilesView {
    let found = |(finding, count): (&Finding, &usize)| {
        let words = match finding {
            Finding::Contact => Message::CloudFilesContact,
            Finding::Identity => Message::CloudFilesIdentity,
            Finding::Credential => Message::CloudFilesCredential,
            Finding::Protected => Message::CloudFilesProtected,
        };
        catalog.filled(words, &count.to_string())
    };
    let file = |file: &FilePreview| CloudFileView {
        path: file.path.clone(),
        size: size(file.bytes),
        is_flagged: file.is_flagged,
    };
    let count = catalog.filled(Message::CloudFilesCount, &preview.files.len().to_string());
    CloudFilesView {
        found: preview.findings.iter().map(found).collect(),
        count: count.replacen("{}", &size(preview.bytes), 1),
        files: preview.files.iter().map(file).collect(),
    }
}

pub(crate) struct PageInput<'a> {
    pub(crate) shown: &'a [ShownTask],
    pub(crate) pages: &'a BTreeMap<TaskKey, TaskPage>,
    pub(crate) copied: &'a BTreeSet<RequestId>,
    pub(crate) runs: &'a [RunActivity],
    pub(crate) account: Option<&'a AccountId>,
    pub(crate) epoch: AccountEpoch,
    pub(crate) gate: CloudTaskGate,
    pub(crate) admissions: &'a AdmissionCache,
    pub(crate) is_told: bool,
    pub(crate) include_standalone: bool,
}

pub(crate) fn page_views(
    input: &PageInput<'_>,
    catalog: &I18nCatalog,
    is_stop_asked: impl Fn(&CloudJobId) -> bool,
) -> Vec<CloudTaskView> {
    let blank = TaskPage::default();
    let is_named = input.shown.len() != 1;
    let mut claimed = BTreeSet::new();
    let mut views: Vec<CloudTaskView> = input
        .shown
        .iter()
        .map(|ShownTask { key, form }| {
            let page = input.pages.get(key).unwrap_or(&blank);
            let run = page.run_for_form(form, input.account, input.runs);
            if let Some(r) = run {
                claimed.insert(r.request_id.clone());
            }
            let is_stop_asked = run.and_then(|r| r.job.as_ref()).is_some_and(&is_stop_asked);
            view(
                &Shown {
                    key,
                    form,
                    page,
                    gate: input.gate,
                    admission: input.admissions.get(&form.kind, input.epoch),
                    run,
                    is_stop_asked,
                    is_named,
                    is_told: input.is_told,
                    current: &AccountNow { epoch: input.epoch, id: input.account.cloned() },
                },
                catalog,
            )
        })
        .collect();
    if input.include_standalone {
        for run in input.runs.iter().filter(|r| r.is_unclaimed_attention(&claimed)) {
            let stop = run.job.as_ref().is_some_and(&is_stop_asked);
            views.push(standalone_view(run, input.copied.contains(&run.request_id), stop));
        }
    }
    views
}

pub(crate) fn standalone_view(run: &RunActivity, is_copied: bool, is_stop_asked: bool) -> CloudTaskView {
    let (step, failure) = step_of_run(run, is_copied, is_stop_asked);
    CloudTaskView {
        id: None,
        request: Some(run.request_id.clone()),
        name: Some(tool_name(run.tool, run.kind.as_deref()).into()),
        sends: Vec::new(),
        fields: Vec::new(),
        gate: CloudTaskGate::Ready,
        account: Vec::new(),
        verdict: None,
        tells_cost: false,
        start: None,
        works_on: None,
        takes_files: false,
        asks: None,
        waits_for: None,
        step,
        failure,
        can_dismiss: run.may_put_aside(),
        is_entry_only: true,
    }
}

pub(crate) fn view(shown: &Shown<'_>, catalog: &I18nCatalog) -> CloudTaskView {
    let Shown { form, page, gate, .. } = *shown;
    let (step, came) = step(shown);
    let values = form.effective_values(&page.typed, shown.run);
    let is_busy = matches!(step, CloudTaskStep::Sending | CloudTaskStep::Running { .. });
    let said = shown.admission.filter(|_| gate == CloudTaskGate::Ready);
    let told = said.and_then(|own| match &own.said {
        AdmissionSaid::Told(told) => Some(Some(told)),
        _ if is_busy && own.last.is_some() => Some(own.last.as_ref()),
        AdmissionSaid::Asked => Some(None),
        _ => None,
    });
    let waits_for = form.lacks(&values).map(|lacks| {
        let (words, own) = match lacks {
            Lacks::Empty(own) => (Message::CloudTaskFillFirst, own),
            Lacks::Unfit(own) => (Message::CloudTaskUnfit, own),
        };
        catalog.filled(words, &said_as(&label(own), catalog))
    });
    CloudTaskView {
        id: Some(shown.key.clone()),
        request: shown.run.map(|run| run.request_id.clone()),
        name: shown.is_named.then(|| kind_name(Some(&form.kind)).into()),
        sends: if shown.is_told { Vec::new() } else { form.sends.clone() },
        fields: form.fields.iter().map(|own| field(own, &values)).collect(),
        gate,
        account: told.map(account).unwrap_or_default(),
        verdict: said.filter(|_| !page.is_quiet).and_then(|own| verdict(&own.said, catalog)),
        tells_cost: said.is_none_or(|own| own.said == AdmissionSaid::Nothing),
        start: form.takes_changes().then_some(Message::CloudReviewStart),
        works_on: page.went.map(|went| {
            let of = match went {
                Went::Files => return catalog.text(Message::CloudFilesUnasked).to_owned(),
                Went::Changes(ReviewOf::Uncommitted) => Message::CloudReviewUncommitted,
                Went::Changes(ReviewOf::LastCommit) => Message::CloudReviewLastCommit,
            };
            catalog.filled(Message::CloudReviewScope, catalog.text(of))
        }),
        takes_files: form.takes_changes(),
        asks: match &page.step {
            TaskStep::Asking { prepared, preview } if prepared.check_current(shown.current).is_ok() => {
                Some(asks(preview, catalog))
            }
            _ => None,
        },
        waits_for,
        step,
        failure: page.failure.clone().or(came),
        can_dismiss: shown.run.is_some_and(RunActivity::may_put_aside),
        is_entry_only: false,
    }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use codepuppy_cloud::TaskOrder;
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_contracts::primitives::UtcTimestamp;

    use super::*;

    fn run(phase: RunPhase, delivery: Option<Delivery>) -> RunActivity {
        let folder = CanonicalDirectory::new("/work/alpha").unwrap();
        RunActivity {
            request_id: RequestId::new("req_1").unwrap(),
            account: AccountId::new("a").unwrap(),
            tool: FirstPartyCloudTool::Dispatch,
            job: Some(CloudJobId::new("job_1").unwrap()),
            phase,
            kind: Some(String::from("research")),
            created_at: UtcTimestamp::from_epoch_millis(0),
            order: Some(TaskOrder { kind: None, folder, session: None }),
            request_body: None,
            failure: None,
            ended_at: None,
            delivery,
            answer: None,
            saved_files: Vec::new(),
            is_stopping: false,
        }
    }

    /// What it says while it runs, or where what it made is.
    type Step = Result<Message, Option<String>>;
    type InTheWay = Option<(ChoiceLabel, Option<CloudTaskWay>)>;

    /// How far the form of `run` is, in short.
    fn says(run: &RunActivity) -> (Step, InTheWay) {
        let (step, failure) = step_of_run(run, false, false);
        let step = match step {
            CloudTaskStep::Running { said, .. } => Ok(said),
            CloudTaskStep::Done { folder, .. } => Err(Some(folder)),
            CloudTaskStep::Open | CloudTaskStep::Sending => Err(None),
        };
        (step, failure.map(|failure| (failure.words, failure.way)))
    }

    #[test]
    fn a_form_says_how_far_its_task_is_and_what_came_in_its_way() {
        use JobPhase::{Blocked, Cancelled, Cancelling, Completed, Failed, Queued, Running};
        let (retry, over) = (Some(CloudTaskWay::Retry), Err(None));
        let of_job = Err(Some(String::from("/work/alpha/.codepuppy/runs/job_1")));
        let no_space = Delivery::LocalBlocked(LocalIoFailure::Write(DiskFailure::NoSpace));
        let queued = (Ok(Message::CloudTaskQueued), None);
        let works = (Ok(Message::CloudTaskProgress), None);
        let fetched = (Ok(Message::CloudTaskCompleted), None);
        let ended = |words: Message, way| (over.clone(), Some((ChoiceLabel::from(words), way)));
        for (phase, delivery, expected) in [
            (RunPhase::Accepted, None, queued.clone()),
            (RunPhase::Job(Queued), None, queued),
            (RunPhase::Job(Running), None, works.clone()),
            (RunPhase::Job(Blocked), None, works.clone()),
            (RunPhase::Job(Cancelling), None, works),
            (RunPhase::Job(Completed), None, fetched.clone()),
            (RunPhase::Job(Completed), Some(Delivery::Fetching), fetched.clone()),
            (RunPhase::Job(Completed), Some(Delivery::Retrying), fetched.clone()),
            (RunPhase::Job(Completed), Some(Delivery::Gone), fetched),
            (RunPhase::Job(Completed), Some(Delivery::Saved), (of_job, None)),
            (RunPhase::Job(Completed), Some(no_space), ended(Message::WorkspaceDiskFull, retry)),
            (RunPhase::Job(Completed), Some(Delivery::Failed), ended(Message::CloudTaskSaveFailed, retry)),
            (RunPhase::Job(Failed), None, ended(Message::CloudTaskRunFailed, None)),
            (RunPhase::Job(Cancelled), None, ended(Message::CloudTaskRunFailed, None)),
            (RunPhase::Job(Failed), Some(Delivery::Gone), ended(Message::CloudTaskGone, None)),
            (RunPhase::NotReceived, None, ended(Message::CloudTaskUnreachable, None)),
            (RunPhase::Unconfirmed, None, ended(Message::CloudTaskUnknownSend, retry)),
            (RunPhase::Answered, Some(Delivery::Fetching), ended(Message::CloudTaskSaveFailed, retry)),
            (RunPhase::Answered, Some(Delivery::Gone), ended(Message::CloudTaskGone, None)),
            (RunPhase::Answered, None, (over.clone(), None)),
        ] {
            assert_eq!(says(&run(phase, delivery)), expected, "{phase:?} {delivery:?}");
        }
        for (code, words, way) in [
            ("unauthorized", Message::CloudTaskSignInFirst, Some(CloudTaskWay::SignIn)),
            ("account_allowance_exhausted", Message::CloudTaskAllowance, Some(CloudTaskWay::PayOver)),
            ("account_wallet_insufficient", Message::CloudTaskWallet, Some(CloudTaskWay::TopUp)),
            ("account_suspended", Message::CloudTaskSuspended, None),
            ("pipeline_kind_retired", Message::CloudTaskRetired, None),
            ("pipeline_input_invalid", Message::CloudTaskChanged, None),
            ("dispatch_dead", Message::CloudTaskRunFailed, None),
        ] {
            let failed = RunActivity { failure: Some(code.to_owned()), ..run(RunPhase::Job(Failed), None) };
            assert_eq!(says(&failed), ended(words, way), "{code}");
        }
    }

    /// Where the results are: the first file of what was answered at once, and the folder of the task of any other.
    #[test]
    fn a_form_names_where_the_results_are_as_far_as_they_are_here() {
        let files = vec![String::from("a.png"), String::from("b.png")];
        let has = |phase, delivery| RunActivity { saved_files: files.clone(), ..run(phase, delivery) };
        let failed = Some(Delivery::Failed);
        let completed = RunPhase::Job(JobPhase::Completed);
        let place = |run: &RunActivity| says(run).0.unwrap_err();
        assert_eq!(place(&has(RunPhase::Answered, failed)).as_deref(), Some("/work/alpha/a.png"));
        assert_eq!(place(&has(completed, failed)).as_deref(), Some("/work/alpha/.codepuppy/runs/job_1"));
        let told = |order| RunActivity { answer: Some(String::from("so")), order, ..run(RunPhase::Answered, None) };
        assert_eq!(place(&told(None)).as_deref(), Some(""), "a text is nowhere");
        assert_eq!(place(&RunActivity { order: None, ..has(completed, failed) }), None);
    }

    #[test]
    fn a_task_that_is_to_end_says_so_while_the_cloud_works_on_it() {
        let cancel = |run: &RunActivity, is_asked| match step_of_run(run, false, is_asked).0 {
            CloudTaskStep::Running { cancel, .. } => cancel,
            other => panic!("{other:?}"),
        };
        let works = run(RunPhase::Job(JobPhase::Running), None);
        let stops = RunActivity { is_stopping: true, ..works.clone() };
        let seen = [cancel(&works, false), cancel(&works, true), cancel(&stops, true), cancel(&stops, false)];
        let (asked, stopping) = (CloudTaskCancel::Asked, CloudTaskCancel::Stopping);
        assert_eq!(seen, [CloudTaskCancel::No, asked, stopping, stopping]);
        let fetched = run(RunPhase::Job(JobPhase::Completed), Some(Delivery::Fetching));
        assert_eq!(cancel(&fetched, true), CloudTaskCancel::Over);
    }
}
