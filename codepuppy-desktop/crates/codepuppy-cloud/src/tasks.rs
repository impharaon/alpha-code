//! What a cloud ability of the catalog asks for before it runs, and the task it becomes. The signed
//! definition decides both: a described form (`fields`, `packages/codepuppy-kernel/src/plugin-package.ts`)
//! names every field with its bounds, the older one (`inputContract`) only which texts the ability takes.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationRunId, CanonicalDirectory, ProjectId, RequestId, SessionId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{RunActivity, RunPhase};
use crate::calls::Hearer;
use crate::chosen_files::{self, ChosenFile, FilesRefusal, UploadPreview};
use crate::envelope::{self, FILES};
use crate::jobs::{CloudContext, CloudJobService, DispatchOutcome};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, IdempotencyKey, PayloadClass};
use crate::{AccountNow, DomainError};

/// The ability that checks changes of code; it takes them from a project and not from a field.
pub const CODE_REVIEW: &str = "code-review";
/// What the cloud calls these changes.
const CHANGES: &str = "diff";
/// The ability that writes an Office document. Which one is what the entry is called.
const OFFICE: &str = "office-report";

/// How a field is filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskControl {
    Text {
        /// It takes several lines.
        is_long: bool,
        /// How many letters it takes at least and at the most.
        least: usize,
        most: Option<usize>,
    },
    /// One of these values, each with what it is called.
    Choice { options: Vec<(String, String)>, default: Option<String> },
}

/// One thing the user fills in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskField {
    /// What the cloud calls it.
    pub name: String,
    /// What the publisher calls it; the older form does not say.
    pub label: Option<String>,
    pub help: Option<String>,
    pub is_required: bool,
    pub control: TaskControl,
}

impl TaskField {
    /// What `values` have for it, as it is sent: the cloud counts a text without the room around it.
    fn value<'a>(&'a self, values: &'a BTreeMap<String, String>) -> &'a str {
        let value = values.get(&self.name).map(String::as_str);
        match &self.control {
            TaskControl::Text { .. } => value.unwrap_or_default().trim(),
            TaskControl::Choice { default, .. } => value.or(default.as_deref()).unwrap_or_default(),
        }
    }

    fn is_filled(&self, values: &BTreeMap<String, String>) -> bool {
        let value = self.value(values);
        if value.is_empty() {
            return !self.is_required;
        }
        match &self.control {
            TaskControl::Text { least, most, .. } => {
                // The registry counts as the browser does.
                let letters = value.encode_utf16().count();
                letters >= *least && most.is_none_or(|most| letters <= most)
            }
            TaskControl::Choice { options, .. } => options.iter().any(|(known, _)| known == value),
        }
    }
}

