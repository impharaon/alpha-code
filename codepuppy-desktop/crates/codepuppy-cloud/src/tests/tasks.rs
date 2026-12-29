//! The forms of the cloud abilities, from the definitions the catalog publishes, and what the platform says
//! before a task is sent.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, ProjectId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use serde_json::{Value, json};

use super::{Harness, account, epoch, job};
use crate::activity::{RunActivity, RunPhase};
use crate::chosen_files::{ChosenFile, FilesRefusal};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::preflight::{TaskAdmission, Verdict};
use crate::tasks::{Lacks, PreparedTask, Retry, TaskControl, TaskForm, TaskOrder};
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{AccountEpochPort, Attempt, DomainError, Hearer};

/// The entry `id` of the package of cloud tasks as alpha-web published it.
pub(super) fn published(id: &str) -> Value {
    let bundle: Value =
        serde_json::from_str(include_str!("../../../../tests/samples/catalog-v2/snapshot.json")).unwrap();
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let payload: Value = serde_json::from_str(payload).unwrap();
    let packages = payload["packages"].as_array().unwrap();
    let mut entries = packages.iter().flat_map(|package| package["manifest"]["entries"].as_array().unwrap());
    entries.find(|entry| entry["id"] == id).unwrap().clone()
}

/// `packages/ui-mac/test-fixtures/catalog-v2/cloud-form.json`, as an entry.
fn described() -> Value {
    json!({ "id": "cloud:example", "kind": "cloud", "behavior": {
        "fields": [
            { "control": "textarea", "help": "What to generate.", "label": "Request", "maxChars": 4000, "minChars": 1,
              "name": "prompt", "required": true },
            { "control": "text", "label": "Title", "maxChars": 120, "name": "title", "required": false },
            { "control": "select", "default": "plain", "label": "Style", "name": "style", "required": true,
              "options": [{ "label": "Plain", "value": "plain" }, { "label": "Rich", "value": "rich" }] },
        ],
        "fixed": [{ "name": "format", "value": "html" }], "holdUsd": 1, "pipelineKind": "example-generate",
        "upstreamData": ["Sends the request, title and style you enter."],
    } })
}

pub(super) fn filled(values: &[(&str, &str)]) -> BTreeMap<String, String> {
    values.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
}

fn sent(form: &TaskForm, values: &[(&str, &str)]) -> Value {
    serde_json::from_slice(&form.compose(&filled(values)).unwrap()).unwrap()
}

#[test]
fn a_published_ability_asks_for_its_texts_and_sends_them_with_its_budget() {
    let form = TaskForm::of(&published("cloud:docs")).unwrap();
    let names: Vec<_> = form.fields.iter().map(|field| (field.name.as_str(), field.is_required)).collect();
    assert_eq!(names, [("code", true), ("type", false)]);
    assert_eq!(form.fields[1].help.as_deref(), Some("要生成的文档类型，如 readme 或 api；未指定时使用 readme。"));
    assert!(matches!(form.lacks(&filled(&[("code", "  \n")])), Some(Lacks::Empty(field)) if field.name == "code"));
    assert_eq!(form.compose(&filled(&[])), None);
    // What was left empty is not sent: the cloud has its own default.
    assert_eq!(
        sent(&form, &[("code", " fn main() {} \n"), ("type", " ")]),
        json!({
            "autonomy": "pipeline", "kind": "docs", "input": { "code": "fn main() {}" },
            "budget": { "max_iter": 25, "max_tokens": 300_000, "max_wall_clock_sec": 600 },
            "constraints": { "network": "restricted" },
        })
    );
    assert!(TaskForm::of(&json!({ "id": "skill:a", "kind": "skill" })).is_none());
}

