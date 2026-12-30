use std::collections::BTreeMap;
use std::sync::Mutex;

use codepuppy_account::{Edition, EndpointUrl};
use codepuppy_cloud::chosen_files::ChosenFile;
use codepuppy_cloud::video_archive::{ArchiveAttachment, ArchiveAttachmentKind, ArchiveMessage, ArchiveMime};
use codepuppy_cloud::{
    AccountNow, ChatArchiveCoordinator, ChatArchiveTurn, CheckedLimits, CloudContext, CloudJobService,
    CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, IdempotencyKey, LedgerCursor, ScheduleForm, SourceRange,
    TaskForm, UploadConsentLedger, UploadIntent, VideoSource,
};
use codepuppy_contracts::entities::{AccountId, CanonicalDirectory, ProjectId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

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

/// Notes how long each request may take and answers none.
#[derive(Default)]
struct Patience(Mutex<Vec<(String, Duration)>>);

impl HttpExchangePort for Patience {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        self.0.lock().unwrap().push((request.url().as_str().to_owned(), request.timeout()));
        Err(TransportFailure::Timeout)
    }
}

/// Holds a credential only for epoch 1, and records what was asked.
struct Credentials {
    token: String,
    asked: Mutex<Vec<(AccountEpoch, CloudAuthMode, CloudRoute)>>,
}

impl CloudCredentialPort for Credentials {
    fn bearer(&self, epoch: AccountEpoch, auth: CloudAuthMode, route: CloudRoute) -> Option<Redacted<String>> {
        self.asked.lock().unwrap().push((epoch, auth, route));
        (epoch == AccountEpoch::new(1)).then(|| Redacted::new(self.token.clone()))
    }
}

/// The files being uploaded now, and how much of which has left.
#[derive(Default)]
struct Files(Vec<Vec<u8>>, Arc<Mutex<Vec<(Sha256Digest, usize)>>>);

impl UploadSourcePort for Files {
    fn file(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        self.0.iter().find(|bytes| Sha256Digest::hash_bytes(bytes) == *digest).map(|bytes| Arc::from(bytes.as_slice()))
    }

    fn left(&self, digest: &Sha256Digest, bytes: usize) {
        self.1.lock().unwrap().push((*digest, bytes));
    }
}

fn transport(base: &str, routes: CloudRouteTable) -> (PlatformCloudTransport, Arc<Credentials>) {
    transport_with(base, routes, Files::default(), TOKEN)
}

fn transport_with(
    base: &str,
    routes: CloudRouteTable,
    files: Files,
    token: &str,
) -> (PlatformCloudTransport, Arc<Credentials>) {
    let credentials = Arc::new(Credentials { token: token.to_owned(), asked: Mutex::default() });
    let transport = PlatformCloudTransport::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        Arc::new(Endpoints(base.to_owned())),
        credentials.clone(),
        routes,
        Arc::new(files),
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
    assert_eq!(received.body, request.body(), "as the domain sealed it");
    assert_eq!(
        credentials.asked.lock().unwrap().as_slice(),
        [(AccountEpoch::new(1), CloudAuthMode::PlatformAccess, CloudRoute::JobDispatch)]
    );
}

/// The page of the account waits as long as the released client's, not as long as a tool may take.
/// The step of a cloud call says where it ran, which is where its requests go.
#[test]
fn the_cloud_is_the_computer_the_requests_go_to() {
    let (transport, _) = transport("https://cloud.example.test:8443/v1", CloudRouteTable::default());
    assert_eq!(transport.host().as_deref(), Some("cloud.example.test"));
}

