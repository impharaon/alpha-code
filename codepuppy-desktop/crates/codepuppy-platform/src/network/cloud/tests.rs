use std::sync::Mutex;

use codepuppy_account::{Edition, EndpointUrl};
use codepuppy_cloud::{
    CheckedLimits, CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, IdempotencyKey, UploadConsentLedger,
};

use super::*;
use crate::network::test_server::{Reply, TestServer, closed_port};

const TOKEN: &str = "tok-cloud-SECRET";

struct Endpoints(String);

impl EndpointSource for Endpoints {
    fn endpoints(&self, _edition: Option<Edition>) -> Option<EndpointSet> {
        let url = EndpointUrl::parse_override(&self.0).ok()?;
        Some(EndpointSet {
            web: url.clone(),
            platform: url.clone(),
            account: url.clone(),
            cloud: url.clone(),
            mcp: url,
        })
    }
}

/// Holds a credential only for epoch 1, and records what was asked.
#[derive(Default)]
struct Credentials {
    asked: Mutex<Vec<(AccountEpoch, CloudAuthMode, CloudRoute)>>,
}

impl CloudCredentialPort for Credentials {
    fn bearer(&self, epoch: AccountEpoch, auth: CloudAuthMode, route: CloudRoute) -> Option<Redacted<String>> {
        self.asked.lock().unwrap().push((epoch, auth, route));
        (epoch == AccountEpoch::new(1)).then(|| Redacted::new(TOKEN.to_owned()))
    }
}

fn transport(base: &str, routes: CloudRouteTable) -> (PlatformCloudTransport, Arc<Credentials>) {
    let credentials = Arc::new(Credentials::default());
    let transport = PlatformCloudTransport::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        Arc::new(Endpoints(base.to_owned())),
        credentials.clone(),
        routes,
    )
    .with_timeout(Duration::from_secs(5));
    (transport, credentials)
}

fn plan(epoch: u64, request_id: &str, call: &CloudToolCall) -> DirectCloudHttpRequest {
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    CloudRequestPlanner::new(&limits, &consents)
        .plan_tool_call(AccountEpoch::new(epoch), RequestId::new(request_id).unwrap(), call)
        .unwrap()
}

fn dispatch(request_id: &str) -> DirectCloudHttpRequest {
    plan(1, request_id, &CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"objective":"review"}"#.to_vec()))
}

fn search(request_id: &str) -> DirectCloudHttpRequest {
    plan(1, request_id, &CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"rust"}"#.to_vec()))
}

fn status(request_id: &str) -> DirectCloudHttpRequest {
    let mut call = CloudToolCall::new(FirstPartyCloudTool::Status, b"".to_vec());
    call.job = Some(CloudJobId::new("job_7").unwrap());
    plan(1, request_id, &call)
}

fn ambiguous(request_id: &str, cause: AmbiguousCause) -> MutationFailure<CloudFailure> {
    MutationFailure::Ambiguous { correlation_id: request_id.to_owned(), cause }
}