/// What keeps a task from being sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lacks<'a> {
    /// Nothing was filled in there.
    Empty(&'a TaskField),
    /// What was filled in is not taken.
    Unfit(&'a TaskField),
}

/// The form of one cloud ability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskForm {
    /// The kind of work the cloud knows it as.
    pub kind: String,
    pub fields: Vec<TaskField>,
    /// What goes to the cloud, one line each, where the form itself says it.
    pub sends: Vec<String>,
    /// What the publisher set and nobody changes.
    fixed: Map<String, Value>,
    budget: Option<Value>,
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

fn list(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
}

fn count(value: Option<&Value>) -> Option<usize> {
    value.and_then(Value::as_u64).and_then(|count| usize::try_from(count).ok())
}

impl TaskForm {
    /// Parses a cloud ability catalog entry matching `only` (`id` + `TaskForm`).
    pub fn catalog_entry(entry: &Value, only: Option<&str>) -> Option<(String, Self)> {
        let form = Self::of(entry)?;
        let id = entry.get("id")?.as_str().filter(|id| only.is_none_or(|only| only == *id))?;
        Some((id.to_owned(), form))
    }

    /// Whether it works on the changes of a project. The user chooses that project, and fills in nothing.
    pub fn takes_changes(&self) -> bool {
        self.kind == CODE_REVIEW
    }

    /// Finds the `RunActivity` attached to this form: an explicitly sent request of this window,
    /// or after a restart the newest attention-needing run of `account` for `self.kind`.
    pub fn attached_run<'a>(
        &self,
        sent: Option<(&RequestId, &AccountId)>,
        account: Option<&AccountId>,
        runs: &'a [RunActivity],
    ) -> Option<&'a RunActivity> {
        match sent {
            Some((req, acct)) => runs.iter().find(|r| (&r.request_id, &r.account) == (req, acct)),
            None => runs.iter().find(|r| account.is_some_and(|a| r.reattaches_to(a, &self.kind))),
        }
    }

    /// Merges live `typed` form inputs over any persisted `request_body` of an unconfirmed `run`.
    pub fn effective_values(
        &self,
        typed: &BTreeMap<String, String>,
        run: Option<&RunActivity>,
    ) -> BTreeMap<String, String> {
        let mut values = run
            .filter(|r| r.phase == RunPhase::Unconfirmed)
            .and_then(|r| r.request_body.as_deref())
            .map(|body| self.typed_from_body(body))
            .unwrap_or_default();
        for (k, v) in typed {
            values.insert(k.clone(), v.clone());
        }
        values
    }

    /// The form of the `entry` of a package; `None` when it is no cloud ability.
    pub fn of(entry: &Value) -> Option<Self> {
        let behavior = entry.get("behavior").filter(|_| entry.get("kind").and_then(Value::as_str) == Some("cloud"))?;
        let kind = text(behavior.get("pipelineKind"))?;
        if behavior.get("fields").is_some() {
            return Self::described(kind, behavior);
        }
        let mut fixed = Map::new();
        if kind == OFFICE {
            let format = match entry.get("id").and_then(Value::as_str)? {
                "cloud:word" => "docx",
                "cloud:excel" => "xlsx",
                "cloud:powerpoint" => "pptx",
                _ => return None,
            };
            fixed.insert(String::from("format"), json!(format));
        }
        let field = |own: &Value| {
            let field = own.get("field")?.as_str()?;
            let name = field.strip_prefix("input.").unwrap_or(field).to_owned();
            let is_required = own.get("required").and_then(Value::as_bool) == Some(true);
            let control = TaskControl::Text { is_long: true, least: 0, most: None };
            Some(TaskField { name, label: None, help: text(own.get("description")), is_required, control })
        };
        let fields = list(behavior.get("inputContract")).filter_map(field);
        let is_read = |field: &TaskField| kind == CODE_REVIEW && field.name == CHANGES;
        let fields = fields.filter(|field| !fixed.contains_key(&field.name) && !is_read(field)).collect();
        Some(Self { kind, fields, sends: Vec::new(), fixed, budget: behavior.get("budgetDefaults").cloned() })
    }

    fn described(kind: String, behavior: &Value) -> Option<Self> {
        let field = |own: &Value| {
            let control = match own.get("control")?.as_str()? {
                "select" => {
                    let option = |option: &Value| Some((text(option.get("value"))?, text(option.get("label"))?));
                    let options = list(own.get("options")).map(option).collect::<Option<_>>()?;
                    TaskControl::Choice { options, default: text(own.get("default")) }
                }
                control @ ("text" | "textarea") => TaskControl::Text {
                    is_long: control == "textarea",
                    least: count(own.get("minChars")).unwrap_or_default(),
                    most: count(own.get("maxChars")),
                },
                _ => return None,
            };
            Some(TaskField {
                name: text(own.get("name"))?,
                label: text(own.get("label")),
                help: text(own.get("help")),
                is_required: own.get("required").and_then(Value::as_bool).unwrap_or_default(),
                control,
            })
        };
        Some(Self {
            fields: list(behavior.get("fields")).map(field).collect::<Option<_>>()?,
            sends: list(behavior.get("upstreamData")).filter_map(|line| text(Some(line))).collect(),
            fixed: list(behavior.get("fixed"))
                .map(|own| Some((text(own.get("name"))?, own.get("value")?.clone())))
                .collect::<Option<_>>()?,
            // The cloud sets the budget of such a task itself.
            budget: None,
            kind,
        })
    }

    /// What `values` still lack.
    pub fn lacks(&self, values: &BTreeMap<String, String>) -> Option<Lacks<'_>> {
        let field = self.fields.iter().find(|field| !field.is_filled(values))?;
        Some(if field.value(values).is_empty() { Lacks::Empty(field) } else { Lacks::Unfit(field) })
    }

    /// The task `values` ask for, as `cloud_dispatch` takes it. What was left empty is not sent.
    pub fn compose(&self, values: &BTreeMap<String, String>) -> Option<Vec<u8>> {
        if self.lacks(values).is_some() {
            return None;
        }
        let mut input = self.fixed.clone();
        for field in &self.fields {
            let value = field.value(values);
            if !value.is_empty() {
                input.insert(field.name.clone(), json!(value));
            }
        }
        self.with_input(input)
    }

    /// The task with this `input`.
    pub fn with_input(&self, input: Map<String, Value>) -> Option<Vec<u8>> {
        let mut task = json!({
            "autonomy": "pipeline", "kind": self.kind, "input": input, "constraints": { "network": "restricted" },
        });
        if let Some(budget) = &self.budget {
            task["budget"] = budget.clone();
        }
        serde_json::to_vec(&task).ok()
    }

    /// Composes `values` into a [`PreparedTask`] bound to the sign-in `current` (`AccountId` and
    /// `AccountEpoch`). Returns `None` when the form is incomplete or nobody is signed in.
    pub fn prepare(&self, values: &BTreeMap<String, String>, current: &AccountNow) -> Option<PreparedTask> {
        let account = current.id.clone()?;
        let task = self.compose(values)?;
        Some(PreparedTask {
            task,
            kind: self.kind.clone(),
            account,
            epoch: current.epoch,
            resend_of: None,
            folder: None,
            changes: if self.takes_changes() { Changes::Unread { asked_before: None } } else { Changes::None },
            project: None,
        })
    }

    /// Restores the field values (`input.<field>`) from a persisted task request body so an
    /// unconfirmed run reattached after a restart shows what was filled in (I-46).
    pub fn typed_from_body(&self, body: &[u8]) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Ok(parsed) = serde_json::from_slice::<Value>(body) else { return out };
        let Some(input) = parsed.get("input").and_then(Value::as_object) else { return out };
        for field in &self.fields {
            if let Some(val) = input.get(&field.name).and_then(Value::as_str) {
                out.insert(field.name.clone(), val.to_owned());
            }
        }
        out
    }

    fn is_what_was_sent(&self, values: &BTreeMap<String, String>, body: &[u8]) -> bool {
        let sent = self.typed_from_body(body);
        self.fields.iter().all(|field| field.value(values) == field.value(&sent))
    }

    /// Prepares a re-ask of an existing [`RunPhase::Unconfirmed`] run under its original
    /// `request_id` and persisted body when `values` still are what that unconfirmed task was sent
    /// with (I-46). Filled in otherwise, they are a task of their own.
    pub fn prepare_or_reask(
        &self,
        values: &BTreeMap<String, String>,
        unconfirmed: Option<&RunActivity>,
        current: &AccountNow,
    ) -> Option<PreparedTask> {
        if self.takes_changes() {
            // Whether it is the same wish the changes say, which are not read yet.
            let run = unconfirmed
                .filter(|run| run.phase == RunPhase::Unconfirmed && current.id.as_ref() == Some(&run.account));
            let asked_before = run.and_then(|run| {
                Some(Box::new(AskedBefore {
                    request: run.request_id.clone(),
                    body: run.request_body.clone()?,
                    folder: run.order.as_ref()?.folder.clone(),
                }))
            });
            let changes = Changes::Unread { asked_before };
            return self.prepare(values, current).map(|prepared| PreparedTask { changes, ..prepared });
        }
        if let Some(run) = unconfirmed.filter(|r| r.phase == RunPhase::Unconfirmed)
            && let Some(body) = &run.request_body
            && self.is_what_was_sent(values, body)
        {
            let account = current.id.clone().filter(|a| *a == run.account)?;
            return Some(PreparedTask {
                task: body.clone(),
                kind: self.kind.clone(),
                account,
                epoch: current.epoch,
                resend_of: Some(run.request_id.clone()),
                folder: run.order.as_ref().map(|order| order.folder.clone()),
                changes: Changes::None,
                project: None,
            });
        }
        self.prepare(values, current)
    }
}