#[test]
fn a_described_form_is_held_to_its_bounds_and_sends_what_the_publisher_set() {
    let form = TaskForm::of(&described()).unwrap();
    assert_eq!(form.sends, ["Sends the request, title and style you enter."]);
    assert!(matches!(&form.fields[2].control, TaskControl::Choice { options, default: Some(plain) }
        if options.len() == 2 && plain == "plain"));
    let long = "字".repeat(121);
    let unfit = filled(&[("prompt", "a page"), ("title", &long)]);
    assert!(matches!(form.lacks(&unfit), Some(Lacks::Unfit(field)) if field.name == "title"));
    let unknown = filled(&[("prompt", "a page"), ("style", "loud")]);
    assert!(matches!(form.lacks(&unknown), Some(Lacks::Unfit(field)) if field.name == "style"));
    assert_eq!(
        sent(&form, &[("prompt", "a page")]),
        json!({
            "autonomy": "pipeline", "kind": "example-generate", "constraints": { "network": "restricted" },
            "input": { "format": "html", "prompt": "a page", "style": "plain" },
        })
    );
}

#[test]
fn an_office_document_is_of_the_kind_its_entry_names() {
    let entry = |id: &str| {
        json!({ "id": id, "kind": "cloud", "behavior": { "pipelineKind": "office-report", "inputContract": [
            { "field": "input.topic", "description": "d", "required": true }, { "field": "input.format", "description": "f" },
        ] } })
    };
    let form = TaskForm::of(&entry("cloud:excel")).unwrap();
    assert_eq!(form.fields.len(), 1);
    assert_eq!(sent(&form, &[("topic", "t")])["input"], json!({ "format": "xlsx", "topic": "t" }));
    assert!(TaskForm::of(&entry("cloud:other")).is_none());
}

#[test]
fn the_platform_says_what_the_account_has_and_whether_the_task_is_taken() {
    // `value` of `vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json`.
    let mut status = json!({
        "schema_version": 1,
        "account": {
            "suspended": false,
            "plan": { "status": "active", "tier": "pro",
                      "window7d": { "remaining_credits": 16000, "limit_credits": 16000, "resets_in_min": 10080 } },
            "wallet": { "balance_fen": 100_000, "available_fen": 100_000 },
            "wallet_overflow": false, "admission": { "ok": true },
        },
        "task": {
            "task": "research", "estimate": { "available": false, "reason": "model.invoke.chat is billed on actual usage" },
            "reserve": { "action_id": "model.invoke.chat", "hold_fen": 475, "allowance_leg_fen": 475, "wallet_leg_fen": 0 },
            "admission": { "ok": true },
        },
    });
    let decode = |status: &Value| TaskAdmission::decode(&serde_json::to_vec(status).unwrap()).unwrap();
    let ready = TaskAdmission {
        available_fen: 100_000,
        week: Some((16_000, 16_000)),
        overflow: false,
        verdict: Some(Verdict::Taken),
        hold_fen: Some(475),
    };
    assert_eq!(decode(&status), ready);
    status["task"]["admission"] = json!({ "ok": false, "code": "account_wallet_insufficient", "reason": "refused" });
    status["account"]["plan"] = json!({ "status": "none", "tier": "free" });
    let refused = Some(Verdict::Refused(String::from("account_wallet_insufficient")));
    assert_eq!(decode(&status), TaskAdmission { week: None, verdict: refused, ..ready });
}

