//! The account domain's browser sign-in gateway (PKCE, ADR-017) over the web endpoint.
//!
//! `open_authorize` opens `<web>/auth/authorize` with the S256 challenge and state; `exchange`
//! posts the code and verifier to `<web>/auth/token` and decodes the token response
//! (`codepuppy-auth.ts` `decodeTokenResponse` in the desktop baseline): the platform bundle of
//! purpose-bound access JWTs, the optional archive credential, the refresh token, the contact
//! shown for the account and the optional endpoint discovery. A malformed answer is refused as a
//! whole; nothing of it reaches the account domain.
//!
//! `refresh` spends the refresh credential on the same endpoint. Only an answer that names it dead
//! (`400`, `401`) is definite; whatever may have reached the issuer without a usable answer stays
//! ambiguous, so the account keeps what it has. `wallet_session` trades the refresh credential for
//! the website's own session cookie (`POST <web>/api/auth/desktop-session`).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_account::{
    AccessToken, AccountGateway, AccountIdentity, DiscoveredEndpoints, Edition, EndpointSet, GatewayError,
    IssuedCredentials, PkceExchange, PlatformPurposeScope, RefreshFailure, RenewalOutcome, SignInGrant, TokenClaimsV1,
    WalletSession,
};
use codepuppy_contracts::entities::AccountId;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, UtcTimestamp};
use serde_json::{Map, Value, json};

use crate::crypto::decode_base64url;
use crate::network::browser::{BrowserError, BrowserOpener};
use crate::network::http::{HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, HttpVerb, TransportFailure};
use crate::network::{ambiguity, percent_encode};
use crate::release_manifest::parse_rfc3339;

/// Path of the authorize page below the web endpoint.
const AUTHORIZE_PATH: &str = "/auth/authorize";
/// Path of the code exchange and of the renewal below the web endpoint.
const TOKEN_PATH: &str = "/auth/token";
/// Path of the website session exchange below the web endpoint.
const WEB_SESSION_PATH: &str = "/api/auth/desktop-session";
/// Path of the wallet page below the web endpoint.
const WALLET_PATH: &str = "/wallet";
/// The cookie the website keeps its session in.
const WEB_SESSION_COOKIE: &str = "alpha_session";
/// Correlation id of a renewal whose outcome is not known. The issuer has no lookup by it; the
/// account keeps its credentials and a later renewal asks again.
const RENEWAL_CORRELATION: &str = "account-renewal";
/// Default deadline of the code exchange.
pub const DEFAULT_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// The endpoints in force now. The composition root resolves them through the account domain
/// (`AccountService::resolve_endpoints`); the adapters never resolve endpoints themselves.
pub trait EndpointSource: Send + Sync {
    /// `edition` is the edition of a sign-in being started; `None` asks for the account's own.
    fn endpoints(&self, edition: Option<Edition>) -> Option<EndpointSet>;
}

/// The desktop's registration at the issuer, supplied by the composition root (the redirect is
/// the deep link the application registered).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInClient {
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: String,
}

/// The network half of the browser sign-in.
#[derive(Clone)]
pub struct PlatformAccountGateway {
    http: Arc<dyn HttpExchangePort>,
    browser: Arc<dyn BrowserOpener>,
    endpoints: Arc<dyn EndpointSource>,
    client: SignInClient,
    timeout: Duration,
}

impl fmt::Debug for PlatformAccountGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformAccountGateway").field("client", &self.client).finish_non_exhaustive()
    }
}

impl PlatformAccountGateway {
    pub fn new(
        http: Arc<dyn HttpExchangePort>,
        browser: Arc<dyn BrowserOpener>,
        endpoints: Arc<dyn EndpointSource>,
        client: SignInClient,
    ) -> Self {
        Self { http, browser, endpoints, client, timeout: DEFAULT_EXCHANGE_TIMEOUT }
    }

    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn web(&self, edition: Option<Edition>) -> Result<String, GatewayError> {
        let endpoints = self.endpoints.endpoints(edition).ok_or(GatewayError::Unavailable)?;
        Ok(endpoints.web.as_str().to_owned())
    }