/// A task composed for one sign-in, waiting for its result folder before dispatch (I-46).
/// Any change of account or sign-in epoch freezes it with [`DomainError::StaleEpoch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedTask {
    task: Vec<u8>,
    kind: String,
    account: AccountId,
    epoch: AccountEpoch,
    resend_of: Option<RequestId>,
    folder: Option<CanonicalDirectory>,
    changes: Changes,
    /// The project what it has is of. It leaves with that only where the user agreed for the project
    /// ([`UploadConsentLedger::agree`](crate::UploadConsentLedger::agree)).
    project: Option<ProjectId>,
}

/// What a task has of a project: its changes, or files of it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Changes {
    /// It takes nothing, or has it.
    None,
    /// It is not sent before it has them.
    Unread {
        /// The task before, which the cloud never answered for.
        asked_before: Option<Box<AskedBefore>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AskedBefore {
    request: RequestId,
    body: Vec<u8>,
    folder: CanonicalDirectory,
}

impl PreparedTask {
    /// Whether the changes of the chosen project are still to be read, for [`Self::with_changes`], or files of it, for
    /// [`Self::with_files`].
    pub const fn lacks_changes(&self) -> bool {
        matches!(self.changes, Changes::Unread { .. })
    }

    /// The task with the `changes` of `project`, which is in `folder`. The same changes of the same project as the cloud
    /// never answered for are the same wish, which is not paid for twice.
    pub fn with_changes(mut self, changes: &str, project: ProjectId, folder: &CanonicalDirectory) -> Option<Self> {
        let Changes::Unread { asked_before } = std::mem::replace(&mut self.changes, Changes::None) else {
            return Some(self);
        };
        self.project = Some(project);
        let mut task: Value = serde_json::from_slice(&self.task).ok()?;
        task["input"][CHANGES] = json!(changes);
        let is_the_same = |before: &AskedBefore| {
            before.folder == *folder && serde_json::from_slice::<Value>(&before.body).is_ok_and(|body| body == task)
        };
        if let Some(before) = asked_before.filter(|before| is_the_same(before)) {
            (self.task, self.resend_of) = (before.body, Some(before.request));
        } else {
            self.task = serde_json::to_vec(&task).ok()?;
        }
        Some(self)
    }

    /// The task with `files` of `project` in `folder`, where its results go, and what the user reads before it leaves.
    /// `created_at` is now, as RFC 3339 has it. The same files as the cloud never answered for are the same wish.
    pub fn with_files(
        mut self,
        files: Vec<ChosenFile>,
        project: ProjectId,
        folder: &CanonicalDirectory,
        created_at: &str,
        limits: &CheckedLimits,
    ) -> Result<(Self, UploadPreview), FilesRefusal> {
        let most = limits.payload_limit(PayloadClass::Control);
        let (upload, preview) = chosen_files::upload(files, self.account.as_str(), created_at, most)?;
        let is_the_same = |before: &AskedBefore| {
            let body = serde_json::from_slice::<Value>(&before.body).unwrap_or_default();
            before.folder == *folder && body[FILES]["files"] == upload["files"]
        };
        match std::mem::replace(&mut self.changes, Changes::None) {
            Changes::Unread { asked_before: Some(before) } if is_the_same(&before) => {
                (self.task, self.resend_of) = (before.body, Some(before.request));
            }
            _ => {
                let mut task: Value = serde_json::from_slice(&self.task).unwrap_or_default();
                task[FILES] = upload;
                self.task = task.to_string().into_bytes();
            }
        }
        (self.folder, self.project) = (Some(folder.clone()), Some(project));
        let sealed = envelope::seal(&self.task, &IdempotencyKey::of(""), true).map_err(|_| FilesRefusal::TooLarge)?;
        let size = u64::try_from(sealed.len()).unwrap_or(u64::MAX);
        if size > most { Err(FilesRefusal::TooLarge) } else { Ok((self, preview)) }
    }

    pub const fn account(&self) -> &AccountId {
        &self.account
    }

    pub const fn epoch(&self) -> AccountEpoch {
        self.epoch
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The project what it has is of, if it has something of one.
    pub const fn project(&self) -> Option<&ProjectId> {
        self.project.as_ref()
    }

    /// The task whose results are saved in `folder`, unless it had a folder when it was sent first.
    #[must_use]
    pub fn saved_in(mut self, folder: CanonicalDirectory) -> Self {
        self.folder.get_or_insert(folder);
        self
    }

    /// Whether a result folder still needs to be chosen before sending: false when asking again for
    /// a task that already recorded its folder on the first send.
    pub const fn needs_folder(&self) -> bool {
        self.folder.is_none()
    }

    /// Verifies that the exact sign-in (`AccountEpoch` and `AccountId`) that started this task is
    /// still active.
    pub fn check_current(&self, current: &AccountNow) -> Result<(), DomainError> {
        if current.epoch == self.epoch && current.id.as_ref() == Some(&self.account) {
            Ok(())
        } else {
            Err(DomainError::StaleEpoch)
        }
    }

    /// Authorizes dispatch for `folder` only if the exact originating sign-in is still active.
    pub fn authorize(
        self,
        current: &AccountNow,
        folder: CanonicalDirectory,
    ) -> Result<(AccountId, CloudToolCall), DomainError> {
        self.check_current(current)?;
        if self.lacks_changes() {
            return Err(DomainError::InvalidCall);
        }
        let folder = self.folder.unwrap_or(folder);
        let order = TaskOrder { kind: Some(self.kind), folder, session: None, run: None };
        let has_files = envelope::has_files(&self.task);
        let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, self.task);
        let call = CloudToolCall { order: Some(order), has_files, project: self.project, ..call };
        Ok((self.account, call))
    }
}

/// What is done when the user presses to try an entry of the cloud work list again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    /// The cloud never said whether it has the task of this request: it is asked again as it was
    /// ([`CloudJobService::resend_persisted`]).
    AskAgain(RequestId),
    /// What was made is fetched now.
    Fetch,
    /// It is on its way, or there is nothing to be had.
    Nothing,
}