#[test]
fn i46_prepared_task_authorizes_only_exact_originating_account_and_epoch() {
    use crate::AccountNow;
    use codepuppy_contracts::entities::{AccountEpoch, AccountId};

    let form = TaskForm::of(&described()).unwrap();
    let values = filled(&[("prompt", "summarize")]);
    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();
    let a_epoch1 = AccountNow { epoch: AccountEpoch::new(1), id: Some(acct_a.clone()) };
    let b_epoch2 = AccountNow { epoch: AccountEpoch::new(2), id: Some(acct_b) };
    let a_epoch3 = AccountNow { epoch: AccountEpoch::new(3), id: Some(acct_a.clone()) };
    let signed_out = AccountNow { epoch: AccountEpoch::new(2), id: None };
    let folder = CanonicalDirectory::new("/work/out").unwrap();

    assert!(form.prepare(&values, &signed_out).is_none(), "signed out prepares nothing");
    let prepared = form.prepare(&values, &a_epoch1).unwrap();
    assert_eq!(prepared.check_current(&b_epoch2), Err(DomainError::StaleEpoch), "switched account freezes");
    assert_eq!(prepared.check_current(&a_epoch3), Err(DomainError::StaleEpoch), "re-signed-in same account freezes");
    assert_eq!(prepared.check_current(&signed_out), Err(DomainError::StaleEpoch));
    assert_eq!(prepared.clone().authorize(&b_epoch2, folder.clone()), Err(DomainError::StaleEpoch));
    assert_eq!(prepared.clone().authorize(&a_epoch3, folder.clone()), Err(DomainError::StaleEpoch));

    let (authorized_acct, call) = prepared.authorize(&a_epoch1, folder.clone()).unwrap();
    assert_eq!(authorized_acct, acct_a);
    assert_eq!(call.order.unwrap().folder, folder);
}

/// The task of the described form, which `service` sends for the first account with `said` for the cloud's answer.
fn send(
    h: &Harness,
    service: &CloudJobService,
    (prepared, folder): (PreparedTask, &str),
    said: Result<CloudAnswer, MutationFailure<CloudFailure>>,
) -> Result<DispatchOutcome, DomainError> {
    let (limits, mut consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    consents.agree(&prepared);
    h.transport.answer(said);
    let folder = CanonicalDirectory::new(folder).unwrap();
    service.send_task(prepared, folder, &CloudRequestPlanner::new(&limits, &consents), &h.ctx())
}

/// The project in `folder`.
pub(super) fn project_in(folder: &str) -> ProjectId {
    ProjectId::new(format!("prj_{}", folder.trim_start_matches('/').replace('/', "_"))).unwrap()
}

#[test]
fn a_task_asked_again_keeps_its_identity_and_a_new_wish_is_a_task_of_its_own() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (form, values) = (TaskForm::of(&described()).unwrap(), filled(&[("prompt", "summarize")]));
    let entry = || service.activity(&account(1));
    let identity = |index: usize| {
        let sent = h.transport.sent(index);
        (sent.request_id().clone(), sent.idempotency_key().cloned(), sent.body().to_vec())
    };
    let lost = || Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout });
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let first = form.prepare(&values, &h.account.current()).unwrap();
    send(&h, &service, (first.clone(), "/work/out"), lost()).unwrap();
    let unheard = entry().pop().unwrap();
    assert_eq!(service.retry(&unheard), Retry::AskAgain(unheard.request_id.clone()));

    let again = form.prepare_or_reask(&values, Some(&unheard), &h.account.current()).unwrap();
    assert!(!again.needs_folder(), "the first send already recorded its folder");
    send(&h, &service, (again, "/work/elsewhere"), Ok(CloudAnswer::Accepted { job: job("job_1") })).unwrap();
    assert_eq!((identity(1), entry().len()), (identity(0), 1), "one wish, one key, one entry, wherever its files go");
    assert_eq!(service.retry(&entry()[0]), Retry::Nothing, "it runs: there is nothing to ask for");

    let next = form.prepare_or_reask(&values, Some(&entry()[0]), &h.account.current()).unwrap();
    assert!(next.needs_folder());
    send(&h, &service, (next, "/work/out"), Ok(CloudAnswer::Accepted { job: job("job_2") })).unwrap();
    assert_ne!(identity(2).1, identity(0).1);
    assert_eq!(entry().len(), 2, "two equal wishes stay two");

    // Also one a chat sent and got no answer for is asked again as it was, and not paid for as the form's own.
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let caller = Some(crate::caller_of("/work/out", "ses_1", "build", "call_1", "msg_1"));
    let of_chat = CloudToolCall { caller, ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, b"{}".to_vec()) };
    h.transport.answer(lost());
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    service.call(&of_chat, Hearer::Engine, &CloudRequestPlanner::new(&limits, &consents), &h.ctx()).unwrap();
    let unheard = entry().into_iter().find(|run| run.phase == RunPhase::Unconfirmed).unwrap();
    let as_sent = form.effective_values(&BTreeMap::new(), Some(&unheard));
    let again = form.prepare_or_reask(&as_sent, Some(&unheard), &h.account.current()).unwrap();
    assert!(again.needs_folder(), "the chat named no folder, so one is still to be chosen");
    send(&h, &service, (again, "/work/out"), Ok(CloudAnswer::Accepted { job: job("job_3") })).unwrap();
    assert_eq!((identity(4), entry().len()), (identity(3), 3));
    let folder = service.run(&unheard.request_id).unwrap().order.unwrap().folder;
    assert_eq!(folder.as_str(), "/work/out", "the chat had named none, so the one chosen now is its own");

    // It was composed for a sign-in that is gone: nothing leaves.
    h.account.switch_to(2);
    assert_eq!(send(&h, &service, (first, "/work/out"), lost()), Err(DomainError::StaleEpoch));
    assert_eq!(h.transport.send_count(), 5);
}

