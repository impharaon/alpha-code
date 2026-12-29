//! The cloud domain's direct HTTP transport ([`CloudTransportPort`]).
//!
//! The domain names routes by [`CloudRoute`]; this adapter owns their URLs ([`CloudRouteTable`])
//! and sends each [`DirectCloudHttpRequest`] exactly once, never retrying. Its answer is classified
//! for the at-most-once ledger:
//!
//! - `2xx`: [`CloudAnswer::Accepted`] for a job route (the body's `job_id`), otherwise
//!   [`CloudAnswer::Body`]. A job route whose `2xx` body names no job is ambiguous: the cloud took
//!   the request, so the ledger must keep it.
//! - a definite `4xx` refusal: [`MutationFailure::Definite`] with its [`CloudFailure`]; `408` is
//!   ambiguous.
//! - `5xx`, any other status, a timeout or a lost connection: [`MutationFailure::Ambiguous`] with
//!   the request id as correlation id, so the domain reconciles read-only.
//! - a request this adapter cannot send (no credential, no route, no endpoint): definite, since
//!   nothing left the machine.
//!
//! Headers: `Authorization: Bearer` with the credential of the request's epoch and purpose,
//! `X-Request-Id` (the desktop baseline's correlation header) and, on mutating routes,
//! `Idempotency-Key` with the domain's key. A task with files the user had to agree to goes with a permit of the website for
//! exactly the list they agreed to; without one nothing of it leaves.

pub mod attachment;
pub mod chosen;
pub mod clip;
pub mod output;
pub mod runs;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_account::{EndpointKey, EndpointSet};
use codepuppy_cloud::chosen_files::NO_PERMIT;
use codepuppy_cloud::{
    ArtifactRef, CloudAnswer, CloudFailure, CloudRoute, CloudTransportPort, DirectCloudHttpRequest, HttpMethod,
    ReconcileFinding, SendObservation,
};
use codepuppy_contracts::entities::{AccountEpoch, CloudAuthMode, CloudJobId, CloudScheduleId, RequestId};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest};
use serde_json::{Value, json};

use crate::network::account::EndpointSource;
use crate::network::http::{HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, HttpVerb, TransportFailure};
use crate::network::upload::{self, UploadBody, UploadSourcePort};
use crate::network::{ambiguity, percent_encode};

/// Default deadline of one cloud request.
pub const DEFAULT_CLOUD_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the page of the account waits for what it shows (`packages/ui-mac/src/main/codepuppy-account.ts`).
const DISPLAY_READ_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a permit is waited for (`packages/ui-mac/src/main/codepuppy-web-upload-consent.ts`).
const PERMIT_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest `error.code` kept from a refusal body.
const MAX_ERROR_CODE_BYTES: usize = 128;

/// One segment of a route path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PathSegment {
    Fixed(String),
    /// The addressed job (`{job}`).
    Job,
    /// The addressed schedule (`{schedule}`).
    Schedule,
    /// The request id of a reconciliation (`{request_id}`).
    RequestId,
}

/// Why a route template was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RouteError {
    #[error("a route path starts with '/' and holds only unreserved characters and placeholders")]
    MalformedPath,
}

/// A route path below an endpoint, such as `/v1/cloud/jobs/{job}/cancel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudPath {
    segments: Vec<PathSegment>,
}

impl CloudPath {
    pub fn parse(template: &str) -> Result<Self, RouteError> {
        let body = template.strip_prefix('/').ok_or(RouteError::MalformedPath)?;
        let segments = body
            .split('/')
            .map(|segment| match segment {
                "{job}" => Ok(PathSegment::Job),
                "{schedule}" => Ok(PathSegment::Schedule),
                "{request_id}" => Ok(PathSegment::RequestId),
                fixed
                    if !fixed.is_empty()
                        && fixed
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')) =>
                {
                    Ok(PathSegment::Fixed(fixed.to_owned()))
                }
                _ => Err(RouteError::MalformedPath),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { segments })
    }

    fn render(
        &self,
        job: Option<&CloudJobId>,
        schedule: Option<&CloudScheduleId>,
        request: Option<&RequestId>,
    ) -> Option<String> {
        let mut out = String::new();
        for segment in &self.segments {
            out.push('/');
            match segment {
                PathSegment::Fixed(text) => out.push_str(text),
                PathSegment::Job => out.push_str(&percent_encode(job?.as_str())),
                PathSegment::Schedule => out.push_str(&percent_encode(schedule?.as_str())),
                PathSegment::RequestId => out.push_str(&percent_encode(request?.as_str())),
            }
        }
        Some(out)
    }
}

/// Where one route is sent: an endpoint of the resolved set and a path below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudEndpoint {
    pub base: EndpointKey,
    pub path: CloudPath,
}