    /// The authorize page of the pending sign-in.
    pub fn authorize_url(
        &self,
        edition: Edition,
        state_nonce: &str,
        code_challenge: &str,
    ) -> Result<HttpUrl, GatewayError> {
        // Each pair is written as `name=` and its percent-encoded value.
        let query = [
            ("response_type=", "code"),
            ("client_id=", self.client.client_id.as_str()),
            ("redirect_uri=", self.client.redirect_uri.as_str()),
            ("code_challenge=", code_challenge),
            ("code_challenge_method=", "S256"),
            ("state=", state_nonce),
            ("scope=", self.client.scope.as_str()),
        ]
        .iter()
        .map(|(name, value)| format!("{name}{}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
        let text = format!("{}{AUTHORIZE_PATH}?{query}", self.web(Some(edition))?);
        HttpUrl::parse(&text).map_err(|_| GatewayError::Unavailable)
    }

    /// Shows the wallet page of the signed-in account's website in the user's browser. The website
    /// asks for a sign-in of its own there: a session is never put into a URL.
    pub fn open_wallet_page(&self) -> Result<(), GatewayError> {
        let url = format!("{}{WALLET_PATH}", self.web(None)?);
        self.show(&HttpUrl::parse(&url).map_err(|_| GatewayError::Unavailable)?)
    }

    fn show(&self, url: &HttpUrl) -> Result<(), GatewayError> {
        self.browser.open(url).map_err(|error| match error {
            BrowserError::RefusedUrl | BrowserError::Unavailable | BrowserError::LaunchFailed => {
                GatewayError::BrowserFailed
            }
        })
    }

    /// Posts `body` to `path` of the website once, without a bearer token. `Err` means nothing was
    /// sent; the inner failure may have reached the server.
    fn post(&self, path: &str, body: &Value) -> Result<Result<HttpResponse, TransportFailure>, GatewayError> {
        let url = HttpUrl::parse(&format!("{}{path}", self.web(None)?)).map_err(|_| GatewayError::Unavailable)?;
        let request = HttpRequest::new(HttpVerb::Post, url, self.timeout)
            .header("Content-Type", "application/json")
            .and_then(|request| request.header("Accept", "application/json"))
            .map_err(|_| GatewayError::Unavailable)?
            .body(serde_json::to_vec(body).map_err(|_| GatewayError::Unavailable)?);
        match self.http.exchange(&request) {
            Err(TransportFailure::NotPermitted) => Err(GatewayError::Unavailable),
            answer => Ok(answer),
        }
    }
}

impl AccountGateway for PlatformAccountGateway {
    fn open_authorize(&self, edition: Edition, state_nonce: &str, code_challenge: &str) -> Result<(), GatewayError> {
        self.show(&self.authorize_url(edition, state_nonce, code_challenge)?)
    }

    fn exchange(&self, exchange: &PkceExchange) -> Result<SignInGrant, GatewayError> {
        let body = json!({
            "grant_type": "authorization_code",
            "client_id": self.client.client_id,
            "code": exchange.code.expose_secret(),
            "code_verifier": exchange.code_verifier.expose_secret(),
            "redirect_uri": self.client.redirect_uri,
        });
        let response = self.post(TOKEN_PATH, &body)?.map_err(|_| GatewayError::Unreachable)?;
        match response.status {
            200..=299 => decode_token_response(&response.body).ok_or(GatewayError::Refused),
            400..=499 => Err(GatewayError::Refused),
            _ => Err(GatewayError::Unreachable),
        }
    }

    fn refresh(&self, refresh_token: &Redacted<String>) -> Result<RenewalOutcome, GatewayError> {
        let body = json!({
            "grant_type": "refresh_token",
            "client_id": self.client.client_id,
            "refresh_token": refresh_token.expose_secret(),
        });
        let unconfirmed =
            |cause| MutationFailure::Ambiguous { correlation_id: String::from(RENEWAL_CORRELATION), cause };
        let failure = match self.post(TOKEN_PATH, &body)? {
            Ok(response) => match response.status {
                200..=299 => match decode_tokens(&response.body, Some(refresh_token)) {
                    Some(SignInGrant { credentials, discovery, .. }) => {
                        return Ok(RenewalOutcome::Renewed { credentials, discovery });
                    }
                    None => MutationFailure::definite(RefreshFailure::UnusableResponse),
                },
                400 | 401 => MutationFailure::definite(RefreshFailure::InvalidGrant),
                _ => unconfirmed(AmbiguousCause::ServerError),
            },
            Err(failure) => unconfirmed(ambiguity(failure)),
        };
        Ok(RenewalOutcome::Failed(failure))
    }

    fn wallet_session(&self, refresh_token: &Redacted<String>) -> Result<WalletSession, GatewayError> {
        let body = json!({ "refresh_token": refresh_token.expose_secret() });
        let response = self.post(WEB_SESSION_PATH, &body)?.map_err(|_| GatewayError::Unreachable)?;
        match response.status {
            200..=299 => decode_web_session(&response).ok_or(GatewayError::Unreachable),
            // Only this one is about the sign-in; any other answer is a website that does not work now.
            401 => Err(GatewayError::Refused),
            _ => Err(GatewayError::Unreachable),
        }
    }
}

/// The session cookie of a website session answer with the time it ends; `None` when either is
/// missing.
fn decode_web_session(response: &HttpResponse) -> Option<WalletSession> {
    let body: Value = serde_json::from_slice(&response.body).ok()?;
    let expires_at = match body.get("expiresAt")? {
        Value::Number(millis) => UtcTimestamp::from_epoch_millis(millis.as_i64()?),
        Value::String(text) => parse_rfc3339(text)?,
        _ => return None,
    };
    let cookies = response.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"));
    let ticket =
        cookies.filter_map(|(_, cookie)| cookie.split(';').next()?.split_once('=')).find_map(|(name, value)| {
            (name.trim() == WEB_SESSION_COOKIE).then(|| value.trim()).filter(|value| !value.is_empty())
        })?;
    Some(WalletSession { ticket: Redacted::new(ticket.to_owned()), expires_at })
}

/// The decoded claims of a platform access JWT; its signature is the platform's to check.
pub(super) fn jwt_claims(token: &str) -> Option<TokenClaimsV1> {
    let mut segments = token.split('.');
    let (_, payload, _, extra) = (segments.next()?, segments.next()?, segments.next()?, segments.next());
    if extra.is_some() {
        return None;
    }
    TokenClaimsV1::decode_platform_access(&decode_base64url(payload)?).ok()
}

fn optional_text<'a>(object: &'a Map<String, Value>, name: &str) -> Option<Option<&'a str>> {
    match object.get(name) {
        None => Some(None),
        Some(Value::String(text)) => Some(Some(text.as_str())),
        Some(_) => None,
    }
}

