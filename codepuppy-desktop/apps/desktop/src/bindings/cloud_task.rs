//! The form of a cloud task: what the ability asks for, what the platform says before the task is sent and
//! how far it is after that, as [`feature_customization::cloud_task`] draws it.

use codepuppy_cloud::delivery::DiskFailure;
use codepuppy_cloud::{
    Delivery, JobPhase, Lacks, RunActivity, RunPhase, TaskAdmission, TaskControl, TaskField, TaskForm, Verdict,
};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, grouped};
use feature_customization::cloud_task::{
    CloudTaskCancel, CloudTaskControl, CloudTaskFailure, CloudTaskField, CloudTaskGate, CloudTaskStep,
    CloudTaskVerdict, CloudTaskView, CloudTaskWay,
};

use crate::application::cloud::runs::Made;
use crate::application::cloud::tasks::{Admission, Said, TaskPage, TaskStep, trouble_of};

/// Lines of a text that takes several.
const ROWS: u8 = 6;

/// What a form is drawn from.
pub(crate) struct Shown<'a> {
    pub(crate) form: &'a TaskForm,
    pub(crate) page: &'a TaskPage,
    pub(crate) gate: CloudTaskGate,
    pub(crate) admission: Option<&'a Admission>,
    /// The task it sent, as long as the ledger has it.
    pub(crate) run: Option<&'a RunActivity>,
    pub(crate) made: Option<&'a Made>,
    /// The user just wanted it to end.
    pub(crate) is_stop_asked: bool,
    /// The page has more than one form.
    pub(crate) is_named: bool,
    /// The page says itself what goes to the cloud.
    pub(crate) is_told: bool,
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

