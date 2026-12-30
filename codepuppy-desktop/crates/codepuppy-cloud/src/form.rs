//! The form of a cloud task in one window: what was filled in, how far it is itself, and which task came of it. How far
//! that task is, the ledger of the runs says ([`RunActivity::stage`]).

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountId, RequestId};

use crate::AccountNow;
use crate::activity::RunActivity;
use crate::chosen_files::UploadPreview;
use crate::tasks::{PreparedTask, TaskForm};

/// How far a form is itself. What the cloud says of its task is not kept here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FormStep {
    #[default]
    Open,
    /// The user chooses the folder for the results of this task, or files of a project that go with it. It stays bound to
    /// the sign-in it was filled in for.
    Choosing { prepared: PreparedTask },
    /// The user is asked whether the files they chose for it may leave.
    Asking { prepared: Box<PreparedTask>, preview: UploadPreview },
    /// The task is on its way.
    Sending,
    /// The cloud took the task under this request of `account`.
    Sent { request: RequestId, account: AccountId },
}

/// What a form shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormShows<'a> {
    /// Nothing but what is filled in.
    Open,
    /// The folder is being chosen, or the task is on its way.
    Sending,
    /// How far this task is.
    Run(&'a RunActivity),
}

/// What came of sending a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormSent<F, W> {
    Taken {
        request: RequestId,
        went: Option<W>,
    },
    /// The user is asked about the files first.
    Asks(Box<PreparedTask>, UploadPreview),
    Failed(F),
    /// Nothing came of it that this form says.
    Nothing,
}

/// What a window has in one form. `F` is what its page says of what went wrong, and `W` what of a project a task works
/// on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormPage<F, W> {
    /// What was filled in, by field.
    pub typed: BTreeMap<String, String>,
    pub step: FormStep,
    pub failure: Option<F>,
    /// What of a project the last task of it works on.
    pub went: Option<W>,
    /// The task itself was refused. What the platform said before it counts again after the next change.
    pub is_quiet: bool,
    pub is_copied: bool,
}

impl<F, W> Default for FormPage<F, W> {
    fn default() -> Self {
        let (typed, step) = (BTreeMap::new(), FormStep::Open);
        Self { typed, step, failure: None, went: None, is_quiet: false, is_copied: false }
    }
}