/// The read-only lookup of what the cloud recorded for a request id. `200` is
/// [`ReconcileFinding::Received`] (with the body's `job_id` when present), `404` is
/// [`ReconcileFinding::NotReceived`]; anything else got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileEndpoint {
    pub endpoint: CloudEndpoint,
    /// The route whose credential the lookup uses.
    pub credential_of: CloudRoute,
}

/// The URL of every route the composition root enabled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudRouteTable {
    routes: Vec<(CloudRoute, CloudEndpoint)>,
    reconcile: Option<ReconcileEndpoint>,
}

impl CloudRouteTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// The routes the desktop baseline sends (`packages/ui-mac/src/main/cloud-native-tools.ts`
    /// with `CODEPUPPY_PATHS` of `packages/ext/host/shared/codepuppy-config.ts`): the five synchronous tools on
    /// the platform gateway, account status and the jobs API on the cloud endpoint, what the account
    /// has and its ledger on the account service, and the chat archive on the website. Video
    /// understanding is a job whose clip travels with its envelope; the gateway's `/v1/tools/video`
    /// serves its own jobs only. The wallet session belongs to the account gateway. The
    /// reconciliation lookup stays unmapped: the cloud has no read of a job by its request id, and
    /// an address it does not know would pass for one that says nothing was received.
    pub fn desktop_baseline() -> Self {
        let mut table = Self::new();
        let entries: [(CloudRoute, EndpointKey, &str); 22] = [
            (CloudRoute::WebSearch, EndpointKey::Platform, "/v1/tools/web_search"),
            (CloudRoute::WebFetch, EndpointKey::Platform, "/v1/tools/web_fetch"),
            (CloudRoute::Vision, EndpointKey::Platform, "/v1/tools/vision"),
            (CloudRoute::ImageGenerate, EndpointKey::Platform, "/v1/tools/image_generate"),
            (CloudRoute::Decide, EndpointKey::Platform, "/v1/tools/decide"),
            (CloudRoute::AccountStatus, EndpointKey::Cloud, "/v1/cloud/account-status"),
            (CloudRoute::JobDispatch, EndpointKey::Cloud, "/v1/cloud/jobs"),
            (CloudRoute::JobStatus, EndpointKey::Cloud, "/v1/cloud/jobs/{job}"),
            (CloudRoute::JobCancel, EndpointKey::Cloud, "/v1/cloud/jobs/{job}/cancel"),
            (CloudRoute::VideoUnderstand, EndpointKey::Cloud, "/v1/cloud/jobs"),
            (CloudRoute::JobFiles, EndpointKey::Cloud, "/v1/cloud/jobs/{job}/artifacts"),
            (CloudRoute::FiredJobs, EndpointKey::Cloud, "/v1/cloud/jobs"),
            (CloudRoute::Schedules, EndpointKey::Cloud, "/v1/cloud/schedules"),
            (CloudRoute::ScheduleMake, EndpointKey::Cloud, "/v1/cloud/schedules"),
            (CloudRoute::ScheduleChange, EndpointKey::Cloud, "/v1/cloud/schedules/{schedule}"),
            (CloudRoute::ScheduleEnd, EndpointKey::Cloud, "/v1/cloud/schedules/{schedule}"),
            (CloudRoute::ScheduleRuns, EndpointKey::Cloud, "/v1/cloud/schedules/{schedule}/runs"),
            (CloudRoute::AccountOverview, EndpointKey::Account, "/v1/account/summary"),
            (CloudRoute::LedgerPage, EndpointKey::Account, "/v1/billing/transactions"),
            (CloudRoute::ArchiveTurn, EndpointKey::Web, "/api/chat-archive/turns"),
            (CloudRoute::ArchiveKeywords, EndpointKey::Web, "/api/chat-archive/keywords"),
            (CloudRoute::UploadPermit, EndpointKey::Web, "/auth/upload-consent"),
        ];
        for (route, base, template) in entries {
            if let Ok(path) = CloudPath::parse(template) {
                table = table.with_route(route, CloudEndpoint { base, path });
            }
        }
        table
    }

    /// Maps `route`, replacing an earlier mapping.
    pub fn with_route(mut self, route: CloudRoute, endpoint: CloudEndpoint) -> Self {
        self.routes.retain(|(known, _)| *known != route);
        self.routes.push((route, endpoint));
        self
    }

    pub fn with_reconcile(mut self, reconcile: ReconcileEndpoint) -> Self {
        self.reconcile = Some(reconcile);
        self
    }

    pub fn endpoint(&self, route: CloudRoute) -> Option<&CloudEndpoint> {
        self.routes.iter().find(|(known, _)| *known == route).map(|(_, endpoint)| endpoint)
    }
}