/// The first press got no answer. What is in the form then was changed before the next one: that is not what was sent,
/// so it goes as a task of its own and the first one stays to be asked about.
#[test]
fn what_was_changed_after_a_press_without_an_answer_is_sent_as_it_is_now() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let form = TaskForm::of(&described()).unwrap();
    let lost = Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout });
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let first = form.prepare(&filled(&[("prompt", "summarize")]), &h.account.current()).unwrap();
    send(&h, &service, (first, "/work/a"), lost).unwrap();
    let unheard = service.activity(&account(1)).pop().unwrap();
    let pressed = |typed: &str| {
        let values = form.effective_values(&filled(&[("prompt", typed)]), Some(&unheard));
        form.prepare_or_reask(&values, Some(&unheard), &h.account.current()).unwrap()
    };
    assert!(!pressed(" summarize\n").needs_folder(), "as it is sent it is the same, so it is asked about");

    let changed = pressed("translate");
    assert!(changed.needs_folder(), "a task of its own has a folder of its own");
    send(&h, &service, (changed, "/work/b"), Ok(CloudAnswer::Accepted { job: job("job_2") })).unwrap();
    let prompts: Vec<_> =
        (0..2).map(|at| form.typed_from_body(h.transport.sent(at).body()).remove("prompt").unwrap()).collect();
    assert_eq!(prompts, ["summarize", "translate"]);
    assert_ne!(h.transport.sent(1).idempotency_key(), h.transport.sent(0).idempotency_key());
    let left = service.activity(&account(1)).into_iter().find(|run| run.phase == RunPhase::Unconfirmed).unwrap();
    assert_eq!(left.request_id, unheard.request_id, "the first one is still to be asked about");
}

