//! The forms that start a task in the cloud: what a window filled in, the folder it chose for the results and
//! which task came of it. How far that task is, the ledger of the runs says ([`super::runs`]).
//!
//! What the platform says of an account before a task is sent is a hint: it is asked for once a form is
//! shown, and again when a task was sent or the form comes back after a while.

use std::path::PathBuf;

use codepuppy_cloud::{EnvelopeRefusal, PreparedTask, RunActivity, Stopping, TaskAdmission, TaskControl, TaskForm};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::directory_identity;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message};
use feature_account::WebPage;
use feature_customization::Shown;
use feature_customization::cloud_task::{
    CloudTaskAction, CloudTaskFailure, CloudTaskGate, CloudTaskView, CloudTaskWay, cloud_task_field,
};

use super::*;
use crate::application::extensions_host::PackageView;
use crate::bindings::cloud_task as binding;
use crate::shell::SystemAsk;
use crate::windows::PageTextField;

/// How long an answer about the account counts for a form that comes back.
const ADMISSION_NANOS: u64 = 30_000_000_000;

/// One ability of the catalog that runs in the cloud.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TaskKey {
    package: String,
    entry: String,
}

/// The form of an ability as a page shows it.
pub(super) struct ShownTask {
    pub(super) key: TaskKey,
    pub(super) form: TaskForm,
}

/// What the platform said of one kind of work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Said {
    /// It was asked, or is about to be.
    #[default]
    Asked,
    Told(TaskAdmission),
    /// It does not know the account.
    SignedOut,
    /// It does not take this kind of work, with its code.
    Refused(String),
    /// It gave no answer.
    Nothing,
}

/// What the platform says of one kind of work for one account.
pub(crate) struct Admission {
    epoch: AccountEpoch,
    pub(crate) said: Said,
    /// What it last said of the account, which is shown while a task is on its way.
    pub(crate) last: Option<TaskAdmission>,
    /// When it answered.
    at: MonotonicInstant,
    is_due: bool,
    is_asked: bool,
}

/// How far the form is itself. What the cloud says of its task is not kept here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum TaskStep {
    #[default]
    Open,
    /// The user chooses the folder for the results of this domain-prepared task bound to its originating sign-in.
    Choosing { prepared: PreparedTask },
    /// The task is on its way.
    Sending,
    /// The cloud took the task under this request of `account`.
    Sent { request: RequestId, account: AccountId },
}

/// What a window has in one form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskPage {
    /// What was filled in, by field.
    pub(crate) typed: BTreeMap<String, String>,
    pub(crate) step: TaskStep,
    pub(crate) failure: Option<CloudTaskFailure>,
    /// The task itself was refused. What the platform said before it counts again after the next change.
    pub(crate) is_quiet: bool,
    pub(crate) is_copied: bool,
}

/// What a window has of the cloud.
#[derive(Default)]
pub(crate) struct CloudWindow {
    tasks: BTreeMap<TaskKey, TaskPage>,
    /// The kinds of work whose forms it showed as it was last looked at.
    shown: BTreeSet<String>,
}

impl WindowPart for CloudWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        for (key, mut page) in left.tasks {
            // Nobody heard meanwhile what came of it. The ledger knows, and a task is started once.
            if matches!(page.step, TaskStep::Choosing { .. } | TaskStep::Sending) {
                page.step = TaskStep::Open;
            }
            self.tasks.entry(key).or_insert(page);
        }
    }
}

fn trouble(words: Message, way: Option<CloudTaskWay>) -> CloudTaskFailure {
    CloudTaskFailure { words: words.into(), way }
}

/// What a code of the platform means for whoever wants a task (`cloud-failure-copy.ts`).
pub(crate) fn trouble_of(code: &str) -> Option<CloudTaskFailure> {
    let (words, way) = match code {
        "not-authenticated" | "unauthorized" => (Message::CloudTaskSignInFirst, Some(CloudTaskWay::SignIn)),
        "account_allowance_exhausted" => (Message::CloudTaskAllowance, Some(CloudTaskWay::PayOver)),
        "account_wallet_insufficient" => (Message::CloudTaskWallet, Some(CloudTaskWay::TopUp)),
        "account_suspended" => (Message::CloudTaskSuspended, None),
        "pipeline_kind_retired" => (Message::CloudTaskRetired, None),
        "pipeline_input_invalid" | "unknown_pipeline_kind" => (Message::CloudTaskChanged, None),
        _ => return None,
    };
    Some(trouble(words, way))
}

