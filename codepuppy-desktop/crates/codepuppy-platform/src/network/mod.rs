//! External networking: one HTTP exchange ([`http`]), the browser launcher ([`browser`]), and the
//! domain gateways built on them: the account domain's browser sign-in ([`account`]) and the
//! cloud domain's direct HTTP transport ([`cloud`]) with its file uploads ([`upload`]), and
//! the platform's lists of models ([`catalog`]). [`probe`] asks a model service whether it answers, and
//! [`pictures`] loads what an answer shows of the web. URLs and paths are this layer's; the domains name routes
//! and editions only. [`user_proxy`] is the proxy the user has set up.

pub mod account;
pub mod browser;
pub mod catalog;
pub mod cloud;
pub mod files;
pub mod http;
pub mod pictures;
pub mod probe;
mod proxy_script;
#[cfg(test)]
pub(crate) mod test_server;
pub mod upload;
pub mod upload_shelf;
pub mod user_proxy;

use codepuppy_contracts::primitives::AmbiguousCause;

pub use account::{
    DEFAULT_EXCHANGE_TIMEOUT, EndpointSource, PlatformAccountGateway, SignInClient, decode_token_response,
};
pub use browser::{BrowserError, BrowserOpener, SystemBrowserOpener, check_browser_url};
pub use catalog::{CatalogFetchError, DEFAULT_CATALOG_TIMEOUT, PlatformModelCatalog};
pub use cloud::{
    CloudCredentialPort, CloudEndpoint, CloudPath, CloudRouteTable, DEFAULT_CLOUD_TIMEOUT, PlatformCloudTransport,
    ReconcileEndpoint, RouteError,
};
pub use files::{CurlFileFetcher, FileFetch, FileFetchFailure, FileFetchPort};
pub use http::{
    CurlHttpsClient, DEFAULT_RESPONSE_CAP, HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, HttpVerb,
    LoopbackHttpClient, RequestError, SystemHttpClient, TransportFailure,
};
pub use pictures::{PictureFilePort, WebPictures, picture_name};
pub use probe::{ModelApi, ProbeFailure, ProbeTarget, ServiceProbe};
pub use upload::UploadSourcePort;
pub use upload_shelf::{HeldUploads, UnderWay, UploadShelf};
pub use user_proxy::{ProxyUnread, UserProxy, user_proxy};

/// Why the outcome of a request that may have reached the server is not known.
pub(crate) const fn ambiguity(failure: TransportFailure) -> AmbiguousCause {
    match failure {
        TransportFailure::Timeout => AmbiguousCause::Timeout,
        TransportFailure::ResponseTooLarge => AmbiguousCause::ServerError,
        TransportFailure::Unreachable
        | TransportFailure::ConnectionLost
        | TransportFailure::TlsOrProtocol
        | TransportFailure::NotPermitted => AmbiguousCause::Transport,
    }
}

/// Percent-encodes everything outside RFC 3986's unreserved set, for a query value or a path
/// segment.
pub(crate) fn percent_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

/// The `file:` address of the absolute `path`; `None` for one no address can name.
pub fn file_address(path: &std::path::Path) -> Option<String> {
    let path = path.is_absolute().then(|| path.to_str())??;
    let parts: Vec<_> = path.split('/').map(percent_encode).collect();
    Some(format!("file://{}", parts.join("/")))
}

/// What [`percent_encode`] was given; `None` for a text it never returns.
pub(crate) fn percent_decode(text: &str) -> Option<String> {
    String::from_utf8(percent_decoded(text)?).ok()
}

/// The bytes that `text` writes out with `%`; `None` where one is broken off.
fn percent_decoded(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [byte, after @ ..] = rest {
        rest = after;
        if *byte != b'%' {
            out.push(*byte);
            continue;
        }
        let [high, low, after @ ..] = rest else { return None };
        let digit = |byte: u8| char::from(byte).to_digit(16);
        out.push(u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()?);
        rest = after;
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_keeps_only_unreserved_characters() {
        assert_eq!(percent_encode("abc-_.~09"), "abc-_.~09");
        assert_eq!(percent_encode("codepuppy://auth/callback"), "codepuppy%3A%2F%2Fauth%2Fcallback");
        assert_eq!(percent_encode("openid profile"), "openid%20profile");
        assert_eq!(percent_encode("ü&="), "%C3%BC%26%3D");
    }
}
