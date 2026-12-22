use std::sync::Mutex;

use codepuppy_account::{CredentialTable, EndpointKey, EndpointUrl, base64url};
use codepuppy_contracts::primitives::Redacted;

use super::*;
use crate::network::test_server::{Reply, TestServer, closed_port};

/// Endpoints pointing every key at one loopback base; records the editions asked for.
struct Endpoints {
    base: String,
    asked: Mutex<Vec<Option<Edition>>>,
}

impl Endpoints {
    fn at(base: &str) -> Arc<Self> {
        Arc::new(Self { base: base.to_owned(), asked: Mutex::new(Vec::new()) })
    }
}

impl EndpointSource for Endpoints {
    fn endpoints(&self, edition: Option<Edition>) -> Option<EndpointSet> {
        self.asked.lock().unwrap().push(edition);
        let url = EndpointUrl::parse_override(&self.base).ok()?;
        Some(EndpointSet {
            web: url.clone(),
            platform: url.clone(),
            account: url.clone(),
            cloud: url.clone(),
            mcp: url,
        })
    }
}

struct NoEndpoints;

impl EndpointSource for NoEndpoints {
    fn endpoints(&self, _edition: Option<Edition>) -> Option<EndpointSet> {
        None
    }
}

#[derive(Default)]
struct RecordingBrowser {
    opened: Mutex<Vec<String>>,
    fail: bool,
}

impl BrowserOpener for RecordingBrowser {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
        if self.fail {
            return Err(BrowserError::LaunchFailed);
        }
        self.opened.lock().unwrap().push(url.as_str().to_owned());
        Ok(())
    }
}

fn client() -> SignInClient {
    SignInClient {
        client_id: String::from("codepuppy"),
        redirect_uri: String::from("codepuppy://auth/callback"),
        scope: String::from("openid profile platform"),
    }
}

fn gateway(base: &str, browser: Arc<RecordingBrowser>) -> PlatformAccountGateway {
    PlatformAccountGateway::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        browser,
        Endpoints::at(base),
        client(),
    )
    .with_timeout(Duration::from_secs(5))
}

/// An unsigned platform access JWT whose claims the domain decoder accepts.
fn jwt(sub: &str, purpose: &str, exp: i64) -> String {
    let payload = json!({
        "schema_version": 1, "sub": sub, "scope": [purpose], "iat": 1_000, "exp": exp,
        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
        "purpose": purpose, "edition": "intl",
    });
    format!("{}.{}.sig", base64url(b"{\"alg\":\"EdDSA\"}"), base64url(payload.to_string().as_bytes()))
}

fn bundle(sub: &str) -> Value {
    let mut tokens = Map::new();
    for (index, scope) in PlatformPurposeScope::ROUTE_BUNDLE.iter().enumerate() {
        tokens.insert(
            scope.wire().to_owned(),
            Value::String(jwt(sub, scope.wire(), 5_000 + i64::try_from(index).unwrap())),
        );
    }
    Value::Object(tokens)
}

fn token_body(sub: &str) -> Value {
    json!({
        "platform_access_tokens": bundle(sub),
        "archive_access_token": "archive-opaque",
        "refresh_token": "refresh-secret",
        "email": "a@example.com",
        "endpoints": {
            "schema_version": 1, "web": "https://web.example", "platform": "https://platform.example",
            "account": "https://account.example", "cloud": "https://cloud.example",
        },
    })
}

fn leak(value: Value) -> &'static str {
    Box::leak(value.to_string().into_boxed_str())
}

#[test]
fn the_authorize_page_carries_the_pkce_challenge_and_state() {
    let browser = Arc::new(RecordingBrowser::default());
    let endpoints = Endpoints::at("http://127.0.0.1:4321");
    let gateway = PlatformAccountGateway::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        browser.clone(),
        endpoints.clone(),
        client(),
    );
    gateway.open_authorize(Edition::Cn, "state-1", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM").unwrap();
    assert_eq!(
        browser.opened.lock().unwrap().as_slice(),
        ["http://127.0.0.1:4321/auth/authorize?response_type=code&client_id=codepuppy\
          &redirect_uri=codepuppy%3A%2F%2Fauth%2Fcallback&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM\
          &code_challenge_method=S256&state=state-1&scope=openid%20profile%20platform"]
    );
    assert_eq!(endpoints.asked.lock().unwrap().as_slice(), [Some(Edition::Cn)], "the sign-in's edition is resolved");

    let failing = PlatformAccountGateway::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        Arc::new(RecordingBrowser { fail: true, ..RecordingBrowser::default() }),
        Endpoints::at("http://127.0.0.1:4321"),
        client(),
    );
    assert_eq!(failing.open_authorize(Edition::Intl, "s", "c"), Err(GatewayError::BrowserFailed));
    let unresolved = PlatformAccountGateway::new(
        Arc::new(crate::network::SystemHttpClient::default()),
        Arc::new(RecordingBrowser::default()),
        Arc::new(NoEndpoints),
        client(),
    );
    assert_eq!(unresolved.open_authorize(Edition::Intl, "s", "c"), Err(GatewayError::Unavailable));
}

fn exchange() -> PkceExchange {
    PkceExchange {
        expected_epoch: codepuppy_contracts::entities::AccountEpoch::new(1),
        code: Redacted::new(String::from("code-secret")),
        code_verifier: Redacted::new(String::from("verifier-secret")),
    }
}