/// Why the platform did not take a request.
fn refused(failure: &CloudFailure) -> CloudTaskFailure {
    let known = match failure {
        CloudFailure::Unauthorized => trouble_of("unauthorized"),
        CloudFailure::PaymentRequired { code } | CloudFailure::InvalidRequest { code } => {
            code.as_deref().and_then(trouble_of)
        }
        _ => None,
    };
    known.unwrap_or_else(|| trouble(Message::CloudTaskRefused, None))
}

/// What came of a task that was to be sent.
enum Sent {
    Taken(RequestId),
    Failed(CloudTaskFailure),
    /// Its account has left: nobody is there to be told.
    Left,
    Error(CloudError),
}

fn sent(outcome: Result<DispatchOutcome, CloudError>, catalog: &I18nCatalog) -> Sent {
    Sent::Failed(match outcome {
        Ok(DispatchOutcome::Accepted { request_id, .. }) => return Sent::Taken(request_id),
        Ok(DispatchOutcome::Refused { failure, .. }) => refused(&failure),
        Ok(DispatchOutcome::NotReceived { .. }) => trouble(Message::CloudTaskUnreachable, None),
        Ok(DispatchOutcome::DiscardedStaleEpoch { .. }) | Err(CloudError::StaleEpoch) => return Sent::Left,
        Ok(_) => trouble(Message::CloudTaskUnknownSend, None),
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

fn asked_of(outcome: Result<DispatchOutcome, CloudError>) -> Said {
    match outcome {
        Ok(DispatchOutcome::Answered { body, .. }) => TaskAdmission::decode(&body).map_or(Said::Nothing, Said::Told),
        Ok(DispatchOutcome::Refused { failure: CloudFailure::Unauthorized, .. }) => Said::SignedOut,
        Ok(DispatchOutcome::Refused { failure: CloudFailure::InvalidRequest { code: Some(code) }, .. })
            if matches!(code.as_str(), "pipeline_kind_retired" | "unknown_pipeline_kind") =>
        {
            Said::Refused(code)
        }
        _ => Said::Nothing,
    }
}

impl CloudScope {
    /// What the platform says of `kind` for the account `epoch`.
    pub(super) fn admission(&self, kind: &str, epoch: AccountEpoch) -> Option<&Admission> {
        self.admissions.get(kind).filter(|known| known.epoch == epoch)
    }

    /// The account did something that changes what it may do: it is asked about again where a form shows it.
    pub(super) fn admissions_are_old(&mut self) {
        self.admissions.values_mut().for_each(|known| known.is_due = true);
    }
}

impl Own<'_, CloudScope> {
    /// What the cloud said as it was told to stop the tasks of these requests: the forms that sent them say why one
    /// goes on.
    pub(super) fn heard_of_stops(&mut self, stops: &[(RequestId, Stopping)]) {
        for window in self.windows() {
            let pages = self.window(window).into_iter().flat_map(|part| part.tasks.values_mut());
            for page in pages {
                let TaskStep::Sent { request, .. } = &page.step else { continue };
                let Some((_, came)) = stops.iter().find(|(stopped, _)| stopped == request) else { continue };
                page.failure = match came {
                    // It is told again, and nobody has to do anything for that.
                    Stopping::Accepted | Stopping::Unknown | Stopping::Refused(CloudFailure::RateLimited) => None,
                    Stopping::Ended => Some(trouble(Message::CloudTaskCancelRejected, None)),
                    Stopping::Refused(failure) => Some(refused(failure)),
                };
            }
        }
    }
}

impl TaskPage {
    /// The task this form sent in the current window, or after a restart the newest attention-needing
    /// run of `account` for `form.kind`.
    fn run_for_form<'a>(
        &self,
        form: &TaskForm,
        account: Option<&AccountId>,
        runs: &'a [RunActivity],
    ) -> Option<&'a RunActivity> {
        match &self.step {
            TaskStep::Sent { request, account } => {
                runs.iter().find(|r| (&r.request_id, &r.account) == (request, account))
            }
            TaskStep::Open if self.failure.is_none() => {
                runs.iter().find(|r| account.is_some_and(|a| r.reattaches_to(a, &form.kind)))
            }
            TaskStep::Open | TaskStep::Choosing { .. } | TaskStep::Sending => None,
        }
    }
}

