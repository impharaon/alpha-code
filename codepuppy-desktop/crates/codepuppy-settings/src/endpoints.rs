//! Rules for the `endpoints` section: origins the user pinned by hand (manual-pin mode).
//!
//! Only an explicit user edit reaches this module; login discovery never backfills it. A patch
//! changes only the fields it carries: an absent field is kept, a blank field clears its pin and
//! a present field must be an `https` origin, or a plain `http` origin on a loopback host, with
//! an optional base path. That is the rule `codepuppy-account` routes pins by
//! (`EndpointUrl::parse_override`, from `strip` in `codepuppy-endpoints.ts`): a pin it would
//! ignore is refused here instead of being saved and shown while routing uses another tier.

use codepuppy_contracts::settings::EndpointOverridesV1;

/// Longest accepted endpoint, in bytes.
pub const MAX_ENDPOINT_BYTES: usize = 2048;

/// The first endpoint field that is not a usable origin, named by its document path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("endpoint override `{field}` is not an https origin or a loopback http origin")]
pub struct InvalidEndpoint {
    pub field: &'static str,
}

fn host_label_ok(label: &str) -> bool {
    !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn port_ok(port: &str) -> bool {
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|value| (1..=65_535).contains(&value))
}

/// `host[:port]` or `[ipv6][:port]`, without user information.
fn authority_ok(authority: &str) -> bool {
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((address, after)) = bracketed.split_once(']') else { return false };
        let address_ok =
            !address.is_empty() && address.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b':' || byte == b'.');
        return address_ok && (after.is_empty() || after.strip_prefix(':').is_some_and(port_ok));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    host.split('.').all(host_label_ok) && port.is_none_or(port_ok)
}

/// Hosts plain `http` is allowed for: exactly `localhost` (any case), `127.0.0.1` and `[::1]`.
fn loopback(authority: &str) -> bool {
    let host = if authority.starts_with('[') {
        authority.split_inclusive(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn path_ok(path: &str) -> bool {
    path.is_empty()
        || (path.starts_with('/')
            && !path.contains('\\')
            && path.split('/').skip(1).all(|segment| segment != "." && segment != ".."))
}

/// Normalises one pinned value: blank clears the pin (`None`); anything else must be an `https`
/// origin, or an `http` origin on a loopback host, with an optional base path and no
/// credentials, query or fragment.
pub fn normalize_endpoint(raw: &str, field: &'static str) -> Result<Option<String>, InvalidEndpoint> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let refuse = InvalidEndpoint { field };
    if text.len() > MAX_ENDPOINT_BYTES || text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(refuse);
    }
    let Some((scheme, rest)) = text.split_once("://") else { return Err(refuse) };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(refuse);
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(refuse);
    }
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    if !authority_ok(authority) || !path_ok(path) || (scheme == "http" && !loopback(authority)) {
        return Err(refuse);
    }
    let path = path.trim_end_matches('/');
    Ok(Some(format!("{scheme}://{authority}{path}")))
}

/// Applies a user patch to the pinned endpoints. `None` keeps a field, a blank value clears it.
pub fn apply_endpoint_patch(
    current: &EndpointOverridesV1,
    patch: &EndpointOverridesV1,
) -> Result<EndpointOverridesV1, InvalidEndpoint> {
    let merge = |kept: &Option<String>, edit: &Option<String>, field| match edit {
        None => Ok(kept.clone()),
        Some(raw) => normalize_endpoint(raw, field),
    };
    Ok(EndpointOverridesV1 {
        web: merge(&current.web, &patch.web, "endpoints.web")?,
        platform: merge(&current.platform, &patch.platform, "endpoints.platform")?,
        account: merge(&current.account, &patch.account, "endpoints.account")?,
        cloud: merge(&current.cloud, &patch.cloud, "endpoints.cloud")?,
        mcp: merge(&current.mcp, &patch.mcp, "endpoints.mcp")?,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_and_https_origins_with_an_optional_base_path() {
        let cases = [
            ("https://api.example.test", "https://api.example.test"),
            ("  http://127.0.0.1:4096  ", "http://127.0.0.1:4096"),
            ("HTTPS://Pinned.Test/", "https://Pinned.Test"),
            ("https://gateway.test/v1/", "https://gateway.test/v1"),
            ("http://[::1]:8080", "http://[::1]:8080"),
            ("http://localhost", "http://localhost"),
            ("HTTP://LocalHost:3000/api", "http://LocalHost:3000/api"),
        ];
        for (raw, expected) in cases {
            assert_eq!(normalize_endpoint(raw, "endpoints.web"), Ok(Some(expected.to_owned())), "{raw}");
        }
    }

    #[test]
    fn blank_values_clear_the_pin() {
        assert_eq!(normalize_endpoint("", "endpoints.web"), Ok(None));
        assert_eq!(normalize_endpoint(" \t ", "endpoints.web"), Ok(None));
    }

    #[test]
    fn refuses_other_schemes_credentials_whitespace_and_control_characters() {
        let long = format!("https://example.test/{}", "a".repeat(MAX_ENDPOINT_BYTES));
        let cases = [
            "ftp://example.test",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "example.test",
            "https://",
            "https://user:pw@example.test",
            "https://exa mple.test",
            "https://example.test/\u{7}",
            "https://example.test?x=1",
            "https://example.test/#frag",
            "https://example.test:0",
            "https://example.test:65536",
            "https://example.test:http",
            "https://example..test",
            "https://.example.test",
            "https://example.test/../admin",
            "https://example.test\\admin",
            "https://[]:80",
            // Plain http off loopback: the account router would ignore it and route elsewhere.
            "http://example.test",
            "http://example.test:80/v1",
            "http://192.168.1.10:4096",
            "http://127.0.0.2",
            "http://[::2]:8080",
            "http://localhost.example.test",
            "http://0.0.0.0:4096",
            long.as_str(),
        ];
        for raw in cases {
            assert_eq!(
                normalize_endpoint(raw, "endpoints.platform"),
                Err(InvalidEndpoint { field: "endpoints.platform" }),
                "{raw}"
            );
        }
    }

    #[test]
    fn a_patch_keeps_absent_fields_clears_blank_ones_and_names_the_bad_one() {
        let current = EndpointOverridesV1 {
            web: Some("https://web.test".into()),
            platform: Some("https://platform.test".into()),
            account: Some("https://account.test".into()),
            ..EndpointOverridesV1::default()
        };
        let patch = EndpointOverridesV1 {
            web: Some(" https://new-web.test/ ".into()),
            platform: Some(String::new()),
            ..EndpointOverridesV1::default()
        };
        let next = apply_endpoint_patch(&current, &patch).unwrap();
        assert_eq!(next.web.as_deref(), Some("https://new-web.test"));
        assert_eq!(next.platform, None);
        assert_eq!(next.account.as_deref(), Some("https://account.test"));
        let bad = EndpointOverridesV1 { mcp: Some("ws://mcp.test".into()), ..EndpointOverridesV1::default() };
        assert_eq!(apply_endpoint_patch(&current, &bad), Err(InvalidEndpoint { field: "endpoints.mcp" }));
    }
}