/// Changes of code are read from the project the user chooses. Without them nothing is sent, and the same changes of
/// the same project are asked for again as they were when the cloud never answered for them.
#[test]
fn changes_of_code_go_out_as_they_are_in_the_project_and_the_same_ones_are_one_wish() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (id, form) = TaskForm::catalog_entry(&published("cloud:code-review"), None).unwrap();
    assert_eq!((id.as_str(), form.takes_changes(), form.fields.len()), ("cloud:code-review", true, 0));
    let nothing = BTreeMap::new();
    assert_eq!(form.lacks(&nothing), None, "there is nothing to fill in");
    let lost = || Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout });
    let taken = |name: &str| Ok(CloudAnswer::Accepted { job: job(name) });
    let bare = form.prepare(&nothing, &h.account.current()).unwrap();
    assert!(bare.lacks_changes() && bare.needs_folder());
    assert_eq!(send(&h, &service, (bare.clone(), "/work/a"), lost()), Err(DomainError::InvalidCall));
    assert_eq!(h.transport.send_count(), 0);

    let in_folder = |folder: &str| CanonicalDirectory::new(folder).unwrap();
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let first = bare.with_changes("-one\n+two\n", project_in("/work/a"), &in_folder("/work/a")).unwrap();
    send(&h, &service, (first, "/work/a"), lost()).unwrap();
    let body: Value = serde_json::from_slice(h.transport.sent(0).body()).unwrap();
    assert_eq!((&body["kind"], &body["input"]), (&json!("code-review"), &json!({ "diff": "-one\n+two\n" })));
    let unheard = service.activity(&account(1)).pop().unwrap();
    let pressed = |changes: &str, folder: &str| {
        let next = form.prepare_or_reask(&nothing, Some(&unheard), &h.account.current()).unwrap();
        assert!(next.lacks_changes() && next.needs_folder(), "the user chooses again");
        next.with_changes(changes, project_in(folder), &in_folder(folder)).unwrap()
    };
    let key = |at: usize| h.transport.sent(at).idempotency_key().cloned();
    send(&h, &service, (pressed("-one\n+three\n", "/work/a"), "/work/a"), taken("job_2")).unwrap();
    send(&h, &service, (pressed("-one\n+two\n", "/work/b"), "/work/b"), taken("job_3")).unwrap();
    send(&h, &service, (pressed("-one\n+two\n", "/work/a"), "/work/a"), taken("job_1")).unwrap();
    assert!(
        key(1) != key(0) && key(2) != key(0),
        "other changes, and those of another project, are tasks of their own"
    );
    assert_eq!((key(3), service.activity(&account(1)).len()), (key(0), 3));
}

/// Files of a project go with a review in the place of its changes. The same ones the cloud never answered for are the
/// same task, sent as it was, also when the user has it asked for again. Whoever sends a list the user had to agree to is
/// told of it every time.
#[test]
fn files_of_a_project_go_with_a_review_and_the_same_ones_are_one_wish() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let form = TaskForm::of(&published("cloud:code-review")).unwrap();
    let (nothing, limits) = (BTreeMap::new(), CheckedLimits::locked().unwrap());
    let lost = || Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout });
    let taken = |name: &str| Ok(CloudAnswer::Accepted { job: job(name) });
    let with = |bare: PreparedTask, content: &str, folder: &str, at: &str| {
        let file = ChosenFile { path: String::from("src/a.rs"), bytes: content.as_bytes().to_vec() };
        bare.with_files(vec![file], project_in(folder), &CanonicalDirectory::new(folder).unwrap(), at, &limits)
    };
    let bare = || form.prepare(&nothing, &h.account.current()).unwrap();
    let at = "2026-12-28T10:00:00.000Z";
    // As the task goes out, a quote takes two bytes.
    let quotes = "\"".repeat(200 * 1024);
    assert_eq!(with(bare(), &quotes, "/work/a", at).unwrap_err(), FilesRefusal::TooLarge);

    let (first, preview) = with(bare(), "me@example.com", "/work/a", at).unwrap();
    assert!(preview.asks() && !first.lacks_changes() && !first.needs_folder());
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    send(&h, &service, (first, "/work/elsewhere"), lost()).unwrap();
    let body: Value = serde_json::from_slice(h.transport.sent(0).body()).unwrap();
    assert_eq!((&body["kind"], &body["input"]), (&json!("code-review"), &json!({})));
    assert_eq!(body["upload"]["files"], json!([{ "path": "src/a.rs", "content": "me@example.com" }]));
    assert_eq!(h.transport.sent(0).agreed(), body["upload"]["manifest"].as_str());
    let unheard = service.activity(&account(1)).pop().unwrap();
    assert_eq!(unheard.order.as_ref().unwrap().folder.as_str(), "/work/a", "its results go where its files are");

    let pressed = |content: &str, folder: &str| {
        let next = form.prepare_or_reask(&nothing, Some(&unheard), &h.account.current()).unwrap();
        with(next, content, folder, "2026-12-28T10:05:00.000Z").unwrap().0
    };
    send(&h, &service, (pressed("fn main() {}", "/work/a"), "/work/a"), taken("job_2")).unwrap();
    send(&h, &service, (pressed("me@example.com", "/work/b"), "/work/b"), taken("job_3")).unwrap();
    assert_eq!(h.transport.sent(1).agreed(), None, "nothing was found in it");
    let of_first = |at: usize| {
        let sent = h.transport.sent(at);
        (sent.idempotency_key().cloned(), sent.body().to_vec(), sent.agreed().map(str::to_owned))
    };
    assert!(of_first(1).0 != of_first(0).0 && of_first(2).0 != of_first(0).0, "each of them is a task of its own");

    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    h.transport.answer(lost());
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    service.resend_persisted(&unheard.request_id, &planner, &h.ctx()).unwrap();
    send(&h, &service, (pressed("me@example.com", "/work/a"), "/work/a"), taken("job_1")).unwrap();
    let last = h.transport.send_count() - 1;
    assert!(last >= 4);
    for at in 3..=last {
        assert_eq!(of_first(at), of_first(0), "{at}");
    }
    assert_eq!(service.activity(&account(1)).len(), 3);
}