/// Whether nothing more comes of `run`.
pub(crate) fn is_over(run: &RunActivity) -> bool {
    match run.phase {
        RunPhase::Job(JobPhase::Completed) => matches!(run.delivery, Some(Delivery::Saved | Delivery::Failed)),
        RunPhase::Job(phase) => phase.is_terminal(),
        RunPhase::NotReceived => true,
        RunPhase::Unconfirmed | RunPhase::Accepted => false,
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

fn field(own: &TaskField, page: &TaskPage) -> CloudTaskField {
    let typed = page.typed.get(&own.name).cloned();
    let control = match &own.control {
        TaskControl::Text { is_long: false, .. } => CloudTaskControl::Line(typed.unwrap_or_default()),
        TaskControl::Text { .. } => CloudTaskControl::Text { value: typed.unwrap_or_default(), rows: ROWS },
        TaskControl::Choice { options, default } => {
            let chosen = typed.as_ref().or(default.as_ref());
            CloudTaskControl::Choice {
                options: options.iter().map(|(_, name)| name.clone()).collect(),
                chosen: chosen.and_then(|chosen| options.iter().position(|(value, _)| value == chosen)),
                may_be_none: default.is_none(),
            }
        }
    };
    CloudTaskField { label: label(own), help: own.help.clone(), is_required: own.is_required, control }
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

fn verdict(said: &Said, catalog: &I18nCatalog) -> Option<CloudTaskVerdict> {
    let general = || CloudTaskFailure { words: Message::CloudTaskRefused.into(), way: None };
    let refused = |code: &str| trouble_of(code).unwrap_or_else(general);
    Some(match said {
        Said::Asked | Said::Nothing => return None,
        Said::SignedOut => CloudTaskVerdict { refused: Some(refused("unauthorized")), hold: None },
        Said::Refused(code) => CloudTaskVerdict { refused: Some(refused(code)), hold: None },
        Said::Told(told) => match told.verdict.as_ref()? {
            Verdict::Taken => CloudTaskVerdict { refused: None, hold: hold(told, catalog) },
            Verdict::Refused(code) => {
                // How much would be set aside says how much is missing.
                let hold = hold(told, catalog).filter(|_| code == "account_wallet_insufficient");
                CloudTaskVerdict { refused: Some(refused(code)), hold }
            }
        },
    })
}

/// How far the task is, and why it came to nothing.
fn step(shown: &Shown<'_>) -> (CloudTaskStep, Option<CloudTaskFailure>) {
    let failed = |words: Message| Some(CloudTaskFailure { words: words.into(), way: None });
    let run = match &shown.page.step {
        TaskStep::Open => return (CloudTaskStep::Open, None),
        TaskStep::Choosing { .. } | TaskStep::Sending => return (CloudTaskStep::Sending, None),
        // The account it was sent for has left, or its folder of data was emptied.
        TaskStep::Sent { .. } => match shown.run {
            Some(run) => run,
            None => return (CloudTaskStep::Open, None),
        },
    };
    let cancel = match (run.is_stopping, shown.is_stop_asked) {
        (true, _) => CloudTaskCancel::Stopping,
        (_, true) => CloudTaskCancel::Asked,
        _ => CloudTaskCancel::No,
    };
    let running = |said: Message, cancel| (CloudTaskStep::Running { said, cancel }, None);
    match (run.phase, run.delivery) {
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Saved)) => {
            let Some(made) = shown.made else { return (CloudTaskStep::Open, None) };
            let job = run.job.as_ref().map_or("", |job| job.as_str());
            let name = |file: &String| file.rsplit('/').next().unwrap_or(file).to_owned();
            let done = CloudTaskStep::Done {
                folder: format!("{}/.codepuppy/runs/{job}", made.folder.as_str()),
                answer: made.answer.clone(),
                files: made.files.iter().map(name).collect(),
                is_copied: shown.page.is_copied,
            };
            (done, None)
        }
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::LocalBlocked(failure))) => {
            let words = match failure.disk() {
                DiskFailure::NoSpace => Message::WorkspaceDiskFull,
                DiskFailure::PermissionDenied => Message::WorkspaceFileNoPermission,
                DiskFailure::ParentBlocked => Message::AppDataBlocked,
                DiskFailure::Other => Message::WorkspaceDiskFailed,
            };
            (
                CloudTaskStep::Running { said: Message::CloudTaskCompleted, cancel: CloudTaskCancel::Over },
                Some(CloudTaskFailure { words: words.into(), way: Some(CloudTaskWay::Retry) }),
            )
        }
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Failed)) => (
            CloudTaskStep::Open,
            Some(CloudTaskFailure { words: Message::CloudTaskSaveFailed.into(), way: Some(CloudTaskWay::Retry) }),
        ),
        (RunPhase::Job(JobPhase::Completed), _) => running(Message::CloudTaskCompleted, CloudTaskCancel::Over),
        (RunPhase::Job(JobPhase::Failed | JobPhase::Cancelled), _) => {
            let known = run.failure.as_deref().and_then(trouble_of);
            (CloudTaskStep::Open, known.or_else(|| failed(Message::CloudTaskRunFailed)))
        }
        (RunPhase::NotReceived, _) => (CloudTaskStep::Open, failed(Message::CloudTaskUnreachable)),
        (RunPhase::Job(JobPhase::Running | JobPhase::Blocked | JobPhase::Cancelling), _) => {
            running(Message::CloudTaskProgress, cancel)
        }
        (RunPhase::Accepted | RunPhase::Job(JobPhase::Queued) | RunPhase::Unconfirmed, _) => {
            running(Message::CloudTaskQueued, cancel)
        }
    }
}

pub(crate) fn view(shown: &Shown<'_>, catalog: &I18nCatalog) -> CloudTaskView {
    let Shown { form, page, gate, .. } = *shown;
    let (step, came) = step(shown);
    let is_busy = matches!(step, CloudTaskStep::Sending | CloudTaskStep::Running { .. });
    let said = shown.admission.filter(|_| gate == CloudTaskGate::Ready);
    let told = said.and_then(|own| match &own.said {
        Said::Told(told) => Some(Some(told)),
        _ if is_busy && own.last.is_some() => Some(own.last.as_ref()),
        Said::Asked => Some(None),
        _ => None,
    });
    let waits_for = form.lacks(&page.typed).map(|lacks| {
        let (words, own) = match lacks {
            Lacks::Empty(own) => (Message::CloudTaskFillFirst, own),
            Lacks::Unfit(own) => (Message::CloudTaskUnfit, own),
        };
        catalog.filled(words, &said_as(&label(own), catalog))
    });
    CloudTaskView {
        name: shown.is_named.then(|| kind_name(Some(&form.kind)).into()),
        sends: if shown.is_told { Vec::new() } else { form.sends.clone() },
        fields: form.fields.iter().map(|own| field(own, page)).collect(),
        gate,
        account: told.map(account).unwrap_or_default(),
        verdict: said.filter(|_| !page.is_quiet).and_then(|own| verdict(&own.said, catalog)),
        tells_cost: said.is_none_or(|own| own.said == Said::Nothing),
        waits_for,
        step,
        failure: page.failure.clone().or(came),
    }
}