impl HostCore {
    /// What the account that is signed in runs or ran in the cloud.
    fn runs_of_mine(&self) -> Vec<RunActivity> {
        let known = self.cloud.host.read().zip(self.cloud_account());
        known.map(|(jobs, account)| jobs.activity(&account)).unwrap_or_default()
    }

    /// The forms the abilities page of `window` shows, in their order. The one that checks code takes it from
    /// a project and has no fields.
    pub(super) fn shown_tasks(&self, window: WindowId) -> Vec<ShownTask> {
        let state = self.windows.get(&window).filter(|state| state.shows(Surface::Customization));
        let Some(shown) = state.map(|state| state.parts.extensions().shown()) else { return Vec::new() };
        let view = self.extensions.view();
        let (package, only, entries) = match shown {
            Shown::Package(item) => {
                let of = |row: &&PackageView| (&row.package.key.id, &row.package.key.scope) == (&item.id, &item.scope);
                (&item.id, None, view.packages.iter().find(of).map(|row| &row.cloud))
            }
            Shown::Offer { package, part } => {
                let offered = view.catalog.iter().find(|offer| offer.definition.id == *package);
                (package, part.as_deref(), offered.map(|offer| &offer.definition.cloud))
            }
            Shown::List | Shown::Part { .. } => return Vec::new(),
        };
        let shown = entries.into_iter().flatten().filter_map(|entry| {
            let form = TaskForm::of(entry).filter(|form| form.kind != codepuppy_cloud::tasks::CODE_REVIEW)?;
            let id = entry.get("id")?.as_str().filter(|id| only.is_none_or(|only| only == *id))?;
            let key = TaskKey { package: package.as_str().to_owned(), entry: id.to_owned() };
            Some(ShownTask { key, form })
        });
        shown.collect()
    }

    /// Whether the account may send a task now. A credential that ran out is renewed as the task is sent.
    fn task_gate(&self) -> CloudTaskGate {
        if self.cloud.host.access(self.account.epoch()).state == CloudAccessState::Ready {
            return CloudTaskGate::Ready;
        }
        let is_in = self.cloud.host.account.as_ref().is_some_and(|(service, _)| {
            let snapshot = service.snapshot();
            snapshot.epoch == self.account.epoch() && snapshot.auth_state == codepuppy_account::AuthState::SignedIn
        });
        match (is_in, self.cloud.host.is_unread()) {
            (false, _) => CloudTaskGate::SignedOut,
            (true, true) => CloudTaskGate::Recovering,
            (true, false) => CloudTaskGate::Ready,
        }
    }

    /// The forms of [`Self::shown_tasks`] as the page draws them.
    pub(in crate::application) fn cloud_task_views(&self, window: WindowId) -> Vec<CloudTaskView> {
        let Some(state) = self.windows.get(&window) else { return Vec::new() };
        let shown = self.shown_tasks(window);
        let (epoch, gate, blank, account) =
            (self.account.epoch(), self.task_gate(), TaskPage::default(), self.cloud_account());
        let runs = if shown.is_empty() { Vec::new() } else { self.runs_of_mine() };
        let is_one = shown.len() == 1;
        let is_told = matches!(state.parts.extensions().shown(), Shown::Offer { .. });
        let view = |ShownTask { key, form }: &ShownTask| {
            let page = state.parts.cloud().tasks.get(key).unwrap_or(&blank);
            let run = page.run_for_form(form, account.as_ref(), &runs);
            let job = run.and_then(|run| run.job.as_ref());
            binding::view(
                &binding::Shown {
                    form,
                    page,
                    gate,
                    admission: self.cloud.admission(&form.kind, epoch),
                    run,
                    is_stop_asked: job.is_some_and(|job| self.cloud.is_stop_asked(job)),
                    is_named: !is_one,
                    is_told,
                },
                &I18nCatalog::new(self.kernel.locale),
            )
        };
        shown.iter().map(view).collect()
    }

    /// The form that has the field at `index` of the page, with that field.
    fn task_field(&self, window: WindowId, index: usize) -> Option<(TaskKey, codepuppy_cloud::TaskField)> {
        let shown = self.shown_tasks(window).into_iter();
        let mut fields =
            shown.flat_map(|ShownTask { key, form }| form.fields.into_iter().map(move |field| (key.clone(), field)));
        fields.nth(index)
    }

