//! ADR-021#data: a dispatched task over 1 MB, or one that holds a secret, never leaves; the
//! refusal names the field. The model's tool input follows the older client's rules.

use codepuppy_contracts::entities::{ProjectId, RequestId};
use serde_json::{Value, json};

use super::epoch;
use crate::DomainError;
use crate::envelope::{DISPATCH_MAX_BYTES, EnvelopeRefusal};
use crate::limits::{CheckedLimits, PayloadRejection};
use crate::tools::{
    CloudRequestPlanner, CloudToolCall, DirectCloudHttpRequest, FirstPartyCloudTool, IdempotencyKey,
    UploadConsentLedger, UploadIntent,
};

/// `value` of `vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-request.json`, as a
/// caller hands it over: without the members the desktop owns.
fn task() -> Value {
    json!({ "autonomy": "pipeline", "kind": "code-review", "input": { "diff": "+const answer = 42;" } })
}

fn plan(call: &CloudToolCall, consents: &UploadConsentLedger) -> Result<DirectCloudHttpRequest, DomainError> {
    let limits = CheckedLimits::locked().unwrap();
    CloudRequestPlanner::new(&limits, consents).plan_tool_call(epoch(1), RequestId::new("req_1").unwrap(), call)
}

fn dispatch(task: &Value) -> Result<DirectCloudHttpRequest, DomainError> {
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, serde_json::to_vec(task).unwrap());
    plan(&call, &UploadConsentLedger::new())
}

