#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{AccountEpoch, McpAppViewId};
use codepuppy_contracts::primitives::Redacted;

use super::super::{McpAppBinding, OffscreenCaptureSpec, SurfaceSpec, WebOrigin, policy_for};
use super::*;

const PREVIEW: &str = "codepuppy-artifact-preview://document/00ff";

fn policy(spec: &SurfaceSpec) -> SurfacePolicy {
    let wallet = WebOrigin::parse("https://wallet.example.com").unwrap();
    policy_for(spec, AccountEpoch::new(1), WebSurfaceHandle(1), Some(&wallet)).unwrap()
}

fn app() -> SurfaceSpec {
    SurfaceSpec::McpAppSandbox(McpAppBinding {
        view: McpAppViewId::new("view-1").unwrap(),
        origin_id: "a1".to_owned(),
        proxy_port: 47011,
        proxy_token: Redacted::new("0123456789abcdef".repeat(4)),
        connect_origins: Vec::new(),
        resource_origins: Vec::new(),
        document: Arc::from(*b"<p>app"),
        proxy: None,
    })
}

#[test]
fn a_wallet_stays_at_its_origin_and_other_websites_open_in_the_browser() {
    let policy = policy(&SurfaceSpec::WalletSession);
    let judged = |url: &str, place| judge(&policy, "https://wallet.example.com/wallet", url, place);
    for (url, page, window) in [
        ("https://wallet.example.com/checkout?plan=pro", Verdict::Allow, Verdict::LoadHere),
        ("https://WALLET.example.com/", Verdict::Allow, Verdict::LoadHere),
        ("https://pay.example.org/order", Verdict::Leave, Verdict::Leave),
        ("https://wallet.example.com:8443/", Verdict::Leave, Verdict::Leave),
        ("http://wallet.example.com/", Verdict::Leave, Verdict::Leave),
        ("https://wallet.example.com.evil.example/", Verdict::Leave, Verdict::Leave),
        ("file:///etc/passwd", Verdict::Refuse, Verdict::Refuse),
        ("weixin://pay", Verdict::Refuse, Verdict::Refuse),
        ("javascript:alert(1)", Verdict::Refuse, Verdict::Refuse),
        ("about:blank", Verdict::Refuse, Verdict::Refuse),
    ] {
        assert_eq!((judged(url, Place::Page), judged(url, Place::NewWindow)), (page, window), "{url}");
    }
    // A payment page the wallet frames is the wallet's own business.
    assert_eq!(judged("https://pay.example.org/frame", Place::Frame), Verdict::Allow);
}

#[test]
fn a_preview_and_a_capture_are_the_one_document_they_were_opened_with() {
    let bounds =
        OffscreenCaptureSpec { css_width: 1, css_height: 1, device_scale_factor_percent: 100, timeout_ms: 1_000 };
    for spec in [SurfaceSpec::HtmlPreviewSandbox, SurfaceSpec::OffscreenHtmlCapture(bounds)] {
        let policy = policy(&spec);
        let judged = |url: &str, place| judge(&policy, PREVIEW, url, place);
        assert_eq!(judged(PREVIEW, Place::Page), Verdict::Allow);
        assert_eq!(judged(&format!("{PREVIEW}#chapter-2"), Place::Page), Verdict::Allow, "within the document");
        for (url, place) in [
            ("codepuppy-artifact-preview://document/00fe", Place::Page),
            ("https://example.com/", Place::Page),
            ("http://127.0.0.1:1/", Place::Page),
            (PREVIEW, Place::Frame),
            (PREVIEW, Place::NewWindow),
            ("https://example.com/", Place::NewWindow),
        ] {
            assert_eq!(judged(url, place), Verdict::Refuse, "{url} {place:?}");
        }
    }
}

#[test]
fn an_mcp_app_stays_in_the_frame_of_its_shell_and_at_its_own_origin() {
    let policy = policy(&app());
    let shell = "codepuppy-mcp-app://shell-a1/";
    let judged = |url: &str, place| judge(&policy, shell, url, place);
    assert_eq!(judged(shell, Place::Page), Verdict::Allow);
    assert_eq!(judged("codepuppy-mcp-app://app-a1/", Place::Frame), Verdict::Allow);
    for (url, place) in [
        ("codepuppy-mcp-app://app-a1/", Place::Page),
        ("codepuppy-mcp-app://app-a2/", Place::Frame),
        (shell, Place::Frame),
        ("https://api.example.com/", Place::Frame),
        ("about:blank", Place::Frame),
        ("codepuppy-mcp-app://app-a1/", Place::NewWindow),
        ("https://api.example.com/", Place::NewWindow),
    ] {
        assert_eq!(judged(url, place), Verdict::Refuse, "{url} {place:?}");
    }
}

#[test]
fn a_page_has_its_own_documents_and_no_file_beside_them() {
    let answer = |url: &str| Answer { url: url.to_owned(), headers: Vec::new(), body: Arc::from(url.as_bytes()) };
    let answers = vec![answer("codepuppy-mcp-app://shell-a1/"), answer("codepuppy-mcp-app://app-a1")];
    let (capture, loaded) = Default::default();
    let page = Page { url: String::new(), answers, format: None, cookie: None, capture, loaded, beside: None };
    let body = |url: &str| page.answer(url).map(|answer| answer.body.to_vec());
    assert_eq!(body("codepuppy-mcp-app://shell-a1/#x"), Some(b"codepuppy-mcp-app://shell-a1/".to_vec()));
    assert_eq!(body("codepuppy-mcp-app://app-a1/"), Some(b"codepuppy-mcp-app://app-a1".to_vec()));
    for other in ["codepuppy-mcp-app://app-a1/x.js", "codepuppy-mcp-app://app-a2/", "codepuppy-mcp-app://app-a1/?q"] {
        assert_eq!(body(other), None, "{other}");
    }
}

/// The name the storage has on the disk is what a later run finds it by.
#[test]
fn a_partition_has_the_same_storage_in_every_run_and_shares_it_with_no_other() {
    let (root, other) = (Path::new("/root/Partitions"), Path::new("/other/Partitions"));
    let id = store_id(root, "wallet-epoch-1-aa");
    assert_eq!(id, store_id(root, "wallet-epoch-1-aa"));
    assert_ne!(id, store_id(root, "wallet-epoch-1-ab"));
    assert_eq!((id[6] >> 4, id[8] >> 6), (8, 2), "a UUID of version 8");
    // What tells the storages of one data root from those of another.
    assert!(id.starts_with(&store_family(root)));
    assert!(!store_id(other, "wallet-epoch-1-aa").starts_with(&store_family(root)));
}