    /// The text field keyed `key` of a form `window` shows, with what is in it.
    pub(in crate::application) fn cloud_task_text(
        &self,
        window: WindowId,
        key: &str,
    ) -> Option<(PageTextField, String)> {
        let index = cloud_task_field(key)?;
        let (task, field) = self.task_field(window, index)?;
        let TaskControl::Text { is_long, .. } = field.control else { return None };
        let page = self.windows.get(&window)?.parts.cloud().tasks.get(&task);
        let text = page.and_then(|page| page.typed.get(&field.name)).cloned().unwrap_or_default();
        Some((PageTextField::CloudTask { field: index, is_long }, text))
    }

    /// Changes what `window` has in the form `key`; `None` when it is closed.
    fn on_task<T>(&mut self, window: WindowId, key: &TaskKey, change: impl FnOnce(&mut TaskPage) -> T) -> Option<T> {
        let mut own = self.own::<CloudScope>();
        own.window(window).map(|part| change(part.tasks.entry(key.clone()).or_default()))
    }

    /// Puts `text` in the field at `index` of the page of `window`.
    pub(in crate::application) fn type_in_task(&mut self, window: WindowId, index: usize, text: String) {
        if let Some((key, field)) = self.task_field(window, index) {
            self.fill_in_task(window, &key, field.name, Some(text));
        }
    }

    fn fill_in_task(&mut self, window: WindowId, key: &TaskKey, field: String, value: Option<String>) {
        self.on_task(window, key, |page| {
            match value {
                Some(value) => page.typed.insert(field, value),
                None => page.typed.remove(&field),
            };
            page.is_quiet = false;
        });
        self.windows.redraw(window);
    }

    /// Asks for the folder of the results of the task at `index`, and sends it then.
    fn begin_task(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        let shown = self.shown_tasks(window).into_iter().nth(index);
        let Some(ShownTask { key, form }) = shown.filter(|_| self.task_gate() == CloudTaskGate::Ready) else {
            return Ok(());
        };
        let current = AccountNow { epoch: self.account.epoch(), id: self.cloud_account() };
        let runs = self.runs_of_mine();
        let is_begun = self.on_task(window, &key, |page| {
            let is_busy = matches!(page.step, TaskStep::Choosing { .. } | TaskStep::Sending)
                || page.run_for_form(&form, current.id.as_ref(), &runs).is_some_and(|run| !binding::is_over(run));
            let Some(prepared) = form.prepare(&page.typed, &current).filter(|_| !is_busy) else { return false };
            (page.step, page.failure, page.is_quiet, page.is_copied) =
                (TaskStep::Choosing { prepared }, None, false, false);
            true
        });
        if is_begun == Some(true) {
            self.windows.ask_system(window, SystemAsk::TaskFolder(key));
        }
        Ok(())
    }