/// The credential a request is sent with. The composition root answers from the account domain
/// (`AccountService::credential_for` with the route's purpose) and returns `None` when `epoch`
/// is no longer the current account epoch, so a request of an earlier account is never sent
/// with the new account's token.
pub trait CloudCredentialPort: Send + Sync {
    fn bearer(&self, epoch: AccountEpoch, auth: CloudAuthMode, route: CloudRoute) -> Option<Redacted<String>>;
}

/// Sends the cloud domain's requests over HTTP.
pub struct PlatformCloudTransport {
    http: Arc<dyn HttpExchangePort>,
    endpoints: Arc<dyn EndpointSource>,
    credentials: Arc<dyn CloudCredentialPort>,
    routes: CloudRouteTable,
    uploads: Arc<dyn UploadSourcePort>,
    timeout: Duration,
}

impl fmt::Debug for PlatformCloudTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformCloudTransport").field("routes", &self.routes).finish_non_exhaustive()
    }
}

/// A route that reads, a credential, a URL: what [`PlatformCloudTransport::build`] needs.
struct Target<'a> {
    /// The credential it is sent with.
    bearer: Option<Redacted<String>>,
    route: CloudRoute,
    endpoint: &'a CloudEndpoint,
    job: Option<&'a CloudJobId>,
    schedule: Option<&'a CloudScheduleId>,
    request_id: &'a RequestId,
}