impl<F, W> FormPage<F, W> {
    /// The run this form shows: the one it sent, or while it sent none the newest of `account` that needs the user.
    pub fn run<'a>(
        &self,
        form: &TaskForm,
        account: Option<&AccountId>,
        runs: &'a [RunActivity],
    ) -> Option<&'a RunActivity> {
        match &self.step {
            FormStep::Sent { request, account } => form.attached_run(Some((request, account)), None, runs),
            FormStep::Open | FormStep::Asking { .. } => form.attached_run(None, account, runs),
            FormStep::Choosing { .. } | FormStep::Sending => None,
        }
    }

    /// What the form shows, whose run is `run` ([`Self::run`]).
    pub const fn shows<'a>(&self, run: Option<&'a RunActivity>) -> FormShows<'a> {
        match (&self.step, run) {
            (FormStep::Choosing { .. } | FormStep::Sending, _) => FormShows::Sending,
            (FormStep::Open | FormStep::Asking { .. } | FormStep::Sent { .. }, Some(run)) => FormShows::Run(run),
            (FormStep::Open | FormStep::Asking { .. } | FormStep::Sent { .. }, None) => FormShows::Open,
        }
    }

    /// The user filled in `field`, or took back what was in it.
    pub fn fill_in(&mut self, field: String, value: Option<String>) {
        match value {
            Some(value) => self.typed.insert(field, value),
            None => self.typed.remove(&field),
        };
        self.is_quiet = false;
    }

    /// Begins what is filled in, once: not while it is on its way, nor while its task still runs. Says whether a folder is
    /// to be chosen for the results; `None` when nothing begins.
    pub fn begin(&mut self, form: &TaskForm, runs: &[RunActivity], current: &AccountNow) -> Option<bool> {
        let run = self.run(form, current.id.as_ref(), runs);
        let is_busy = matches!(self.step, FormStep::Choosing { .. } | FormStep::Sending)
            || run.is_some_and(|run| !run.may_begin_from_form());
        let values = form.effective_values(&self.typed, run);
        let prepared = form.prepare_or_reask(&values, run, current).filter(|_| !is_busy)?;
        let needs_folder = prepared.needs_folder();
        let typed = std::mem::take(&mut self.typed);
        *self = Self { typed, step: FormStep::Choosing { prepared }, ..Self::default() };
        Some(needs_folder)
    }

    /// The dialog is closed, `has_chosen` if with a folder or files. Returns the task that goes on.
    pub fn chosen(&mut self, has_chosen: bool) -> Option<PreparedTask> {
        match std::mem::take(&mut self.step) {
            FormStep::Choosing { prepared } => Some(prepared).filter(|task| has_chosen || !task.needs_folder()),
            _ => None,
        }
    }

    /// No dialog came, for which `failure` is what the page says.
    pub fn was_not_asked(&mut self, failure: F) {
        (self.step, self.failure) = (FormStep::Open, Some(failure));
    }

    /// The user answered whether the files may leave. Returns the task that goes on.
    pub fn answered(&mut self, is_agreed: bool) -> Option<PreparedTask> {
        match std::mem::take(&mut self.step) {
            FormStep::Asking { prepared, .. } => is_agreed.then_some(*prepared),
            step => {
                self.step = step;
                None
            }
        }
    }

    pub fn sends(&mut self) {
        self.step = FormStep::Sending;
    }

    /// What came of it for `account`, if the form still waits for that.
    pub fn settle(&mut self, account: AccountId, came: FormSent<F, W>) {
        if self.step != FormStep::Sending {
            return;
        }
        (self.step, self.failure, self.went) = match came {
            FormSent::Taken { request, went } => (FormStep::Sent { request, account }, None, went),
            FormSent::Asks(prepared, preview) => (FormStep::Asking { prepared, preview }, None, None),
            FormSent::Failed(failure) => (FormStep::Open, Some(failure), None),
            FormSent::Nothing => (FormStep::Open, None, None),
        };
        self.is_quiet = self.failure.is_some();
    }

    /// Nobody will say what came of it. `failure`: what the page says of that, if it still is the one of the account.
    pub fn lost(&mut self, failure: Option<F>) {
        (self.step, self.failure) = (FormStep::Open, failure);
    }

    /// It shows how `run` goes on.
    pub fn follows(&mut self, run: &RunActivity) {
        let (request, account) = (run.request_id.clone(), run.account.clone());
        (self.step, self.failure) = (FormStep::Sent { request, account }, None);
    }

    /// The task of `request` if this form sent it.
    pub fn has_sent(&self, request: &RequestId) -> bool {
        matches!(&self.step, FormStep::Sent { request: sent, .. } if sent == request)
    }

    /// The user put the task of `request` aside. The form starts anew if it showed that.
    pub fn put_aside(&mut self, request: &RequestId) {
        if self.step == FormStep::Open || self.has_sent(request) {
            *self = Self::default();
        }
    }

    /// Its window was closed for a while. Nobody heard meanwhile what came of it. The ledger knows, and a task is started
    /// once.
    pub fn was_left_behind(&mut self) {
        if matches!(self.step, FormStep::Choosing { .. } | FormStep::Asking { .. } | FormStep::Sending) {
            self.step = FormStep::Open;
        }
    }

    /// What `current` is asked of the files it chose. Nobody else is asked about the files of an account.
    pub fn asks(&self, current: &AccountNow) -> Option<&UploadPreview> {
        match &self.step {
            FormStep::Asking { prepared, preview } => prepared.check_current(current).is_ok().then_some(preview),
            _ => None,
        }
    }
}