fn decode_discovery(value: &Value) -> Option<DiscoveredEndpoints> {
    let object = value.as_object()?;
    const KEYS: [&str; 6] = ["schema_version", "web", "platform", "account", "cloud", "mcp"];
    if object.get("schema_version")?.as_u64()? != 1 || object.keys().any(|key| !KEYS.contains(&key.as_str())) {
        return None;
    }
    let text = |name: &str| object.get(name).and_then(Value::as_str);
    let mcp = optional_text(object, "mcp")?;
    DiscoveredEndpoints::new(text("web")?, text("platform")?, text("account")?, text("cloud")?, mcp).ok()
}

/// Decodes the token response of a sign-in; `None` when any part breaks its contract.
pub fn decode_token_response(body: &[u8]) -> Option<SignInGrant> {
    decode_tokens(body, None)
}

/// Decodes a successful token response. The issuer may leave the refresh credential out of a
/// renewal's answer; the one that was `spent` stays in force then.
fn decode_tokens(body: &[u8], spent: Option<&Redacted<String>>) -> Option<SignInGrant> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let object = value.as_object()?;
    let bundle = object.get("platform_access_tokens")?.as_object()?;
    let mut platform = BTreeMap::new();
    let mut subject: Option<AccountId> = None;
    let mut edition = None;
    let (mut issued_at, mut earliest): (Option<UtcTimestamp>, Option<UtcTimestamp>) = (None, None);
    for (purpose, token) in bundle {
        let scope = PlatformPurposeScope::parse_wire(purpose)
            .filter(|scope| PlatformPurposeScope::ROUTE_BUNDLE.contains(scope))?;
        let token = token.as_str().filter(|token| !token.is_empty())?;
        let claims = jwt_claims(token)?;
        claims.require_purpose(scope).ok()?;
        if subject.as_ref().is_some_and(|known| *known != claims.sub) {
            return None;
        }
        subject = Some(claims.sub.clone());
        edition = edition.or(claims.edition);
        // The last of them counts, so that none is taken to last longer than it does.
        issued_at = issued_at.max(Some(claims.iat_ms));
        earliest = Some(earliest.map_or(claims.exp_ms, |at: UtcTimestamp| at.min(claims.exp_ms)));
        platform.insert(scope, AccessToken::new(Redacted::new(token.to_owned()), claims.exp_ms).ok()?);
    }
    if PlatformPurposeScope::ROUTE_BUNDLE.iter().any(|scope| !platform.contains_key(scope)) {
        return None;
    }
    let account_id = subject?;
    // The archive credential is opaque; it lives as long as the bundle it was issued with.
    let archive = match optional_text(object, "archive_access_token")? {
        None => None,
        Some(token) => Some(AccessToken::new(Redacted::new(token.to_owned()), earliest?).ok()?),
    };
    let refresh_token = match optional_text(object, "refresh_token")? {
        Some("") => return None,
        Some(token) => Redacted::new(token.to_owned()),
        None => spent?.clone(),
    };
    let email = optional_text(object, "email")?.filter(|text| !text.is_empty());
    let phone = object.get("phone_masked").and_then(Value::as_str).filter(|text| !text.is_empty());
    let contact = email.or(phone).map(str::to_owned);
    let identity = AccountIdentity {
        display_name: contact.clone().unwrap_or_else(|| account_id.as_str().to_owned()),
        masked_phone_or_email: contact.unwrap_or_default(),
        account_id,
    };
    let discovery = match object.get("endpoints") {
        None => None,
        Some(value) => Some(decode_discovery(value)?),
    };
    Some(SignInGrant {
        identity,
        edition,
        credentials: IssuedCredentials { issued_at: issued_at?, platform, archive, refresh_token },
        discovery,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
