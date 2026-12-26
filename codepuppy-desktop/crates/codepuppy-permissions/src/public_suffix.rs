//! Which hosts are one site: a domain somebody registered and every name below it.
//!
//! The rules are those of publicsuffix.org, which the crate `psl` carries, the private ones too: `github.io` is
//! shared by its users as `com.cn` is. V1 asks `tldts` the same (`siteForHost`), whose answers are the samples.

/// Longest label of a host name, in bytes.
const MAX_LABEL_BYTES: usize = 63;

/// The domain the owner of `host` registered, which `host` is or lies below. `None` for an address, for a name that
/// many owners share, and for one that stands alone (`localhost`). `host` is normalized.
pub(crate) fn registered_domain(host: &str) -> Option<&str> {
    // Any spelling of an address by number, also the short ones.
    let is_number = host.starts_with("0x") || host.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
    let is_label = |label: &str| label.len() <= MAX_LABEL_BYTES && !label.starts_with('-') && !label.ends_with('-');
    if is_number || host.contains(':') || !host.split('.').all(is_label) {
        return None;
    }
    // Under a wildcard rule every name below `host` belongs to somebody else, so `host` is shared as well.
    let below = format!("a.{host}");
    if psl::suffix_str(&below) == Some(below.as_str()) {
        return None;
    }
    psl::domain_str(host)
}

/// Whether `name` lies where names are registered, so that somebody else may own it and say where it leads. One
/// below no such ending (`app.test`, `mac.local`, `api.internal`, `nas`) is known to this computer or its network
/// alone. `name` is normalized.
pub fn is_public_name(name: &str) -> bool {
    psl::suffix(name.as_bytes()).is_some_and(|suffix| suffix.is_known())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_name_nobody_can_register_is_not_a_public_one() {
        for name in ["example.com", "www.a.co.uk", "alice.github.io", "example.com.cn", "xn--85x722f.xn--55qx5d.cn"] {
            assert!(is_public_name(name), "{name}");
        }
        for name in ["app.test", "mac.local", "api.internal", "app.localhost", "printer.lan", "nas", "db.corp"] {
            assert!(!is_public_name(name), "{name}");
        }
    }

    /// What V1 answers (`siteForHost` of `packages/ui-mac/src/main/network-egress-sites.ts` at e7ca59b0e8, with
    /// `tldts` 7.5.5): the site of a host, or nothing where the host stands for itself.
    #[test]
    fn a_host_belongs_to_the_site_v1_names() {
        for (host, domain) in [
            ("a.example.com", "example.com"),
            ("example.com", "example.com"),
            ("docs.python.org", "python.org"),
            ("www.a.co.uk", "a.co.uk"),
            ("co.uk", ""),
            ("example.com.cn", "example.com.cn"),
            ("www.example.com.cn", "example.com.cn"),
            ("com.cn", ""),
            ("cn", ""),
            ("xn--85x722f.com.cn", "xn--85x722f.com.cn"),
            ("www.xn--85x722f.xn--55qx5d.cn", "xn--85x722f.xn--55qx5d.cn"),
            ("xn--55qx5d.cn", ""),
            ("github.io", ""),
            ("alice.github.io", "alice.github.io"),
            ("www.alice.github.io", "alice.github.io"),
            ("api.github.com", "github.com"),
            ("raw.githubusercontent.com", "raw.githubusercontent.com"),
            ("githubusercontent.com", ""),
            ("sts.amazonaws.com", "amazonaws.com"),
            ("s3.amazonaws.com", ""),
            ("bucket.s3.amazonaws.com", "bucket.s3.amazonaws.com"),
            ("key.bucket.s3.amazonaws.com", "bucket.s3.amazonaws.com"),
            ("app.vercel.app", "app.vercel.app"),
            ("x.pages.dev", "x.pages.dev"),
            ("ck", ""),
            ("b.ck", ""),
            ("a.b.ck", "a.b.ck"),
            ("www.ck", "www.ck"),
            ("a.www.ck", "www.ck"),
            ("kobe.jp", ""),
            ("c.kobe.jp", ""),
            ("www.c.kobe.jp", "www.c.kobe.jp"),
            ("city.kobe.jp", "city.kobe.jp"),
            ("www.city.kobe.jp", "city.kobe.jp"),
            ("crm.dev", "crm.dev"),
            ("aa.crm.dev", ""),
            ("x.aa.crm.dev", ""),
            ("y.x.aa.crm.dev", "y.x.aa.crm.dev"),
            ("localhost", ""),
            ("app.localhost", "app.localhost"),
            ("printer.lan", "printer.lan"),
            ("nas", ""),
            ("a.internal.test", "internal.test"),
            ("8.8.8.8", ""),
            ("127.1", ""),
            ("2130706433", ""),
            ("0x7f000001", ""),
            ("0x7f.1", ""),
            ("8.8.8.8.example.com", "example.com"),
            ("my_host.example.com", "example.com"),
            ("_dns.example.com", "example.com"),
            ("-a.example.com", ""),
            ("a-.example.com", ""),
            ("r3---sn-a5.googlevideo.com", "googlevideo.com"),
        ] {
            assert_eq!(registered_domain(host).unwrap_or_default(), domain, "{host}");
        }
        let label = |length| "a".repeat(length);
        assert_eq!(registered_domain(&format!("{}.example.com", label(63))), Some("example.com"));
        assert_eq!(registered_domain(&format!("{}.example.com", label(64))), None);
    }
}
