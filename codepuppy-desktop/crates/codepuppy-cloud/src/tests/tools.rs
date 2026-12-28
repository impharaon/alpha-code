//! The ten first-party tools, the direct HTTP request shape, credential isolation and the
//! upload consent gate (ADR-055#cloud).

use codepuppy_contracts::entities::{CloudAuthMode, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;

use super::{epoch, job};
use crate::DomainError;
use crate::limits::{CheckedLimits, PayloadRejection};
use crate::tools::{
    CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool, HttpMethod, IdempotencyKey, RequestSpec,
    UploadConsentLedger, UploadIntent,
};
use crate::video_archive::{SourceRange, VideoSource};

/// `CLOUD_NATIVE_TOOLS` in `packages/schema/src/codepuppy-cloud-tools.ts`, in order.
const CLOUD_NATIVE_TOOLS: [&str; 10] = [
    "cloud_web_search",
    "cloud_web_fetch",
    "cloud_vision",
    "cloud_image_generate",
    "cloud_decide",
    "cloud_account_status",
    "cloud_dispatch",
    "cloud_status",
    "cloud_cancel",
    "cloud_video_understand",
];

fn request(id: &str) -> RequestId {
    RequestId::new(id).unwrap()
}

fn call_for(tool: FirstPartyCloudTool) -> CloudToolCall {
    let mut call = CloudToolCall::new(tool, br#"{"q":"x"}"#.to_vec());
    if tool.targets_job() {
        call.job = Some(job("job_1"));
    }
    if tool == FirstPartyCloudTool::VideoUnderstand {
        let digest = Sha256Digest::hash_bytes(b"clip");
        call.uploads.push(UploadIntent { digest, byte_size: 4 });
        call.video = Some(VideoSource { digest, range: SourceRange::new(0, 3000).unwrap() });
    }
    call
}

fn consenting(tool: FirstPartyCloudTool) -> UploadConsentLedger {
    let mut consents = UploadConsentLedger::new();
    for upload in call_for(tool).uploads {
        consents.grant(epoch(1), upload.digest);
    }
    consents
}

#[test]
fn the_ten_tools_match_the_native_tool_list() {
    let names: Vec<&str> = FirstPartyCloudTool::ALL.iter().map(|tool| tool.tool_name()).collect();
    assert_eq!(names, CLOUD_NATIVE_TOOLS);
    for tool in FirstPartyCloudTool::ALL {
        assert_eq!(FirstPartyCloudTool::from_tool_name(tool.tool_name()), Some(tool));
        assert_eq!(serde_json::to_string(&tool).unwrap(), format!("\"{}\"", tool.tool_name()));
    }
    assert_eq!(FirstPartyCloudTool::from_tool_name("codepuppy_dispatch"), None);
    let read_only: Vec<_> = FirstPartyCloudTool::ALL.into_iter().filter(|tool| tool.is_read_only()).collect();
    assert_eq!(read_only, [FirstPartyCloudTool::AccountStatus, FirstPartyCloudTool::Status]);
    let async_jobs: Vec<_> = FirstPartyCloudTool::ALL.into_iter().filter(|tool| tool.is_async_job()).collect();
    assert_eq!(async_jobs, [FirstPartyCloudTool::Dispatch, FirstPartyCloudTool::VideoUnderstand]);
}

#[test]
fn every_tool_dispatches_as_a_direct_http_request_with_the_platform_credential() {
    let limits = CheckedLimits::locked().unwrap();
    for tool in FirstPartyCloudTool::ALL {
        let consents = consenting(tool);
        let planner = CloudRequestPlanner::new(&limits, &consents);
        let id = request("req_000000000001");
        let planned = planner.plan_tool_call(epoch(1), id.clone(), &call_for(tool)).unwrap();
        assert_eq!(planned.epoch(), epoch(1), "{tool:?}");
        assert_eq!(planned.request_id(), &id);
        assert_eq!(planned.auth(), CloudAuthMode::PlatformAccess, "{tool:?}");
        assert_eq!(planned.tool(), Some(tool));
        assert_eq!(planned.route(), tool.route());
        match planned.method() {
            HttpMethod::Patch | HttpMethod::Delete => panic!("no tool changes what the cloud keeps"),
            HttpMethod::Post => {
                let key = planned.idempotency_key().unwrap();
                assert_eq!(key, &IdempotencyKey::for_request(&id), "{tool:?}");
                assert!(IdempotencyKey::parse(key.as_str()).is_ok());
            }
            HttpMethod::Get => assert!(planned.idempotency_key().is_none(), "{tool:?} reads carry no key"),
        }
    }
}

#[test]
fn idempotency_keys_derive_from_the_request_id_and_differ_per_intent() {
    let first = IdempotencyKey::for_request(&request("req_1"));
    assert_eq!(first, IdempotencyKey::for_request(&request("req_1")));
    assert_ne!(first, IdempotencyKey::for_request(&request("req_2")));
    assert_eq!(first.as_str().len(), 67);
    assert!(first.as_str().starts_with("cp-"));
    assert!(IdempotencyKey::parse("short").is_err());
    assert!(IdempotencyKey::parse("has space in it").is_err());
    assert!(IdempotencyKey::parse("x".repeat(129)).is_err());
}

#[test]
fn archive_and_platform_credentials_never_cross() {
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let spec = |route, auth| RequestSpec {
        epoch: epoch(1),
        request_id: request("req_1"),
        route,
        auth,
        tool: None,
        job: None,
        query: Vec::new(),
        body: Vec::new(),
        uploads: Vec::new(),
    };
    assert_eq!(
        planner.plan(spec(CloudRoute::ArchiveTurn, CloudAuthMode::PlatformAccess)),
        Err(DomainError::AuthModeMismatch {
            route: CloudRoute::ArchiveTurn,
            required: CloudAuthMode::ArchiveAccess,
            given: CloudAuthMode::PlatformAccess,
        })
    );
    assert!(matches!(
        planner.plan(spec(CloudRoute::WebSearch, CloudAuthMode::ArchiveAccess)),
        Err(DomainError::AuthModeMismatch { required: CloudAuthMode::PlatformAccess, .. })
    ));
    assert!(matches!(
        planner.plan(spec(CloudRoute::JobDispatch, CloudAuthMode::None)),
        Err(DomainError::AuthModeMismatch { .. })
    ));
    assert_eq!(
        planner.plan(spec(CloudRoute::ArchiveKeywords, CloudAuthMode::ArchiveAccess)).unwrap().auth(),
        CloudAuthMode::ArchiveAccess
    );
}

#[test]
fn local_uploads_need_consent_for_this_account_and_this_file() {
    let limits = CheckedLimits::locked().unwrap();
    let digest = Sha256Digest::hash_bytes(b"screenshot");
    let mut call = CloudToolCall::new(FirstPartyCloudTool::Vision, b"{}".to_vec());
    call.uploads.push(UploadIntent { digest, byte_size: 10 });

    let mut consents = UploadConsentLedger::new();
    let planned = CloudRequestPlanner::new(&limits, &consents).plan_tool_call(epoch(1), request("req_1"), &call);
    assert_eq!(planned, Err(DomainError::UploadConsentMissing));

    consents.grant(epoch(1), Sha256Digest::hash_bytes(b"another file"));
    let planned = CloudRequestPlanner::new(&limits, &consents).plan_tool_call(epoch(1), request("req_1"), &call);
    assert_eq!(planned, Err(DomainError::UploadConsentMissing), "consent is per file");

    consents.grant(epoch(1), digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    assert_eq!(planner.plan_tool_call(epoch(1), request("req_1"), &call).unwrap().uploads().len(), 1);
    assert_eq!(
        planner.plan_tool_call(epoch(2), request("req_2"), &call),
        Err(DomainError::UploadConsentMissing),
        "consent given under one account does not carry to the next"
    );
    consents.retain_epoch(epoch(2));
    assert!(!consents.covers(epoch(1), &digest));
}

#[test]
fn malformed_and_oversized_calls_are_refused_before_dispatch() {
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let status = CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new());
    assert_eq!(planner.plan_tool_call(epoch(1), request("req_1"), &status), Err(DomainError::InvalidCall));
    let video = CloudToolCall::new(FirstPartyCloudTool::VideoUnderstand, b"{}".to_vec());
    assert_eq!(planner.plan_tool_call(epoch(1), request("req_1"), &video), Err(DomainError::InvalidCall));
    let mut search = CloudToolCall::new(FirstPartyCloudTool::WebSearch, vec![b' '; 524_289]);
    assert_eq!(
        planner.plan_tool_call(epoch(1), request("req_1"), &search),
        Err(DomainError::Payload(PayloadRejection::PayloadTooLarge { limit: 524_288, actual: 524_289 }))
    );
    search.body.truncate(524_288);
    assert!(planner.plan_tool_call(epoch(1), request("req_1"), &search).is_ok());
    let mut dispatch = CloudToolCall::new(FirstPartyCloudTool::Dispatch, b"{}".to_vec());
    dispatch.wall_clock_s = Some(1801);
    assert_eq!(
        planner.plan_tool_call(epoch(1), request("req_1"), &dispatch),
        Err(DomainError::Payload(PayloadRejection::WallClockTooLong { limit: 1800, actual: 1801 }))
    );
}

#[test]
fn request_debug_never_prints_the_body() {
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let call = CloudToolCall::new(FirstPartyCloudTool::WebSearch, b"private question".to_vec());
    let shown = format!("{:?}", planner.plan_tool_call(epoch(1), request("req_1"), &call).unwrap());
    assert!(!shown.contains("private question"), "{shown}");
    assert!(shown.contains("body_bytes: 16"));
}