#[test]
fn what_the_account_page_shows_is_waited_for_eight_seconds() {
    let http = Arc::new(Patience::default());
    let transport = PlatformCloudTransport::new(
        http.clone(),
        Arc::new(Endpoints(String::from("http://127.0.0.1:9"))),
        Arc::new(Credentials { token: TOKEN.to_owned(), asked: Mutex::default() }),
        CloudRouteTable::desktop_baseline(),
        Arc::new(Files::default()),
    );
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let page = LedgerCursor::first(AccountEpoch::new(1)).plan(&planner, RequestId::new("req_page").unwrap(), 200);
    for request in [page.unwrap(), search("req_search")] {
        assert_eq!(
            transport.send(&request).unwrap_err(),
            ambiguous(request.request_id().as_str(), AmbiguousCause::Timeout)
        );
    }
    let asked = http.0.lock().unwrap();
    let page = "http://127.0.0.1:9/v1/billing/transactions?view=statement&limit=200";
    assert_eq!(asked[0], (page.to_owned(), Duration::from_secs(8)));
    assert_eq!(asked[1].1, DEFAULT_CLOUD_TIMEOUT);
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
        Reply::json(402, r#"{"error":{"code":"account_wallet_insufficient","message":"no"}}"#),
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
        CloudFailure::PaymentRequired { code: None },
        CloudFailure::PaymentRequired { code: Some(String::from("account_wallet_insufficient")) },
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
    assert_eq!(
        path.render(Some(&CloudJobId::new("job a/b").unwrap()), None, None).unwrap(),
        "/v1/cloud/jobs/job%20a%2Fb"
    );
    assert_eq!(path.render(None, None, None), None);
    let baseline = CloudRouteTable::desktop_baseline();
    assert_eq!(baseline.endpoint(CloudRoute::Vision).unwrap().base, EndpointKey::Platform);
    assert_eq!(baseline.endpoint(CloudRoute::ArchiveTurn).unwrap().base, EndpointKey::Web);
    for of_account in [CloudRoute::AccountOverview, CloudRoute::LedgerPage] {
        assert_eq!(baseline.endpoint(of_account).unwrap().base, EndpointKey::Account);
    }
    assert!(baseline.endpoint(CloudRoute::WalletTicket).is_none());
}

const CLIP: &[u8] = b"\0\0\0\x18ftypmp42\0\xff\xfe--not a boundary\r\n";

fn video(request_id: &str, clip: &[u8]) -> DirectCloudHttpRequest {
    let digest = Sha256Digest::hash_bytes(clip);
    let input = br#"{"schema_version":1,"question":"q","source_range":{"start_ms":0,"end_ms":3000}}"#;
    let mut call = CloudToolCall::new(FirstPartyCloudTool::VideoUnderstand, input.to_vec());
    call.uploads.push(UploadIntent { digest, byte_size: clip.len() as u64 });
    call.video = Some(VideoSource { digest, range: SourceRange::new(0, 3000).unwrap() });
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    consents.grant(AccountEpoch::new(1), digest);
    CloudRequestPlanner::new(&limits, &consents)
        .plan_tool_call(AccountEpoch::new(1), RequestId::new(request_id).unwrap(), &call)
        .unwrap()
}

/// A platform token of `sub`, unsigned.
fn token_of(sub: &str) -> String {
    let claims = serde_json::json!({
        "schema_version": 1, "sub": sub, "scope": ["cloud.dispatch"], "iat": 1_000, "exp": 5_000,
        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
        "purpose": "cloud.dispatch",
    });
    let encoded = codepuppy_account::base64url(claims.to_string().as_bytes());
    format!("{}.{encoded}.sig", codepuppy_account::base64url(b"{\"alg\":\"EdDSA\"}"))
}

/// Takes `expected` off the front of `rest`.
fn exact<'a>(rest: &'a [u8], expected: &str) -> &'a [u8] {
    let found = String::from_utf8_lossy(&rest[..expected.len().min(rest.len())]).into_owned();
    rest.strip_prefix(expected.as_bytes()).unwrap_or_else(|| panic!("{expected:?} expected, {found:?} found"))
}

fn until<'a>(rest: &'a [u8], delimiter: &str) -> (&'a [u8], &'a [u8]) {
    let at = rest.windows(delimiter.len()).position(|window| window == delimiter.as_bytes()).unwrap();
    (&rest[..at], &rest[at + delimiter.len()..])
}