    /// The folder for the results of the task `key` was chosen, or none was.
    fn send_task(&mut self, window: WindowId, key: TaskKey, folder: Option<PathBuf>) -> Result<(), HostError> {
        let step = self.on_task(window, &key, |page| std::mem::take(&mut page.step));
        let (Some(TaskStep::Choosing { prepared }), Some(folder)) = (step, folder) else { return Ok(()) };
        // `codepuppy-cloud` alone decides whether the originating account & epoch still authorize dispatch.
        let current = AccountNow { epoch: self.account.epoch(), id: self.cloud_account() };
        prepared.check_current(&current).map_err(HostError::Cloud)?;
        let account = prepared.account().clone();
        let desk = self.cloud_desk()?;
        let catalog = I18nCatalog::new(self.kernel.locale);
        let work = move |desk: &CloudDesk| {
            let real = directory_identity(&folder).ok().map(|real| real.canonical);
            let real = real.and_then(|real| CanonicalDirectory::new(real.to_str()?).ok());
            let Some(folder) = real else {
                return Sent::Failed(trouble(Message::CloudTaskNoFolder, None));
            };
            let (_, call) = match prepared.authorize(&desk.current_account(), folder) {
                Ok(authorized) => authorized,
                Err(error) => return sent(Err(error), &catalog),
            };
            sent(desk.send(&call), &catalog)
        };
        let (own_key, lost_key) = (key.clone(), key.clone());
        let settle = move |own: &mut Own<'_, CloudScope>, effects: &mut Effects, came: Sent| {
            own.admissions_are_old();
            effects.look_again(CloudEffect::FollowTasks);
            let page = own.window(window).and_then(|part| part.tasks.get_mut(&own_key))?;
            if page.step != TaskStep::Sending {
                return None;
            }
            let (step, failure, error) = match came {
                Sent::Taken(request) => (TaskStep::Sent { request, account }, None, None),
                Sent::Failed(failure) => (TaskStep::Open, Some(failure), None),
                Sent::Left => (TaskStep::Open, None, None),
                Sent::Error(error) => (TaskStep::Open, None, Some(error.into())),
            };
            (page.step, page.is_quiet, page.failure) = (step, failure.is_some(), failure);
            error
        };
        let job = cloud_job(Some(window), desk, work, settle).within(&[Scope::Account]);
        let job = job.if_lost(move |own, standing, effects| {
            effects.look_again(CloudEffect::FollowTasks);
            let Some(page) = own.window(window).and_then(|part| part.tasks.get_mut(&lost_key)) else { return };
            // It may have left. The ledger keeps it, and pressed again it is asked for under its key.
            let failure = standing.is_current().then(|| trouble(Message::CloudTaskUnknownSend, None));
            (page.step, page.failure) = (TaskStep::Open, failure);
        });
        self.submit(job)?;
        self.on_task(window, &key, |page| page.step = TaskStep::Sending);
        Ok(())
    }

    /// Asks the platform about the kinds of work whose forms are shown. Returns whether it asked.
    pub(super) fn ask_admissions(&mut self) -> bool {
        let (epoch, now) = (self.account.epoch(), self.cloud.host.clock.monotonic());
        self.cloud.admissions.retain(|_, known| known.epoch == epoch);
        let is_ready = self.task_gate() == CloudTaskGate::Ready;
        for window in self.windows.ids() {
            let shown = if is_ready { self.shown_tasks(window) } else { Vec::new() };
            let shown: BTreeSet<_> = shown.into_iter().map(|shown| shown.form.kind).collect();
            let mut own = self.own::<CloudScope>();
            let before = own.window(window).map(|part| std::mem::replace(&mut part.shown, shown.clone()));
            let before = before.unwrap_or_default();
            for kind in shown {
                let is_new = !before.contains(&kind);
                let known = self.cloud.admissions.entry(kind).or_insert_with(|| Admission {
                    epoch,
                    said: Said::Asked,
                    last: None,
                    at: now,
                    is_due: true,
                    is_asked: false,
                });
                known.is_due |= is_new && now.saturating_elapsed_since(known.at) > ADMISSION_NANOS;
            }
        }
        let is_shown = |kind: &String| self.windows.values().any(|state| state.parts.cloud().shown.contains(kind));
        let due =
            self.cloud.admissions.iter().filter(|(kind, known)| known.is_due && !known.is_asked && is_shown(kind));
        let due: Vec<String> = due.map(|(kind, _)| kind.clone()).collect();
        due.into_iter().fold(false, |any, kind| self.ask_admission(kind, epoch) | any)
    }

    fn ask_admission(&mut self, kind: String, epoch: AccountEpoch) -> bool {
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let call = CloudToolCall {
            task: Some(kind.clone()),
            ..CloudToolCall::new(FirstPartyCloudTool::AccountStatus, Vec::new())
        };
        let (answered, lost) = (kind.clone(), kind.clone());
        let job = cloud_job(
            None,
            desk,
            move |desk| (asked_of(desk.send(&call)), desk.clock.monotonic()),
            move |own: &mut Own<'_, CloudScope>, _, (said, at)| {
                let known = own.admissions.get_mut(&answered).filter(|known| known.epoch == epoch)?;
                if let Said::Told(admission) = &said {
                    known.last = Some(admission.clone());
                }
                (known.said, known.at, known.is_asked) = (said, at, false);
                None
            },
        );
        let job = job.within(&[Scope::Account]).lost_untold().if_lost(move |own, _, _| {
            if let Some(known) = own.admissions.get_mut(&lost).filter(|known| known.epoch == epoch) {
                (known.said, known.is_asked) = (Said::Nothing, false);
            }
        });
        if self.submit(job).is_err() {
            return false;
        }
        if let Some(known) = self.cloud.admissions.get_mut(&kind) {
            (known.said, known.is_due, known.is_asked) = (Said::Asked, false, true);
        }
        true
    }

    /// The task the form at `index` of `window` sent or recovered.
    fn task_run(&self, window: WindowId, index: usize) -> Option<(TaskKey, RunActivity)> {
        let ShownTask { key, form } = self.shown_tasks(window).into_iter().nth(index)?;
        let blank = TaskPage::default();
        let page = self.windows.get(&window)?.parts.cloud().tasks.get(&key).unwrap_or(&blank);
        Some((key, page.run_for_form(&form, self.cloud_account().as_ref(), &self.runs_of_mine())?.clone()))
    }

    fn bind_task_job(&mut self, window: WindowId, index: usize) -> Option<CloudJobId> {
        let (key, run) = self.task_run(window, index)?;
        let (job, request, account) = (run.job?, run.request_id, run.account);
        self.on_task(window, &key, |p| (p.step, p.failure) = (TaskStep::Sent { request, account }, None));
        Some(job)
    }

    /// Has the cloud stop the task of the form at `index`. The form says why it could not.
    fn cancel_task(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        self.bind_task_job(window, index).map_or(Ok(()), |job| self.stop_job(Some(window), job))
    }

    /// Asks the domain to deliver the files of the task at `index` immediately without resending it.
    fn retry_task_files(&mut self, window: WindowId, index: usize) {
        if self.bind_task_job(window, index).zip(self.cloud.host.read()).is_some_and(|(job, jobs)| jobs.hurry(&job)) {
            self.follow_cloud_tasks();
        }
    }

    fn copy_answer(&mut self, window: WindowId, index: usize) {
        let Some((key, run)) = self.task_run(window, index) else { return };
        let Some(text) = run.answer else { return };
        self.windows.ask_system(window, SystemAsk::Copy { text, is_chat: false });
        self.on_task(window, &key, |page| page.is_copied = true);
    }

    fn open_task_file(&mut self, window: WindowId, index: usize, file: usize) -> Result<(), HostError> {
        let Some((_, run)) = self.task_run(window, index) else { return Ok(()) };
        let Some((folder, path)) = run.order.map(|o| o.folder).zip(run.saved_files.get(file).cloned()) else {
            return Ok(());
        };
        self.open_file_of(window, folder, path)
    }
}