fn refusal(task: &Value) -> EnvelopeRefusal {
    match dispatch(task) {
        Err(DomainError::Envelope(refusal)) => refusal,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_task_leaves_as_the_document_the_jobs_api_takes() {
    let key = IdempotencyKey::for_request(&RequestId::new("req_1").unwrap());
    let sent: Value = serde_json::from_slice(dispatch(&task()).unwrap().body()).unwrap();
    let mut expected = task();
    expected["schema_version"] = json!(1);
    expected["artifact_policy"] = json!({ "delivery": "descriptor_only" });
    expected["idempotency_key"] = json!(key.as_str());
    assert_eq!(sent, expected);
}

#[test]
fn a_task_over_one_megabyte_is_refused_whole() {
    let sized = |bytes: usize| {
        let mut task = task();
        task["input"]["diff"] = json!("x".repeat(bytes));
        task
    };
    let limit = usize::try_from(DISPATCH_MAX_BYTES).unwrap();
    let overhead = dispatch(&sized(0)).unwrap().body().len();
    assert_eq!(dispatch(&sized(limit - overhead)).unwrap().body().len(), limit);
    let refused = refusal(&sized(limit - overhead + 1));
    assert_eq!(refused, EnvelopeRefusal::TooLarge { limit: DISPATCH_MAX_BYTES, actual: DISPATCH_MAX_BYTES + 1 });
}

#[test]
fn a_secret_in_the_input_or_the_objective_is_refused_with_its_field_and_never_repeated() {
    // Made up for this test; none was ever issued.
    let body = "Ab0".repeat(20);
    let secrets = [
        ("private-key-block", String::from("x\n-----BEGIN RSA PRIVATE KEY-----\nMIIE")),
        ("private-key-block", String::from("-----BEGIN PRIVATE KEY-----")),
        ("openai-anthropic-key", format!("key=sk-ant-{}", &body[..20])),
        ("github-token", format!("ghp_{}", &body[..36])),
        ("github-token", format!("github_pat_{}", &body[..22])),
        ("aws-access-key", String::from("id AKIAABCDEFGHIJKLMNOP end")),
        ("google-api-key", format!("AIza{}", &body[..35])),
        ("slack-token", format!("xoxb-{}", &body[..12])),
        ("jwt", format!("Bearer eyJ{0}.{0}.{0}", &body[..12])),
    ];
    for (pattern, secret) in secrets {
        let mut task = task();
        task["input"]["files"] = json!([{ "text": "plain" }, { "text": secret }]);
        let refused = refusal(&task);
        let EnvelopeRefusal::Secrets { first, more: 0 } = &refused else { panic!("{pattern}: {refused:?}") };
        assert_eq!((first.field.as_str(), first.pattern), ("input.files[1].text", pattern));
        assert!(!format!("{refused} {refused:?}").contains(secret.trim_start_matches("key=")), "{pattern}");
    }
    let objective = json!({
        "autonomy": "bounded-agent", "capabilities": [], "constraints": { "allowed_tools": ["read"] },
        "objective": format!("use sk-{body}"),
    });
    assert!(matches!(refusal(&objective), EnvelopeRefusal::Secrets { first, .. } if first.field == "objective"));
}

#[test]
fn code_that_only_resembles_a_secret_passes() {
    for text in [
        "-----BEGIN CERTIFICATE-----",
        "let sk-short = 1",
        "task-0123456789012345678901234567890",
        "ghp_tooshort",
        "AKIAABCDEFGHIJKLMNOPQ",
        "eyJhbGciOi.short.x",
        "the PRIVATE KEY----- text",
    ] {
        let mut task = task();
        task["input"]["diff"] = json!(text);
        assert!(dispatch(&task).is_ok(), "{text}");
    }
    // Control fields are not content.
    let mut task = task();
    task["kind"] = json!(format!("sk-{}", "a".repeat(30)));
    assert!(dispatch(&task).is_ok());
}

#[test]
fn members_the_desktop_owns_and_undeclared_tools_are_refused_and_denied_paths_travel() {
    let mut own_key = task();
    own_key["idempotency_key"] = json!("mine-mine-mine");
    assert_eq!(refusal(&own_key), EnvelopeRefusal::IdempotencyKeyOwned);
    let mut upload = task();
    upload["input"]["nested"] = json!([{ "upload_consent": "yes" }]);
    assert_eq!(refusal(&upload), EnvelopeRefusal::UploadGateRequired);
    let mut agent = json!({ "autonomy": "bounded-agent", "objective": "review", "capabilities": [] });
    assert_eq!(refusal(&agent), EnvelopeRefusal::ToolsNotDeclared);
    agent["constraints"] = json!({ "allowed_tools": ["read"], "denied_paths": ["secrets/**"] });
    let sent: Value = serde_json::from_slice(dispatch(&agent).unwrap().body()).unwrap();
    assert_eq!(sent["constraints"]["denied_paths"], json!(["secrets/**"]), "the cloud decides, nothing is dropped");
}

#[test]
fn a_projects_first_dispatch_needs_consent_under_this_account() {
    let project = ProjectId::new("prj_1").unwrap();
    let mut call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, serde_json::to_vec(&task()).unwrap());
    call.project = Some(project.clone());
    let mut consents = UploadConsentLedger::new();
    consents.grant_project(epoch(1), ProjectId::new("prj_2").unwrap());
    consents.grant_project(epoch(2), project.clone());
    assert_eq!(plan(&call, &consents), Err(DomainError::ProjectConsentMissing));
    consents.grant_project(epoch(1), project.clone());
    assert!(plan(&call, &consents).is_ok());
    consents.retain_epoch(epoch(2));
    assert!(!consents.covers_project(epoch(1), &project));
}

#[test]
fn an_upload_that_changed_since_it_was_agreed_to_is_refused() {
    use codepuppy_contracts::primitives::Sha256Digest;
    let upload = UploadIntent { digest: Sha256Digest::hash_bytes(b"clip"), byte_size: 4 };
    assert_eq!(upload.verify(b"clip"), Ok(()));
    assert_eq!(upload.verify(b"clap"), Err(DomainError::UploadChanged));
    assert_eq!(upload.verify(b"clips"), Err(DomainError::UploadChanged));
}

#[test]
fn a_model_asks_about_a_clip_it_names_by_its_path() {
    let call = |input: Value| {
        CloudToolCall::from_model_input(FirstPartyCloudTool::VideoUnderstand, &serde_json::to_vec(&input).unwrap())
    };
    let source = json!({ "kind": "path", "path": "clips/a.mp4" });
    let asked = call(json!({ "source": source, "question": "谁先说话", "model": "gemini" })).unwrap();
    let body: Value = serde_json::from_slice(&asked.body).unwrap();
    // Where the clip lies on this computer is the host's to read, and never leaves it.
    assert_eq!(body, json!({ "schema_version": 1, "question": "谁先说话", "model": "gemini" }));
    for refused in [
        json!({ "source": source }),
        json!({ "source": source, "question": "" }),
        json!({ "question": "q" }),
        json!({ "source": { "kind": "id", "id": "src_1" }, "question": "q" }),
        json!({ "source": source, "question": "q", "range": { "startMs": 2, "endMs": 1 } }),
    ] {
        assert_eq!(call(refused.clone()).unwrap_err().code, "invalid-input", "{refused}");
    }
}

#[test]
fn a_clip_is_uploaded_whole_and_a_part_of_it_is_asked_about_in_words() {
    use codepuppy_contracts::primitives::Sha256Digest;
    let asked = |range: Value| {
        let mut input = json!({ "source": { "kind": "path", "path": "a.mp4" }, "question": "q" });
        input["range"] = range;
        CloudToolCall::from_model_input(FirstPartyCloudTool::VideoUnderstand, &serde_json::to_vec(&input).unwrap())
            .unwrap()
    };
    let clip = b"clip";
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), Sha256Digest::hash_bytes(clip));
    for (range, question) in
        [(json!(null), "q"), (json!({ "startMs": 5, "endMs": 40 }), "Only from 5 ms to 40 ms of the video: q")]
    {
        let call = asked(range).with_clip(clip, 40).unwrap();
        let planned = plan(&call, &consents).unwrap();
        let body: Value = serde_json::from_slice(planned.body()).unwrap();
        let whole = json!({ "start_ms": 0, "end_ms": 40 });
        assert_eq!(body, json!({ "schema_version": 1, "question": question, "source_range": whole }));
        assert_eq!(planned.uploads(), [UploadIntent { digest: Sha256Digest::hash_bytes(clip), byte_size: 4 }]);
        assert_eq!(plan(&call, &UploadConsentLedger::new()), Err(DomainError::UploadConsentMissing));
    }
    let beyond = asked(json!({ "startMs": 5, "endMs": 41 })).with_clip(clip, 40);
    assert_eq!(beyond.unwrap_err().code, "invalid-input");
    let unread = asked(json!(null));
    assert_eq!(plan(&unread, &consents), Err(DomainError::InvalidCall), "without its clip it does not leave");
}