/// What a task has of a project, its changes or files of it, leaves only where the user agreed for that project under the
/// account the task is of. Whoever sends one without that is refused before anything goes out. The user agrees with the
/// choice of its folder, and a task that has nothing of a project needs nothing of that.
#[test]
fn what_is_of_a_project_leaves_only_with_the_users_agreement_for_that_project() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let review = TaskForm::of(&published("cloud:code-review")).unwrap();
    let limits = CheckedLimits::locked().unwrap();
    let (project, folder) = (project_in("/work/a"), CanonicalDirectory::new("/work/a").unwrap());
    let bare = || review.prepare(&BTreeMap::new(), &h.account.current()).unwrap();
    let file = ChosenFile { path: String::from("src/a.rs"), bytes: b"fn main() {}".to_vec() };
    let with_files = bare().with_files(vec![file], project.clone(), &folder, "2026-12-29T10:00:00.000Z", &limits);
    let of_project = [bare().with_changes("-one\n+two\n", project.clone(), &folder).unwrap(), with_files.unwrap().0];
    for (at, task) in of_project.into_iter().enumerate() {
        assert_eq!(task.project(), Some(&project));
        let send = |consents: &UploadConsentLedger| {
            let planner = CloudRequestPlanner::new(&limits, consents);
            service.send_task_kept(task.clone().saved_in(folder.clone()), &planner, &h.ctx())
        };
        let mut consents = UploadConsentLedger::new();
        consents.grant_project(task.epoch(), project_in("/work/b"));
        consents.grant_project(AccountEpoch::new(9), project.clone());
        assert_eq!(send(&consents), Err(DomainError::ProjectConsentMissing), "{at}");
        assert_eq!(h.transport.send_count(), at);
        consents.agree(&task);
        assert!(consents.covers_project(task.epoch(), &project));
        h.transport.answer(Ok(CloudAnswer::Accepted { job: job(&format!("job_{at}")) }));
        send(&consents).unwrap();
        assert_eq!(h.transport.send_count(), at + 1);
    }

    let mut consents = UploadConsentLedger::new();
    let plain = TaskForm::of(&described()).unwrap().prepare(&filled(&[("prompt", "summarize")]), &h.account.current());
    let plain = plain.unwrap();
    consents.agree(&plain);
    assert_eq!((plain.project(), &consents), (None, &UploadConsentLedger::new()));
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_plain") }));
    service.send_task(plain, folder, &CloudRequestPlanner::new(&limits, &consents), &h.ctx()).unwrap();
}