impl PlatformCloudTransport {
    pub fn new(
        http: Arc<dyn HttpExchangePort>,
        endpoints: Arc<dyn EndpointSource>,
        credentials: Arc<dyn CloudCredentialPort>,
        routes: CloudRouteTable,
        uploads: Arc<dyn UploadSourcePort>,
    ) -> Self {
        Self { http, endpoints, credentials, routes, uploads, timeout: DEFAULT_CLOUD_TIMEOUT }
    }

    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The URL and authenticated request of `target`, with the credential it carries. Without endpoints or a valid URL the route
    /// does not match its contract; without a credential it is unauthorised.
    fn build(
        &self,
        target: &Target<'_>,
        verb: HttpVerb,
        query: &[(&'static str, String)],
    ) -> Result<(HttpRequest, Redacted<String>), CloudFailure> {
        let endpoints: EndpointSet = self.endpoints.endpoints(None).ok_or(CloudFailure::ContractIncompatible)?;
        let path = target
            .endpoint
            .path
            .render(target.job, target.schedule, Some(target.request_id))
            .ok_or(CloudFailure::ContractIncompatible)?;
        let mut text = format!("{}{path}", endpoints.get(target.endpoint.base).as_str());
        if !query.is_empty() {
            let pairs: Vec<String> = query
                .iter()
                .map(|(name, value)| format!("{}={}", percent_encode(name), percent_encode(value)))
                .collect();
            text.push('?');
            text.push_str(&pairs.join("&"));
        }
        let url = HttpUrl::parse(&text).map_err(|_| CloudFailure::ContractIncompatible)?;
        let bearer = target.bearer.clone().ok_or(CloudFailure::Unauthorized)?;
        let timeout = match target.route {
            CloudRoute::AccountOverview | CloudRoute::LedgerPage => self.timeout.min(DISPLAY_READ_TIMEOUT),
            CloudRoute::UploadPermit => self.timeout.min(PERMIT_TIMEOUT),
            _ => self.timeout,
        };
        HttpRequest::new(verb, url, timeout)
            .header("Accept", "application/json")
            .and_then(|request| request.header("X-Request-Id", target.request_id.as_str()))
            .and_then(|request| request.bearer(bearer.clone()))
            .map(|request| (request, bearer))
            .map_err(|_| CloudFailure::ContractIncompatible)
    }

    /// The permit for the files in `request`, where the user had to agree to them. It is good for one task and less than a
    /// minute, so every time the request leaves it is asked for again.
    fn permit(
        &self,
        request: &DirectCloudHttpRequest,
        bearer: Option<Redacted<String>>,
    ) -> Result<Option<Redacted<String>>, CloudFailure> {
        let Some(list) = request.agreed() else { return Ok(None) };
        let route = CloudRoute::UploadPermit;
        let endpoint = self.routes.endpoint(route).ok_or(CloudFailure::ContractIncompatible)?;
        let target = Target { bearer, route, endpoint, job: None, schedule: None, request_id: request.request_id() };
        let (http, _) = self.build(&target, HttpVerb::Post, &[])?;
        let sha256 = Sha256Digest::hash_bytes(list.as_bytes()).to_hex();
        let asked = json!({ "schema_version": 1, "manifest": list, "manifest_sha256": sha256 });
        let http = http.header("Content-Type", "application/json").map_err(|_| CloudFailure::ContractIncompatible)?;
        let none = || CloudFailure::InvalidRequest { code: Some(NO_PERMIT.to_owned()) };
        let answer = self.http.exchange(&http.body(asked.to_string().into_bytes())).map_err(|_| none())?;
        if answer.status == 401 {
            return Err(CloudFailure::Unauthorized);
        }
        let said: Option<Value> = serde_json::from_slice(&answer.body).ok().filter(|_| answer.status == 200);
        let permit =
            said.as_ref().and_then(|said| said.get("upload_consent")?.as_str()).filter(|text| !text.is_empty());
        permit.map(|permit| Some(Redacted::new(permit.to_owned()))).ok_or_else(none)
    }

    /// Builds the signed HTTP request for one direct cloud call without sending it.
    fn build_http(
        &self,
        request: &DirectCloudHttpRequest,
        bearer: Option<Redacted<String>>,
    ) -> Result<HttpRequest, MutationFailure<CloudFailure>> {
        // Nothing has left the machine on any of these refusals.
        let endpoint = self
            .routes
            .endpoint(request.route())
            .ok_or(MutationFailure::definite(CloudFailure::ContractIncompatible))?;
        let verb = match request.method() {
            HttpMethod::Get => HttpVerb::Get,
            HttpMethod::Post => HttpVerb::Post,
            HttpMethod::Patch => HttpVerb::Patch,
            HttpMethod::Delete => HttpVerb::Delete,
        };
        let target = Target {
            bearer,
            route: request.route(),
            endpoint,
            job: request.job(),
            schedule: request.schedule(),
            request_id: request.request_id(),
        };
        let incompatible = || MutationFailure::definite(CloudFailure::ContractIncompatible);
        let (mut http, bearer) = self.build(&target, verb, request.query()).map_err(MutationFailure::definite)?;
        if let Some(key) = request.idempotency_key() {
            http = http.header("Idempotency-Key", key.as_str()).map_err(|_| incompatible())?;
        }
        if matches!(verb, HttpVerb::Post | HttpVerb::Patch) {
            let body = if upload::uploads(request.route()) {
                upload::body(request, &bearer, self.uploads.as_ref()).ok_or_else(incompatible)?
            } else {
                UploadBody::of(request.body().to_vec(), String::from("application/json"))
            };
            http = http.header("Content-Type", &body.content_type).map_err(|_| incompatible())?;
            if let Some(sent) = body.progress(Arc::clone(&self.uploads)) {
                http = http.telling(sent);
            }
            http = http.body(body.bytes);
        }
        Ok(http)
    }

    /// Sends `request` once with `bearer`, reporting integer `Retry-After` seconds on HTTP 429 and
    /// whether the transport proved the request never reached the server (`Unreachable`/`NotPermitted`).
    fn exchange_observed(&self, request: &DirectCloudHttpRequest, bearer: Option<Redacted<String>>) -> SendObservation {
        let correlation = request.request_id().as_str();
        let permitted = self.permit(request, bearer.clone()).map_err(MutationFailure::definite).and_then(|permit| {
            let http = self.build_http(request, bearer)?;
            let Some(permit) = permit else { return Ok(http) };
            http.permit(permit).map_err(|_| MutationFailure::definite(CloudFailure::ContractIncompatible))
        });
        let http = match permitted {
            Ok(http) => http,
            Err(failure) => return SendObservation { answer: Err(failure), retry_after_s: None, never_sent: true },
        };
        match self.http.exchange(&http) {
            Ok(response) => SendObservation {
                answer: classify(request.route(), &response, correlation),
                retry_after_s: retry_after_seconds(&response),
                never_sent: false,
            },
            Err(TransportFailure::NotPermitted) => SendObservation {
                answer: Err(MutationFailure::definite(CloudFailure::ContractIncompatible)),
                retry_after_s: None,
                never_sent: true,
            },
            Err(failure) => SendObservation {
                answer: Err(MutationFailure::Ambiguous {
                    correlation_id: correlation.to_owned(),
                    cause: ambiguity(failure),
                }),
                retry_after_s: None,
                never_sent: failure == TransportFailure::Unreachable,
            },
        }
    }
}

/// Parses an integer-seconds `Retry-After` header on HTTP 429; bad or absent values return `None`.
fn retry_after_seconds(response: &HttpResponse) -> Option<u64> {
    if response.status != 429 {
        return None;
    }
    response.headers.iter().find_map(|(name, value)| {
        name.eq_ignore_ascii_case("retry-after").then(|| value.trim().parse::<u64>().ok()).flatten()
    })
}

/// True for routes the cloud answers with an accepted job.
const fn expects_job(route: CloudRoute) -> bool {
    matches!(route, CloudRoute::JobDispatch | CloudRoute::VideoUnderstand)
}

fn job_of(body: &[u8]) -> Option<CloudJobId> {
    let value: Value = serde_json::from_slice(body).ok()?;
    CloudJobId::new(value.get("job_id")?.as_str()?).ok()
}

/// The refusal code of an answer: the gateway's tools write `error.code`, its jobs `code` next to
/// a sentence, the website a code as `error`.
fn error_code(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let error = value.get("error");
    let code = value.get("code").or_else(|| error?.get("code")).or(error)?.as_str()?;
    let usable = !code.is_empty()
        && code.len() <= MAX_ERROR_CODE_BYTES
        && code.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'));
    usable.then(|| code.to_owned())
}

/// Classifies a cloud response for the ledger.
fn classify(
    route: CloudRoute,
    response: &HttpResponse,
    correlation: &str,
) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    let ambiguous = |cause| MutationFailure::Ambiguous { correlation_id: correlation.to_owned(), cause };
    match response.status {
        200..=299 if expects_job(route) => job_of(&response.body)
            .map(|job| CloudAnswer::Accepted { job })
            .ok_or_else(|| ambiguous(AmbiguousCause::ServerError)),
        200..=299 => Ok(CloudAnswer::Body(response.body.clone())),
        401 => Err(MutationFailure::definite(CloudFailure::Unauthorized)),
        402 => Err(MutationFailure::definite(CloudFailure::PaymentRequired { code: error_code(&response.body) })),
        403 => Err(MutationFailure::definite(CloudFailure::Forbidden)),
        404 => Err(MutationFailure::definite(CloudFailure::NotFound)),
        408 => Err(ambiguous(AmbiguousCause::Timeout)),
        409 => Err(MutationFailure::definite(CloudFailure::Conflict)),
        429 => Err(MutationFailure::definite(CloudFailure::RateLimited)),
        400..=499 => Err(MutationFailure::definite(CloudFailure::InvalidRequest { code: error_code(&response.body) })),
        _ => Err(ambiguous(AmbiguousCause::ServerError)),
    }
}

impl CloudTransportPort for PlatformCloudTransport {
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        self.send_observed(request).answer
    }