#[test]
fn model_input_becomes_the_call_of_its_tool() {
    let call = |tool, input: Value| CloudToolCall::from_model_input(tool, &serde_json::to_vec(&input).unwrap());
    let code = |tool, input| call(tool, input).unwrap_err().code;

    let search = call(FirstPartyCloudTool::WebSearch, json!({ "query": "rust" })).unwrap();
    assert_eq!((search.body.as_slice(), search.job), (br#"{"query":"rust"}"#.as_slice(), None));
    let status = call(FirstPartyCloudTool::Status, json!({ "job_id": "job_1" })).unwrap();
    assert_eq!(status.job, Some(super::job("job_1")));
    for bad in [json!(null), json!({}), json!({ "job_id": "a/b" }), json!({ "job_id": "x".repeat(129) })] {
        assert_eq!(code(FirstPartyCloudTool::Cancel, bad), "invalid-input");
    }
    assert_eq!(code(FirstPartyCloudTool::Decide, json!([1])), "invalid-input");

    let account = call(FirstPartyCloudTool::AccountStatus, json!({ "task": "research" })).unwrap();
    let planned = plan(&account, &UploadConsentLedger::new()).unwrap();
    assert_eq!(planned.query(), [("task", String::from("research"))]);
    let plain = call(FirstPartyCloudTool::AccountStatus, json!(null)).unwrap();
    assert!(plan(&plain, &UploadConsentLedger::new()).unwrap().query().is_empty());
    assert_eq!(code(FirstPartyCloudTool::AccountStatus, json!({ "task": "x".repeat(129) })), "invalid-input");

    let image = call(FirstPartyCloudTool::ImageGenerate, json!({ "prompt": "a cat", "extra": 1 })).unwrap();
    assert_eq!(image.body, br#"{"prompt":"a cat"}"#);
    // Where the image is saved is the host's to check; the cloud is not told.
    let saved =
        call(FirstPartyCloudTool::ImageGenerate, json!({ "prompt": "a cat", "output_path": "cat.png" })).unwrap();
    assert_eq!(saved.body, br#"{"prompt":"a cat"}"#);
    let unnamed = json!({ "prompt": "a cat", "output_path": 7 });
    assert_eq!(code(FirstPartyCloudTool::ImageGenerate, unnamed), "invalid-input");
    let as_task = json!({ "kind": "image-generation" });
    assert_eq!(code(FirstPartyCloudTool::Dispatch, as_task), "image_generation_is_sync");
    let mut long = task();
    long["budget"] = json!({ "max_wall_clock_sec": 1801 });
    let long = call(FirstPartyCloudTool::Dispatch, long).unwrap();
    assert_eq!(
        plan(&long, &UploadConsentLedger::new()),
        Err(DomainError::Payload(PayloadRejection::WallClockTooLong { limit: 1800, actual: 1801 }))
    );
}