/// Two windows have the same form filled in alike and each a folder of its own. The first press gets no answer before
/// the second one is sent: they stay two tasks, each with the folder it was pressed for.
#[test]
fn two_presses_are_two_tasks_whatever_became_of_the_first() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (form, values) = (TaskForm::of(&described()).unwrap(), filled(&[("prompt", "summarize")]));
    let pressed = || form.prepare_or_reask(&values, None, &h.account.current()).unwrap();
    let lost = || Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout });
    let (first, second) = (pressed(), pressed());
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    send(&h, &service, (first, "/work/a"), lost()).unwrap();
    send(&h, &service, (second, "/work/b"), Ok(CloudAnswer::Accepted { job: job("job_2") })).unwrap();
    let folders = || {
        let runs = service.runs();
        runs.iter().map(|run| run.order.as_ref().unwrap().folder.as_str().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(folders(), ["/work/a", "/work/b"]);
    assert_ne!(h.transport.sent(0).idempotency_key(), h.transport.sent(1).idempotency_key());

    // Asked again, the first one is the task it was, and its files go where they were to go.
    let unheard = service.activity(&account(1)).into_iter().find(|run| run.phase == RunPhase::Unconfirmed).unwrap();
    let again = form.prepare_or_reask(&values, Some(&unheard), &h.account.current()).unwrap();
    send(&h, &service, (again, "/work/c"), Ok(CloudAnswer::Accepted { job: job("job_1") })).unwrap();
    assert_eq!(h.transport.sent(2).idempotency_key(), h.transport.sent(0).idempotency_key());
    assert_eq!(folders(), ["/work/a", "/work/b"]);
}

#[test]
fn trying_again_fetches_what_was_paid_for_and_sends_nothing() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let prepared = TaskForm::of(&described()).unwrap().prepare(&filled(&[("prompt", "p")]), &h.account.current());
    send(&h, &service, (prepared.unwrap(), "/work/out"), Ok(CloudAnswer::Accepted { job: job("job_1") })).unwrap();
    let said = json!({ "schema_version": 1, "job_id": "job_1", "status": "completed", "result": null, "error": null });
    h.transport.answer(Ok(CloudAnswer::Body(said.to_string().into_bytes())));
    service.query(&job("job_1"), &planner, &h.ctx()).unwrap();
    let failed = |attempt| {
        let now = h.clock.monotonic();
        service.attempted(&job("job_1"), epoch(1), attempt, now, h.account.as_ref(), h.storage.as_ref()).unwrap();
        assert!(service.due(&account(1), now).is_empty());
        service.activity(&account(1)).pop().unwrap()
    };
    for attempt in [Attempt::Unanswered, Attempt::Failed] {
        let entry = failed(attempt);
        assert_eq!(service.retry(&entry), Retry::Fetch, "{attempt:?}");
        assert_eq!(service.due(&account(1), h.clock.monotonic()).len(), 1);
    }

    let mut image = CloudToolCall::new(FirstPartyCloudTool::ImageGenerate, b"{}".to_vec());
    let folder = CanonicalDirectory::new("/work/out").unwrap();
    image.order = Some(TaskOrder { kind: None, folder, session: None, run: None });
    h.transport.answer(Ok(CloudAnswer::Body(b"{}".to_vec())));
    let answer = service.call(&image, Hearer::Engine, &planner, &h.ctx()).unwrap();
    let is_image = |entry: &RunActivity| entry.tool == FirstPartyCloudTool::ImageGenerate;
    let entry = service.activity(&account(1)).into_iter().find(is_image).unwrap();
    assert_eq!(service.retry(&entry), Retry::Nothing, "it is on its way");
    drop(answer);
    assert_eq!(service.retry(&entry), Retry::Fetch);
    assert_eq!(h.transport.send_count(), 3, "nothing is asked for a second time");
}