#[test]
fn a_code_exchange_over_a_real_socket_yields_the_grant_the_domain_accepts() {
    let server = TestServer::start(vec![Reply::json(200, leak(token_body("acct_1")))]);
    let grant = gateway(&server.base(), Arc::new(RecordingBrowser::default())).exchange(&exchange()).unwrap();

    let received = server.next_request();
    assert_eq!(received.request_line(), "POST /auth/token HTTP/1.1");
    let body: Value = serde_json::from_slice(&received.body).unwrap();
    assert_eq!(
        body,
        json!({
            "grant_type": "authorization_code", "client_id": "codepuppy", "code": "code-secret",
            "code_verifier": "verifier-secret", "redirect_uri": "codepuppy://auth/callback",
        })
    );
    assert_eq!(received.header("authorization"), None, "the exchange carries no bearer");

    assert_eq!(grant.identity.account_id.as_str(), "acct_1");
    assert_eq!(grant.identity.masked_phone_or_email, "a@example.com");
    assert_eq!(grant.edition, Some(Edition::Intl));
    assert_eq!(grant.credentials.platform.len(), PlatformPurposeScope::ROUTE_BUNDLE.len());
    let model = &grant.credentials.platform[&PlatformPurposeScope::ModelInvoke];
    assert_eq!(model.expires_at, UtcTimestamp::from_epoch_millis(5_000_000));
    let archive = grant.credentials.archive.as_ref().unwrap();
    assert_eq!(archive.access_token.expose_secret(), "archive-opaque");
    assert_eq!(archive.expires_at, UtcTimestamp::from_epoch_millis(5_000_000), "the bundle's earliest expiry");
    assert_eq!(grant.credentials.refresh_token.expose_secret(), "refresh-secret");
    assert_eq!(grant.discovery.as_ref().unwrap().get(EndpointKey::Cloud).unwrap().as_str(), "https://cloud.example");
    assert!(CredentialTable::from_issued(grant.credentials).is_ok(), "the account domain accepts the bundle");
}

#[test]
fn refusals_server_errors_and_lost_connections_are_classified() {
    let server =
        TestServer::start(vec![Reply::json(400, r#"{"error":"invalid_grant"}"#), Reply::json(503, "{}"), Reply::Hang]);
    let gateway =
        gateway(&server.base(), Arc::new(RecordingBrowser::default())).with_timeout(Duration::from_millis(400));
    assert_eq!(gateway.exchange(&exchange()), Err(GatewayError::Refused));
    assert_eq!(gateway.exchange(&exchange()), Err(GatewayError::Unreachable));
    assert_eq!(gateway.exchange(&exchange()), Err(GatewayError::Unreachable), "a timeout");
    let closed = self::gateway(&format!("http://127.0.0.1:{}", closed_port()), Arc::new(RecordingBrowser::default()));
    assert_eq!(closed.exchange(&exchange()), Err(GatewayError::Unreachable));
}

#[test]
fn a_token_response_breaking_its_contract_is_refused_whole() {
    let mut cases = Vec::new();
    let mut missing = token_body("acct_1");
    missing["platform_access_tokens"].as_object_mut().unwrap().remove("cloud.read");
    cases.push(("a missing purpose", missing));
    let mut swapped = token_body("acct_1");
    swapped["platform_access_tokens"]["cloud.read"] = Value::String(jwt("acct_1", "model.invoke", 9_000));
    cases.push(("a token filed under another purpose", swapped));
    let mut extra = token_body("acct_1");
    extra["platform_access_tokens"]["account.keys.manage"] = Value::String(jwt("acct_1", "account.keys.manage", 9_000));
    cases.push(("a purpose outside the bundle", extra));
    let mut mixed = token_body("acct_1");
    mixed["platform_access_tokens"]["cloud.read"] = Value::String(jwt("acct_2", "cloud.read", 9_000));
    cases.push(("two subjects", mixed));
    let mut no_refresh = token_body("acct_1");
    no_refresh.as_object_mut().unwrap().remove("refresh_token");
    cases.push(("no refresh token", no_refresh));
    let mut bad_discovery = token_body("acct_1");
    bad_discovery["endpoints"]["schema_version"] = json!(2);
    cases.push(("an unknown discovery version", bad_discovery));
    let mut empty_archive = token_body("acct_1");
    empty_archive["archive_access_token"] = json!(42);
    cases.push(("a non-string archive token", empty_archive));
    let mut not_jwt = token_body("acct_1");
    not_jwt["platform_access_tokens"]["cloud.read"] = Value::String(String::from("opaque"));
    cases.push(("a token that is not a JWT", not_jwt));
    for (name, body) in cases {
        assert!(decode_token_response(body.to_string().as_bytes()).is_none(), "{name}");
    }
    assert!(decode_token_response(b"not json").is_none());

    let mut phone_only = token_body("acct_1");
    phone_only.as_object_mut().unwrap().remove("email");
    phone_only["phone_masked"] = json!("138****1234");
    phone_only.as_object_mut().unwrap().remove("endpoints");
    let grant = decode_token_response(phone_only.to_string().as_bytes()).unwrap();
    assert_eq!(grant.identity.display_name, "138****1234");
    assert!(grant.discovery.is_none());
}
