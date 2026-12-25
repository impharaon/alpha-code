//! The forms of the cloud abilities, from the definitions the catalog publishes, and what the platform says
//! before a task is sent.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::preflight::{TaskAdmission, Verdict};
use crate::tasks::{Lacks, TaskControl, TaskForm};

/// The entry `id` of the package of cloud tasks as alpha-web published it.
fn published(id: &str) -> Value {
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

fn filled(values: &[(&str, &str)]) -> BTreeMap<String, String> {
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
    use codepuppy_contracts::entities::{AccountEpoch, AccountId, CanonicalDirectory};
    use crate::{AccountNow, DomainError};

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