/// Reads the body the way `readVideoMultipart` of the platform gateway does, header for header.
#[test]
fn a_video_question_is_a_job_whose_clip_follows_its_envelope_and_manifest() {
    let server = TestServer::start(vec![Reply::json(202, r#"{"job_id":"job_v"}"#)]);
    let files = Files(vec![CLIP.to_vec()], Arc::default());
    let (transport, credentials) =
        transport_with(&server.base(), CloudRouteTable::desktop_baseline(), files, &token_of("tenant_1"));
    let request = video("req_video_1", CLIP);
    assert_eq!(transport.send(&request).unwrap(), CloudAnswer::Accepted { job: CloudJobId::new("job_v").unwrap() });
    assert_eq!(credentials.asked.lock().unwrap()[0].2, CloudRoute::VideoUnderstand);

    let received = server.next_request();
    assert_eq!(received.request_line(), "POST /v1/cloud/jobs HTTP/1.1");
    let content_type = received.header("content-type").unwrap();
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
    let uuid: Vec<usize> = boundary.strip_prefix("codepuppy-video-").unwrap().split('-').map(str::len).collect();
    assert_eq!(uuid, [8, 4, 4, 4, 12]);
    let json_part = |name: &str| {
        format!(
            "Content-Disposition: form-data; name=\"{name}\"\r\nContent-Type: application/json; charset=utf-8\r\n\r\n"
        )
    };
    let next = format!("\r\n--{boundary}\r\n");
    let rest = exact(&received.body, &format!("--{boundary}\r\n{}", json_part("envelope")));
    let (envelope, rest) = until(rest, &next);
    let (manifest, rest) = until(exact(rest, &json_part("manifest")), &next);
    let header = "Content-Disposition: form-data; name=\"file\"; filename=\"video\"\r\nContent-Type: video/mp4\r\n\r\n";
    let (clip, end) = until(exact(rest, header), &format!("\r\n--{boundary}--\r\n"));
    assert_eq!((clip, end), (CLIP, &b""[..]));

    let key = request.idempotency_key().unwrap().as_str();
    assert_eq!(
        serde_json::from_slice::<Value>(envelope).unwrap(),
        serde_json::json!({
            "schema_version": 1, "autonomy": "pipeline", "kind": "video-understanding", "idempotency_key": key,
            "input": { "schema_version": 1, "question": "q", "source_range": { "start_ms": 0, "end_ms": 3000 } },
            "artifact_policy": { "delivery": "descriptor_only" },
        })
    );
    let mut manifest: Value = serde_json::from_slice(manifest).unwrap();
    let created = manifest.as_object_mut().unwrap().remove("created_at").unwrap();
    assert!(crate::release_manifest::parse_rfc3339(created.as_str().unwrap()).is_some());
    let size = CLIP.len();
    assert_eq!(
        manifest,
        serde_json::json!({
            "schema_version": 1, "manifest_id": key, "tenant_id": "tenant_1", "retention_class": "standard",
            "consent_required": false, "file_count": 1, "total_bytes": size,
            "egress": [{ "egress_class": "explicit.file-upload", "enforcement": "required" }],
            "files": [{
                "path": "video", "size_bytes": size, "media_type": "video/mp4",
                "sha256": Sha256Digest::hash_bytes(CLIP).to_hex(),
            }],
        })
    );
}

fn archived_turn(attachments: Value) -> DirectCloudHttpRequest {
    let message = |id: &str, text: &str| ArchiveMessage {
        message_id: codepuppy_contracts::entities::MessageId::new(id).unwrap(),
        text: text.to_owned(),
        provider_id: String::from("codepuppy"),
        model_id: String::from("fable"),
        finish: None,
        tokens_output: None,
    };
    let attachments = attachments.as_array().unwrap().iter().map(|bytes| {
        let bytes = bytes.as_str().unwrap().as_bytes();
        ArchiveAttachment {
            on_assistant: false,
            kind: ArchiveAttachmentKind::File,
            mime: ArchiveMime::Pdf,
            byte_size: bytes.len() as u64,
            content_hash: Sha256Digest::hash_bytes(bytes),
            filename: None,
        }
    });
    let turn = ChatArchiveTurn {
        session: codepuppy_contracts::entities::SessionId::new("ses_1").unwrap(),
        title: None,
        user: message("msg_1", "问"),
        assistant: message("msg_2", "答"),
        attachments: attachments.collect(),
    };
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let clock = codepuppy_contracts::ports::ManualClock::default();
    let archive = ChatArchiveCoordinator::open(&NoFiles, None, &clock).unwrap();
    archive.plan_upload(&planner, AccountEpoch::new(1), RequestId::new("req_turn").unwrap(), &turn).unwrap()
}

struct NoFiles;

impl codepuppy_cloud::CloudStoragePorts for NoFiles {
    fn read(
        &self,
        _file: codepuppy_contracts::layout::CloudStateFile,
    ) -> Result<codepuppy_contracts::storage::RawReadOutcome, codepuppy_contracts::storage::StorageFailure> {
        Ok(codepuppy_contracts::storage::RawReadOutcome::Missing)
    }

    fn write(
        &self,
        _file: codepuppy_contracts::layout::CloudStateFile,
        _bytes: &[u8],
    ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_contracts::storage::StorageFailure>>
    {
        Ok(())
    }
}

/// The parts are those of `docs/contracts/chat-archive-upload.md` of alpha-web: `turn` is a plain
/// field, the attachments are files named by their position.
#[test]
fn an_archived_turn_is_a_text_field_with_its_attachments_behind_it() {
    let server = TestServer::start(vec![Reply::json(200, "{}"), Reply::json(400, r#"{"error":"turn_not_json"}"#)]);
    let files = Files(vec![b"%PDF-1".to_vec()], Arc::default());
    let (transport, _) = transport_with(&server.base(), CloudRouteTable::desktop_baseline(), files, TOKEN);
    let request = archived_turn(serde_json::json!(["%PDF-1"]));
    assert_eq!(transport.send(&request).unwrap(), CloudAnswer::Body(b"{}".to_vec()));
    let received = server.next_request();
    assert_eq!(received.request_line(), "POST /api/chat-archive/turns HTTP/1.1");
    let content_type = received.header("content-type").unwrap();
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
    let rest = exact(&received.body, &format!("--{boundary}\r\nContent-Disposition: form-data; name=\"turn\"\r\n\r\n"));
    let (turn, rest) = until(rest, &format!("\r\n--{boundary}\r\n"));
    assert_eq!(turn, request.body());
    let header = "Content-Disposition: form-data; name=\"attachment_0\"; filename=\"attachment_0\"\r\n\
                  Content-Type: application/pdf\r\n\r\n";
    assert_eq!(exact(rest, header), format!("%PDF-1\r\n--{boundary}--\r\n").as_bytes());

    let refused = CloudFailure::InvalidRequest { code: Some(String::from("turn_not_json")) };
    assert_eq!(transport.send(&archived_turn(serde_json::json!([]))), Err(MutationFailure::definite(refused)));
}

/// Of the whole body that goes out only the clip counts for whoever waits: nothing of it has left with the envelope, and
/// all of it before the end of the form.
#[test]
fn whoever_waits_for_a_clip_hears_how_much_of_the_clip_has_left() {
    let server = TestServer::start(vec![Reply::json(202, r#"{"job_id":"job_v"}"#)]);
    let clip = [CLIP, &vec![7; 300_000]].concat();
    let left = Arc::<Mutex<Vec<_>>>::default();
    let files = Files(vec![clip.clone()], Arc::clone(&left));
    let (transport, _) =
        transport_with(&server.base(), CloudRouteTable::desktop_baseline(), files, &token_of("tenant_1"));
    transport.send(&video("req_video_2", &clip)).unwrap();
    let left = left.lock().unwrap();
    assert!(left.iter().all(|(digest, _)| *digest == Sha256Digest::hash_bytes(&clip)));
    let left: Vec<usize> = left.iter().map(|(_, bytes)| *bytes).collect();
    assert!(left.len() > 2 && left.is_sorted() && left[0] < 64 * 1024, "{left:?}");
    assert_eq!(left.last(), Some(&clip.len()));

    let (envelope, watched) = (vec![0; 10], Some((Sha256Digest::hash_bytes(&clip), 10..13)));
    let body = UploadBody { watched, ..UploadBody::of(envelope, String::new()) };
    let heard = Arc::<Mutex<Vec<_>>>::default();
    let sent = body.progress(Arc::new(Files(Vec::new(), Arc::clone(&heard)))).unwrap();
    [0, 10, 11, 13, 20].into_iter().for_each(|of_the_whole| sent(of_the_whole));
    let heard: Vec<usize> = heard.lock().unwrap().iter().map(|(_, bytes)| *bytes).collect();
    assert_eq!(heard, [0, 0, 1, 3, 3]);
}

/// An upload without its bytes would be refused for good; it stays here and can be sent later.
/// Files the user had to agree to leave with a permit of the website for exactly that list, a new one every time. Without one
/// nothing of them leaves, and files nobody was asked about need none.
#[test]
fn files_the_user_agreed_to_leave_with_a_permit_for_their_list_and_not_without() {
    let limits = CheckedLimits::locked().unwrap();
    let review = json!({ "kind": "cloud", "behavior": { "pipelineKind": "code-review", "inputContract": [] } });
    let form = TaskForm::of(&review).unwrap();
    let now = AccountNow { epoch: AccountEpoch::new(1), id: Some(AccountId::new("usr_1").unwrap()) };
    let folder = CanonicalDirectory::new("/work/a").unwrap();
    let task = |content: &str| {
        let file = ChosenFile { path: String::from("a.md"), bytes: content.as_bytes().to_vec() };
        let bare = form.prepare(&BTreeMap::new(), &now).unwrap();
        let (task, _) = bare
            .with_files(vec![file], ProjectId::new("prj_a").unwrap(), &folder, "2026-12-28T10:00:00.000Z", &limits)
            .unwrap();
        // The user chose the folder of the project, which is their agreement for it, as the form has it.
        let consents = UploadConsentLedger::new().agree(&task);
        let call = task.authorize(&now, folder.clone()).unwrap().1;
        let planner = CloudRequestPlanner::new(&limits, &consents);
        planner.plan_tool_call(now.epoch, RequestId::new("req_files").unwrap(), &call).unwrap()
    };
    let taken = || Reply::json(202, r#"{"schema_version":1,"job_id":"job_1","status":"queued"}"#);
    let server = TestServer::start(vec![
        taken(),
        Reply::json(200, r#"{"upload_consent":"permit-1"}"#),
        taken(),
        Reply::json(200, r#"{"upload_consent":"permit-2"}"#),
        taken(),
        Reply::json(503, "{}"),
        Reply::json(200, "{}"),
        Reply::json(401, "{}"),
    ]);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let done = Ok(CloudAnswer::Accepted { job: CloudJobId::new("job_1").unwrap() });
    assert_eq!(transport.send(&task("fn main() {}")), done);
    assert_eq!(server.next_request().header("x-codepuppy-upload-consent"), None);

    let request = task("me@example.com");
    for permit in ["permit-1", "permit-2"] {
        assert_eq!(transport.send(&request), done);
        let asked = server.next_request();
        assert_eq!(asked.request_line(), "POST /auth/upload-consent HTTP/1.1");
        assert_eq!(asked.header("authorization").unwrap(), format!("Bearer {TOKEN}"));
        let list = request.agreed().unwrap();
        let sha256 = Sha256Digest::hash_bytes(list.as_bytes()).to_hex();
        let expected = json!({ "schema_version": 1, "manifest": list, "manifest_sha256": sha256 });
        assert_eq!(serde_json::from_slice::<Value>(&asked.body).unwrap(), expected);
        let sent = server.next_request();
        assert_eq!(sent.request_line(), "POST /v1/cloud/jobs HTTP/1.1");
        assert_eq!(sent.header("x-codepuppy-upload-consent").unwrap(), permit);
        assert_eq!(sent.body, request.body());
    }
    let none = || CloudFailure::InvalidRequest { code: Some(String::from("upload-consent-issuance-failed")) };
    for failure in [none(), none(), CloudFailure::Unauthorized] {
        let came = transport.send_observed(&request);
        assert_eq!((came.answer, came.never_sent), (Err(MutationFailure::definite(failure)), true));
        assert_eq!(server.next_request().request_line(), "POST /auth/upload-consent HTTP/1.1");
    }
}

#[test]
fn an_upload_whose_file_is_gone_never_leaves() {
    let server = TestServer::start(vec![Reply::json(200, "{}")]);
    let (transport, _) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let kept = Err(MutationFailure::definite(CloudFailure::ContractIncompatible));
    assert_eq!(transport.send(&video("req_gone", CLIP)), kept);
    assert_eq!(transport.send(&archived_turn(serde_json::json!(["%PDF-1"]))), kept);
    let text = b"no container";
    let files = Files(vec![text.to_vec()], Arc::default());
    let (transport, _) =
        transport_with(&server.base(), CloudRouteTable::desktop_baseline(), files, &token_of("tenant_1"));
    assert_eq!(transport.send(&video("req_text", text)), kept, "not a video");
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.drain().is_empty());
}

#[test]
fn every_shape_of_refusal_names_its_code() {
    for (body, code) in [
        (r#"{"error":{"code":"payload_invalid"}}"#, Some("payload_invalid")),
        (r#"{"error":"upload rejected","code":"upload_manifest_missing"}"#, Some("upload_manifest_missing")),
        (r#"{"error":"turn_part_missing"}"#, Some("turn_part_missing")),
        (r#"{"error":"payload too large"}"#, None),
        ("{}", None),
    ] {
        assert_eq!(error_code(body.as_bytes()).as_deref(), code, "{body}");
    }
}

/// Cloud state that is not kept.
struct Forgets;

impl codepuppy_cloud::CloudStoragePorts for Forgets {
    fn read(&self, _: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        Ok(RawReadOutcome::Missing)
    }

    fn write(&self, _: CloudStateFile, _: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        Ok(())
    }
}

struct First;

impl codepuppy_cloud::AccountEpochPort for First {
    fn current(&self) -> codepuppy_cloud::AccountNow {
        codepuppy_cloud::AccountNow {
            epoch: AccountEpoch::new(1),
            id: codepuppy_contracts::entities::AccountId::new("acct_1").ok(),
        }
    }
}

#[test]
fn a_schedule_is_made_changed_listed_and_ended_at_its_addresses() {
    let view = r#"{"id":"sch_1","enabled":true,"next_fire_at":1784700000000,"disabled_reason":null,"envelope":{}}"#;
    let server = TestServer::start(vec![
        Reply::json(200, r#"{"schedules":[]}"#),
        Reply::json(201, view),
        Reply::json(200, view),
        Reply::json(200, r#"{"schedules":[{"id":"sch_1","enabled":false}]}"#),
        Reply::json(
            200,
            r#"{"runs":[{"schedule_id":"sch_1","job_id":null,"fired_at":8,"outcome":"skipped_quota"},
                {"schedule_id":"sch_1","job_id":"job_1","fired_at":7,"outcome":"dispatched"},
                {"schedule_id":"sch_1","job_id":null,"fired_at":6,"outcome":"reserved"}]}"#,
        ),
        Reply::json(200, r#"{"jobs":[{"schedule_id":"sch_1","job_id":"job_1","fired_at":7}]}"#),
        Reply::json(200, r#"{"artifacts":[]}"#),
        Reply::json(200, r#"{"deleted":"sch_1"}"#),
    ]);
    let (transport, credentials) = transport(&server.base(), CloudRouteTable::desktop_baseline());
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let (ids, clock) = (SequentialIdMint::default(), ManualClock::starting_at(UtcTimestamp::from_epoch_millis(9)));
    let ctx = CloudContext { transport: &transport, storage: &Forgets, ids: &ids, clock: &clock, account: &First };
    let jobs = CloudJobService::default();
    let form = ScheduleForm::for_task("周报", String::from("0 9 * * 1"), "写周报", None);
    let automation = codepuppy_contracts::entities::AutomationId::new("auto_1").unwrap();
    let id = jobs.make_schedule(&automation, &form, true, &planner, &ctx).unwrap().id;
    jobs.turn_schedule(&id, false, &planner, &ctx).unwrap();
    assert_eq!(jobs.schedules(&planner, &ctx).unwrap().len(), 1);
    let passed = jobs.passed_over(&id, &planner, &ctx).unwrap();
    assert_eq!(passed.iter().map(|run| run.outcome.as_str()).collect::<Vec<_>>(), ["skipped_quota"]);
    let fired = jobs.fired_jobs(UtcTimestamp::from_epoch_millis(5), &planner, &ctx).unwrap();
    assert!(jobs.made(&fired[0].job, &planner, &ctx).unwrap().is_empty());
    jobs.end_schedule(&id, &planner, &ctx).unwrap();

    let received: Vec<_> = std::iter::repeat_with(|| server.next_request()).take(8).collect();
    let lines: Vec<_> = received.iter().map(|request| request.request_line().to_owned()).collect();
    assert_eq!(
        lines,
        [
            "GET /v1/cloud/schedules HTTP/1.1",
            "POST /v1/cloud/schedules HTTP/1.1",
            "PATCH /v1/cloud/schedules/sch_1 HTTP/1.1",
            "GET /v1/cloud/schedules HTTP/1.1",
            "GET /v1/cloud/schedules/sch_1/runs HTTP/1.1",
            "GET /v1/cloud/jobs?since=5&origin=schedule&limit=100 HTTP/1.1",
            "GET /v1/cloud/jobs/job_1/artifacts HTTP/1.1",
            "DELETE /v1/cloud/schedules/sch_1 HTTP/1.1",
        ]
    );
    assert_eq!(received[2].body, br#"{"enabled":false}"#);
    assert_eq!(received[2].header("content-type").unwrap(), "application/json");
    assert!(received.iter().all(|request| request.header("authorization").is_some()));
    assert_eq!(credentials.asked.lock().unwrap().len(), 8);
}

#[test]
fn i46_platform_reports_retry_after_header_on_429_and_handles_bad_input_safely() {
    struct ScriptedHttp(Mutex<std::collections::VecDeque<HttpResponse>>);
    impl HttpExchangePort for ScriptedHttp {
        fn exchange(&self, _: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            Ok(self.0.lock().unwrap().pop_front().unwrap())
        }
    }

    let http = Arc::new(ScriptedHttp(Mutex::new(std::collections::VecDeque::from([
        HttpResponse {
            status: 429,
            headers: vec![(String::from("Retry-After"), String::from(" 45 "))],
            body: b"{}".to_vec(),
        },
        HttpResponse {
            status: 429,
            headers: vec![(String::from("retry-after"), String::from("not-a-number"))],
            body: b"{}".to_vec(),
        },
        HttpResponse {
            status: 200,
            headers: vec![(String::from("Retry-After"), String::from("99"))],
            body: br#"{"results":[]}"#.to_vec(),
        },
    ]))));
    let transport = PlatformCloudTransport::new(
        http,
        Arc::new(Endpoints(String::from("http://127.0.0.1:9"))),
        Arc::new(Credentials { token: TOKEN.to_owned(), asked: Mutex::default() }),
        CloudRouteTable::desktop_baseline(),
        Arc::new(Files::default()),
    );
    assert_eq!(
        transport.send_observing_retry_after(&search("req_ra_1")),
        (Err(MutationFailure::definite(CloudFailure::RateLimited)), Some(45))
    );
    assert_eq!(
        transport.send_observing_retry_after(&search("req_ra_2")),
        (Err(MutationFailure::definite(CloudFailure::RateLimited)), None)
    );
    assert_eq!(
        transport.send_observing_retry_after(&search("req_ra_3")),
        (Ok(CloudAnswer::Body(br#"{"results":[]}"#.to_vec())), None)
    );

    // `send_observed` distinguishes certainly-not-arrived (`Unreachable`) from sent-then-lost (`ConnectionLost`/`Timeout`).
    struct FailingHttp(Mutex<std::collections::VecDeque<TransportFailure>>);
    impl HttpExchangePort for FailingHttp {
        fn exchange(&self, _: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            Err(self.0.lock().unwrap().pop_front().unwrap())
        }
    }
    let fail_http = Arc::new(FailingHttp(Mutex::new(std::collections::VecDeque::from([
        TransportFailure::Unreachable,
        TransportFailure::ConnectionLost,
        TransportFailure::Timeout,
    ]))));
    let fail_transport = PlatformCloudTransport::new(
        fail_http,
        Arc::new(Endpoints(String::from("http://127.0.0.1:9"))),
        Arc::new(Credentials { token: TOKEN.to_owned(), asked: Mutex::default() }),
        CloudRouteTable::desktop_baseline(),
        Arc::new(Files::default()),
    );
    assert!(fail_transport.send_observed(&search("req_unreach")).never_sent);
    assert!(!fail_transport.send_observed(&search("req_lost")).never_sent);
    assert!(!fail_transport.send_observed(&search("req_timeout")).never_sent);
}