impl DesktopHost {
    /// A press on one of the forms the abilities page of `window` shows.
    pub(in crate::application) fn cloud_task_action(
        &self,
        window: WindowId,
        action: CloudTaskAction,
    ) -> Result<(), HostError> {
        if let CloudTaskAction::GoOn { way: CloudTaskWay::SignIn, .. } = action {
            let edition = self.core.borrow().account.edition().unwrap_or_default();
            return self.account_action(window, AccountAction::SignIn(edition));
        }
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        match action {
            CloudTaskAction::Choose { field, option } => {
                if let Some((key, field)) = core.task_field(window, field)
                    && let TaskControl::Choice { options, .. } = &field.control
                {
                    let value = option.and_then(|option| options.get(option)).map(|(value, _)| value.clone());
                    core.fill_in_task(window, &key, field.name, value);
                }
                Ok(())
            }
            CloudTaskAction::Start(task) => core.begin_task(window, task),
            CloudTaskAction::Cancel(task) => core.cancel_task(window, task),
            CloudTaskAction::CopyAnswer(task) => {
                core.copy_answer(window, task);
                Ok(())
            }
            CloudTaskAction::OpenFile { task, file } => core.open_task_file(window, task, file),
            CloudTaskAction::GoOn { task, way: CloudTaskWay::Retry } => {
                core.retry_task_files(window, task);
                Ok(())
            }
            CloudTaskAction::GoOn { way: CloudTaskWay::TopUp, .. } => core.open_web(window, WebPage::TopUp),
            CloudTaskAction::GoOn { .. } => core.open_web(window, WebPage::Account),
        }
    }

    /// The dialog [`SystemAsk::TaskFolder`] opened in `window` was closed: with a folder, without one, or it
    /// never came.
    pub(crate) fn task_folder_chosen(
        &self,
        window: WindowId,
        key: TaskKey,
        chosen: Result<Option<PathBuf>, SystemFailure>,
    ) {
        let mut core = self.core.borrow_mut();
        let done = match chosen {
            Ok(folder) => core.send_task(window, key, folder),
            Err(_) => {
                let failure = trouble(Message::CloudTaskNoFolder, None);
                core.on_task(window, &key, |page| (page.step, page.failure) = (TaskStep::Open, Some(failure)));
                Ok(())
            }
        };
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