    fn send_observing_retry_after(
        &self,
        request: &DirectCloudHttpRequest,
    ) -> (Result<CloudAnswer, MutationFailure<CloudFailure>>, Option<u64>) {
        let obs = self.send_observed(request);
        (obs.answer, obs.retry_after_s)
    }

    fn send_observed(&self, request: &DirectCloudHttpRequest) -> SendObservation {
        self.exchange_observed(request, self.credentials.bearer(request.epoch(), request.auth(), request.route()))
    }

    fn host(&self) -> Option<String> {
        let endpoints = self.endpoints.endpoints(None)?;
        HttpUrl::parse(endpoints.get(EndpointKey::Cloud).as_str()).ok().map(|url| url.host().to_owned())
    }

    fn credential(&self, epoch: AccountEpoch, route: CloudRoute) -> Option<Redacted<String>> {
        self.credentials.bearer(epoch, route.required_auth(), route)
    }

    fn looks_up_requests(&self) -> bool {
        self.routes.reconcile.is_some()
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        let unreachable = ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport };
        let Some(reconcile) = &self.routes.reconcile else { return unreachable };
        let target = Target {
            bearer: self.credential(epoch, reconcile.credential_of),
            route: reconcile.credential_of,
            endpoint: &reconcile.endpoint,
            job: None,
            schedule: None,
            request_id: request,
        };
        let Ok((http, _)) = self.build(&target, HttpVerb::Get, &[]) else { return unreachable };
        match self.http.exchange(&http) {
            Ok(response) => match response.status {
                200..=299 => ReconcileFinding::Received { job: job_of(&response.body) },
                404 => ReconcileFinding::NotReceived,
                _ => ReconcileFinding::Unreachable { cause: AmbiguousCause::ServerError },
            },
            Err(failure) => ReconcileFinding::Unreachable { cause: ambiguity(failure) },
        }
    }

    /// The descriptor names a path only, so the credential goes to the account's own cloud endpoint
    /// and nowhere else.
    fn artifact(
        &self,
        artifact: &ArtifactRef,
        bearer: Redacted<String>,
    ) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
        let incompatible = || MutationFailure::definite(CloudFailure::ContractIncompatible);
        let endpoints = self.endpoints.endpoints(None).ok_or_else(incompatible)?;
        let url = format!("{}{}", endpoints.get(EndpointKey::Cloud).as_str(), artifact.content_path());
        let url = HttpUrl::parse(&url).map_err(|_| incompatible())?;
        let request = HttpRequest::new(HttpVerb::Get, url, self.timeout).bearer(bearer).map_err(|_| incompatible())?;
        match self.http.exchange(&request) {
            Ok(response) => match classify(CloudRoute::JobStatus, &response, artifact.id())? {
                CloudAnswer::Body(bytes) => Ok(bytes),
                CloudAnswer::Accepted { .. } => Err(incompatible()),
            },
            Err(TransportFailure::NotPermitted) => Err(incompatible()),
            Err(failure) => {
                Err(MutationFailure::Ambiguous { correlation_id: artifact.id().to_owned(), cause: ambiguity(failure) })
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