#[test]
fn a_dispatch_is_sent_once_with_its_credential_correlation_and_idempotency_key() {
    let server =
        TestServer::start(vec![Reply::json(202, r#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#)]);
    let (transport, credentials) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let request = dispatch("req_dispatch_1");
    assert_eq!(transport.send(&request).unwrap(), CloudAnswer::Accepted { job: CloudJobId::new("job_1").unwrap() });
    let received = server.next_request();
    assert_eq!(received.request_line(), "POST /v1/cloud/jobs HTTP/1.1");
    assert_eq!(received.header("authorization").unwrap(), format!("Bearer {TOKEN}"));
    assert_eq!(received.header("x-request-id").unwrap(), "req_dispatch_1");
    let key = IdempotencyKey::for_request(&RequestId::new("req_dispatch_1").unwrap());
    assert_eq!(received.header("idempotency-key").unwrap(), key.as_str());
    assert_eq!(received.header("content-type").unwrap(), "application/json");
    assert_eq!(received.body, br#"{"objective":"review"}"#);
    assert_eq!(
        credentials.asked.lock().unwrap().as_slice(),
        [(AccountEpoch::new(1), CloudAuthMode::PlatformAccess, CloudRoute::JobDispatch)]
    );
}

#[test]
fn synchronous_tools_and_job_reads_answer_with_their_body() {
    let server =
        TestServer::start(vec![Reply::json(200, r#"{"results":[]}"#), Reply::json(200, r#"{"status":"running"}"#)]);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    assert_eq!(transport.send(&search("req_search_1")).unwrap(), CloudAnswer::Body(br#"{"results":[]}"#.to_vec()));
    let first = server.next_request();
    assert_eq!(first.request_line(), "POST /v1/tools/web_search HTTP/1.1");
    assert!(first.header("idempotency-key").is_some(), "a tool call mutates and carries its key");
    assert_eq!(
        transport.send(&status("req_status_1")).unwrap(),
        CloudAnswer::Body(br#"{"status":"running"}"#.to_vec())
    );
    let second = server.next_request();
    assert_eq!(second.request_line(), "GET /v1/cloud/jobs/job_7 HTTP/1.1");
    assert_eq!(second.header("idempotency-key"), None, "a read carries no key");
    assert!(second.body.is_empty());
}

#[test]
fn definite_refusals_are_mapped_and_carry_the_platform_error_code() {
    let replies = vec![
        Reply::json(400, r#"{"error":{"code":"payload_invalid","message":"no"}}"#),
        Reply::json(401, "{}"),
        Reply::json(402, "{}"),
        Reply::json(403, "{}"),
        Reply::json(404, "{}"),
        Reply::json(409, "{}"),
        Reply::json(429, "{}"),
        Reply::json(422, r#"{"error":{"code":"bad code with spaces"}}"#),
    ];
    let server = TestServer::start(replies);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let expected = [
        CloudFailure::InvalidRequest { code: Some(String::from("payload_invalid")) },
        CloudFailure::Unauthorized,
        CloudFailure::PaymentRequired,
        CloudFailure::Forbidden,
        CloudFailure::NotFound,
        CloudFailure::Conflict,
        CloudFailure::RateLimited,
        CloudFailure::InvalidRequest { code: None },
    ];
    for (index, failure) in expected.into_iter().enumerate() {
        assert_eq!(transport.send(&search(&format!("req_def_{index}"))), Err(MutationFailure::definite(failure)));
    }
}

#[test]
fn server_errors_timeouts_drops_and_jobless_acceptance_are_ambiguous() {
    let replies = vec![
        Reply::json(503, "{}"),
        Reply::json(408, "{}"),
        Reply::json(202, r#"{"status":"queued"}"#),
        Reply::Close,
        Reply::Hang,
    ];
    let server = TestServer::start(replies);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    assert_eq!(transport.send(&dispatch("req_amb_1")), Err(ambiguous("req_amb_1", AmbiguousCause::ServerError)));
    assert_eq!(transport.send(&dispatch("req_amb_2")), Err(ambiguous("req_amb_2", AmbiguousCause::Timeout)));
    assert_eq!(
        transport.send(&dispatch("req_amb_3")),
        Err(ambiguous("req_amb_3", AmbiguousCause::ServerError)),
        "accepted without a job: the ledger must keep it"
    );
    assert_eq!(transport.send(&dispatch("req_amb_4")), Err(ambiguous("req_amb_4", AmbiguousCause::Transport)));
    let slow = transport.with_timeout(Duration::from_millis(300));
    assert_eq!(slow.send(&dispatch("req_amb_5")), Err(ambiguous("req_amb_5", AmbiguousCause::Timeout)));

    let (closed, _) =
        self::transport(&format!("http://127.0.0.1:{}", closed_port()), CloudRouteTable::desktop_baseline());
    assert_eq!(closed.send(&dispatch("req_amb_6")), Err(ambiguous("req_amb_6", AmbiguousCause::Transport)));
}

#[test]
fn requests_that_cannot_be_sent_are_definite_and_reach_no_server() {
    let server = TestServer::start(vec![Reply::json(200, "{}")]);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let other_epoch =
        plan(2, "req_epoch_2", &CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"x"}"#.to_vec()));
    assert_eq!(transport.send(&other_epoch), Err(MutationFailure::definite(CloudFailure::Unauthorized)));
    let (unmapped, _) = self::transport(&server.base(), CloudRouteTable::new());
    assert_eq!(
        unmapped.send(&search("req_unmapped")),
        Err(MutationFailure::definite(CloudFailure::ContractIncompatible))
    );
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.drain().is_empty(), "nothing left the machine");
}

#[test]
fn reconciliation_is_a_read_only_lookup_by_request_id() {
    let (unconfigured, _) = transport("http://127.0.0.1:1", CloudRouteTable::desktop_baseline());
    let request = RequestId::new("req_lost").unwrap();
    assert_eq!(
        unconfigured.reconcile_by_request_id(AccountEpoch::new(1), &request),
        ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport },
        "without a lookup contract nothing is claimed"
    );

    let server = TestServer::start(vec![
        Reply::json(200, r#"{"job_id":"job_9"}"#),
        Reply::json(200, r#"{"received":true}"#),
        Reply::json(404, "{}"),
        Reply::json(500, "{}"),
    ]);
    let routes = CloudRouteTable::desktop_baseline().with_reconcile(ReconcileEndpoint {
        endpoint: CloudEndpoint {
            base: EndpointKey::Cloud,
            path: CloudPath::parse("/v1/cloud/requests/{request_id}").unwrap(),
        },
        credential_of: CloudRoute::JobStatus,
    });
    let (transport, credentials) = transport(&server.base(), routes);
    let epoch = AccountEpoch::new(1);
    assert_eq!(
        transport.reconcile_by_request_id(epoch, &request),
        ReconcileFinding::Received { job: Some(CloudJobId::new("job_9").unwrap()) }
    );
    let received = server.next_request();
    assert_eq!(received.request_line(), "GET /v1/cloud/requests/req_lost HTTP/1.1");
    assert_eq!(received.header("idempotency-key"), None);
    assert_eq!(transport.reconcile_by_request_id(epoch, &request), ReconcileFinding::Received { job: None });
    assert_eq!(transport.reconcile_by_request_id(epoch, &request), ReconcileFinding::NotReceived);
    assert_eq!(
        transport.reconcile_by_request_id(epoch, &request),
        ReconcileFinding::Unreachable { cause: AmbiguousCause::ServerError }
    );
    assert_eq!(
        transport.reconcile_by_request_id(AccountEpoch::new(2), &request),
        ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport },
        "an earlier account's credential is never borrowed"
    );
    assert!(
        credentials
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|(_, auth, route)| *auth == CloudAuthMode::PlatformAccess && *route == CloudRoute::JobStatus)
    );
}

#[test]
fn route_paths_accept_unreserved_segments_and_placeholders_only() {
    assert!(CloudPath::parse("/v1/cloud/jobs/{job}/cancel").is_ok());
    for bad in ["v1/x", "/v1//x", "/v1/x y", "/v1/{other}", "/"] {
        assert_eq!(CloudPath::parse(bad), Err(RouteError::MalformedPath), "{bad:?}");
    }
    let path = CloudPath::parse("/v1/cloud/jobs/{job}").unwrap();
    assert_eq!(path.render(Some(&CloudJobId::new("job a/b").unwrap()), None).unwrap(), "/v1/cloud/jobs/job%20a%2Fb");
    assert_eq!(path.render(None, None), None);
    let baseline = CloudRouteTable::desktop_baseline();
    assert_eq!(baseline.endpoint(CloudRoute::Vision).unwrap().base, EndpointKey::Platform);
    assert!(baseline.endpoint(CloudRoute::VideoUnderstand).is_none());
}