impl CloudJobService {
    /// Sends `prepared`, whose results belong in `folder`, for the exact sign-in it was composed for. One the cloud
    /// said nothing about keeps the identity it was first sent with; any other is a task of its own.
    pub fn send_task(
        &self,
        prepared: PreparedTask,
        folder: CanonicalDirectory,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let resend_of = prepared.resend_of.clone();
        let (_, call) = prepared.authorize(&ctx.account.current(), folder)?;
        match resend_of {
            Some(first) => self.send_again(&first, &call, planner, ctx),
            None => self.call(&call, Hearer::Caller, planner, ctx).map(|answer| answer.outcome),
        }
    }

    /// Sends `prepared`, which has the folder its results are saved in ([`PreparedTask::saved_in`]).
    pub fn send_task_kept(
        &self,
        prepared: PreparedTask,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let folder = prepared.folder.clone().ok_or(DomainError::InvalidCall)?;
        self.send_task(prepared, folder, planner, ctx)
    }

    /// The user wants `run` tried again. Nothing that was paid for is paid for a second time: what the cloud has is
    /// fetched, and only a task it never answered for is asked for again.
    pub fn retry(&self, run: &RunActivity) -> Retry {
        if run.phase == RunPhase::Unconfirmed && run.request_body.is_some() {
            return Retry::AskAgain(run.request_id.clone());
        }
        let is_due = run.job.as_ref().is_some_and(|job| self.hurry(job)) || self.hurry_request(&run.request_id);
        if is_due { Retry::Fetch } else { Retry::Nothing }
    }
}

/// Where what a task makes belongs on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskOrder {
    /// The kind of work, as far as the one who ordered it said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The folder its files are saved in.
    pub folder: CanonicalDirectory,
    /// The chat that ordered it; none for a form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The run of an automation that worked in that chat then. What the task makes is for that run, and for nobody who
    /// goes on in the chat after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<AutomationRunId>,
}
