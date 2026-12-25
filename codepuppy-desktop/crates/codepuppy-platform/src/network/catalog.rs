//! The platform's model catalog: `GET <platform>/v1/models`, answered as `ModelCatalogV4`
//! (`packages/ui-mac/src/main/codepuppy-platform-models.ts`). The bytes are the models domain's to
//! decode; nothing of them is read here.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_contracts::primitives::Redacted;

use crate::network::account::EndpointSource;
use crate::network::http::{HttpExchangePort, HttpRequest, HttpUrl, HttpVerb, TransportFailure};

/// Path of the catalog below the platform endpoint.
const MODELS_PATH: &str = "/v1/models";
/// Default deadline of one catalog request.
pub const DEFAULT_CATALOG_TIMEOUT: Duration = Duration::from_secs(8);

/// Why no catalog arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogFetchError {
    #[error("the platform refused the credential")]
    Unauthorized,
    #[error("the platform was not reached")]
    Unreachable,
    #[error("the platform did not answer with a catalog")]
    Unavailable,
}

/// Reads the platform's model catalog.
pub struct PlatformModelCatalog {
    http: Arc<dyn HttpExchangePort>,
    endpoints: Arc<dyn EndpointSource>,
    timeout: Duration,
}

impl fmt::Debug for PlatformModelCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformModelCatalog").finish_non_exhaustive()
    }
}

impl PlatformModelCatalog {
    pub fn new(http: Arc<dyn HttpExchangePort>, endpoints: Arc<dyn EndpointSource>) -> Self {
        Self { http, endpoints, timeout: DEFAULT_CATALOG_TIMEOUT }
    }

    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The catalog as the platform sends it to the holder of `bearer`. A read that ran out of time
    /// is made once more.
    pub fn fetch(&self, bearer: Redacted<String>) -> Result<Vec<u8>, CatalogFetchError> {
        let unavailable = CatalogFetchError::Unavailable;
        let endpoints = self.endpoints.endpoints(None).ok_or(unavailable)?;
        let url = HttpUrl::parse(&format!("{}{MODELS_PATH}", endpoints.platform.as_str())).map_err(|_| unavailable)?;
        let request = HttpRequest::new(HttpVerb::Get, url, self.timeout)
            .header("Accept", "application/json")
            .and_then(|request| request.bearer(bearer))
            .map_err(|_| unavailable)?;
        let answer = match self.http.exchange(&request) {
            Err(TransportFailure::Timeout) => self.http.exchange(&request),
            answer => answer,
        };
        let response = answer.map_err(|_| CatalogFetchError::Unreachable)?;
        match response.status {
            200 => Ok(response.body),
            401 => Err(CatalogFetchError::Unauthorized),
            _ => Err(unavailable),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_account::{Edition, EndpointSet, EndpointUrl};

    use super::*;
    use crate::network::SystemHttpClient;
    use crate::network::test_server::{Reply, TestServer};

    struct Endpoints(String);

    impl EndpointSource for Endpoints {
        fn endpoints(&self, _edition: Option<Edition>) -> Option<EndpointSet> {
            let elsewhere = EndpointUrl::parse_override("http://127.0.0.1:1").ok()?;
            let platform = EndpointUrl::parse_override(&self.0).ok()?;
            Some(EndpointSet {
                web: elsewhere.clone(),
                platform,
                account: elsewhere.clone(),
                cloud: elsewhere.clone(),
                mcp: elsewhere,
            })
        }
    }

    #[test]
    fn the_catalog_is_read_from_the_platform_and_a_timeout_is_tried_once_more() {
        let server = TestServer::start(vec![
            Reply::json(200, r#"{"schemaVersion":4}"#),
            Reply::Hang,
            Reply::json(200, "{}"),
            Reply::json(401, "{}"),
            Reply::json(503, "{}"),
            Reply::Hang,
            Reply::Hang,
        ]);
        let endpoints = Arc::new(Endpoints(server.base()));
        let catalog = PlatformModelCatalog::new(Arc::new(SystemHttpClient::default()), endpoints)
            .with_timeout(Duration::from_millis(300));
        let fetch = || catalog.fetch(Redacted::new(String::from("tok-model")));
        assert_eq!(fetch().unwrap(), br#"{"schemaVersion":4}"#);
        let received = server.next_request();
        assert_eq!(received.request_line(), "GET /v1/models HTTP/1.1");
        assert_eq!(received.header("authorization").as_deref(), Some("Bearer tok-model"));
        assert_eq!(fetch().unwrap(), b"{}", "the second try answered");
        assert_eq!(fetch(), Err(CatalogFetchError::Unauthorized));
        assert_eq!(fetch(), Err(CatalogFetchError::Unavailable));
        assert_eq!(fetch(), Err(CatalogFetchError::Unreachable), "twice, not forever");
    }
}
