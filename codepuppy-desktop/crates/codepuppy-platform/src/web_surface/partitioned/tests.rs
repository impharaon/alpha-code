#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicU32, Ordering};

use codepuppy_contracts::entities::{AccountEpoch, McpAppViewId};
use codepuppy_contracts::primitives::Redacted;

use super::super::{
    HTML_PREVIEW_CSP, ManagedWebSurfaceCarrier, McpAppBinding, SurfaceBounds, SurfaceSpec, WebOrigin, WebSurfaceError,
    policy_for, preview_document_url,
};
use super::*;
use crate::hardening::owner_only_effective;

const HTML: &[u8] = b"<!doctype html><p>report";
const CAPTURE: OffscreenCaptureSpec =
    OffscreenCaptureSpec { css_width: 801, css_height: 600, device_scale_factor_percent: 150, timeout_ms: 5_000 };

/// A data root of its own that is gone when the test ends.
struct DataRoot(PathBuf);

impl DataRoot {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let unique = format!("cp-web-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        Self(std::env::temp_dir().join(unique))
    }

    fn partitions(&self) -> PathBuf {
        self.0.join("Partitions")
    }

    fn backend(&self) -> PlatformWebSurfaceBackend {
        PlatformWebSurfaceBackend::new(self.partitions())
    }

    /// The carrier of one run of the application on this data root.
    fn run(&self, epoch: u64) -> ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend> {
        ManagedWebSurfaceCarrier::new(self.backend(), Some(wallet_origin()), AccountEpoch::new(epoch))
    }

    /// Every file and directory below the data root.
    fn holds(&self) -> Vec<String> {
        fn walk(root: &Path, at: &Path, found: &mut Vec<String>) {
            for entry in fs::read_dir(at).into_iter().flatten() {
                let path = entry.unwrap().path();
                found.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                if path.is_dir() && !path.is_symlink() {
                    walk(root, &path, found);
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.0, &self.0, &mut found);
        found.sort();
        found
    }
}

impl Drop for DataRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Serves the same bytes whatever digest is asked for.
struct Always(&'static [u8]);

impl PreviewDocumentSource for Always {
    fn document(&self, _: &Sha256Digest) -> Option<Arc<[u8]>> {
        Some(Arc::from(self.0))
    }
}

fn wallet_origin() -> WebOrigin {
    WebOrigin::parse("https://wallet.example.com").unwrap()
}

fn app(origin_id: &str) -> SurfaceSpec {
    SurfaceSpec::McpAppSandbox(McpAppBinding {
        view: McpAppViewId::new("view-1").unwrap(),
        origin_id: origin_id.to_owned(),
        proxy_port: 47011,
        proxy_token: Redacted::new("0123456789abcdef".repeat(4)),
        connect_origins: vec!["https://api.example.com".to_owned()],
        resource_origins: Vec::new(),
    })
}

fn policy(spec: &SurfaceSpec, handle: WebSurfaceHandle) -> SurfacePolicy {
    policy_for(spec, AccountEpoch::new(1), handle, Some(&wallet_origin())).unwrap()
}

fn partition(name: &str) -> PartitionSpec {
    PartitionSpec { name: name.to_owned(), persistent: true }
}

fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(known, _)| *known == name).map(|(_, value)| value.as_str())
}

const ON_SCREEN: SurfacePlacement =
    SurfacePlacement::Attached { bounds: SurfaceBounds { x: 0, y: 0, width: 320, height: 200 }, focused: true };

#[test]
fn only_a_wallet_session_leaves_anything_on_disk_and_only_its_owner_can_read_it() {
    let root = DataRoot::new();
    let carrier = root.run(1);
    let epoch = AccountEpoch::new(1);
    carrier.backend().serve_documents(Arc::new(Always(HTML)));
    let ephemeral = [app("a1"), SurfaceSpec::HtmlPreviewSandbox, SurfaceSpec::OffscreenHtmlCapture(CAPTURE)];
    for spec in &ephemeral {
        let handle = carrier.open_surface(spec, epoch).unwrap();
        let url = match spec {
            SurfaceSpec::McpAppSandbox(_) => "codepuppy-mcp-app://shell-a1/".to_owned(),
            _ => preview_document_url(&sha256(HTML)),
        };
        carrier.navigate(handle, &url).unwrap();
        assert_eq!(carrier.backend().surface(handle).unwrap().storage, None);
    }
    assert!(!root.0.exists(), "{:?}", root.holds());

    let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, epoch).unwrap();
    assert_eq!(root.holds(), ["Partitions", "Partitions/wallet-epoch-1"]);
    let storage = carrier.backend().surface(wallet).unwrap().storage.unwrap();
    for directory in [&root.0, &root.partitions(), &storage] {
        assert_ne!(owner_only_effective(directory).unwrap(), Some(false), "{}", directory.display());
    }
}

#[test]
fn a_session_outlives_its_view_and_a_new_account_never_gets_the_one_of_an_earlier_run() {
    let root = DataRoot::new();
    let session = root.partitions().join("wallet-epoch-2/Cookies/session");
    // The first run signs in under epoch 2 and quits.
    let first = root.run(2);
    let wallet = first.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(2)).unwrap();
    fs::create_dir(session.parent().unwrap()).unwrap();
    fs::write(&session, "the earlier account").unwrap();
    super::super::WebSurfaceCarrier::close(&first, wallet).unwrap();
    assert!(session.exists(), "closing the view keeps the session");
    drop(first);
    // What is not a wallet session is not the carrier's to wipe.
    fs::create_dir(root.partitions().join("wallet-epoch-02")).unwrap();
    fs::create_dir(root.partitions().join("other")).unwrap();

    // The second run restores that account, never opens its wallet, and signs it out.
    let second = root.run(1);
    assert_eq!(second.on_account_epoch_changed(AccountEpoch::new(2)).wiped, []);
    assert!(session.exists(), "the restored account keeps its session");
    let report = second.on_account_epoch_changed(AccountEpoch::new(3));
    assert_eq!((report.wiped, report.failures), (vec![partition("wallet-epoch-2")], Vec::new()));
    assert_eq!(root.holds(), ["Partitions", "Partitions/other", "Partitions/wallet-epoch-02"]);
    drop(second);

    // The third run starts at the first epoch again: another account signs in under epoch 2.
    let third = root.run(1);
    third.on_account_epoch_changed(AccountEpoch::new(2));
    third.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(2)).unwrap();
    assert_eq!(fs::read_dir(root.partitions().join("wallet-epoch-2")).unwrap().count(), 0);
}

#[test]
fn a_wipe_cannot_leave_the_partitions_directory() {
    let root = DataRoot::new();
    let backend = root.backend();
    // Nothing was ever opened: there is nothing to wipe, and the wipe creates nothing.
    assert_eq!(backend.wipe_partition(&partition("wallet-epoch-1")), Ok(()));
    assert!(!root.0.exists());

    let settings = root.0.join("state");
    fs::create_dir_all(&settings).unwrap();
    fs::create_dir_all(root.partitions().join("wallet-epoch-1")).unwrap();
    let absolute = settings.to_string_lossy().into_owned();
    for name in ["", ".", "..", "../state", "wallet-epoch-1/../../state", "wallet\\..\\state", "a\0b", &absolute] {
        assert_eq!(backend.wipe_partition(&partition(name)), Err(BackendFailure), "{name:?}");
    }
    assert_eq!(root.holds(), ["Partitions", "Partitions/wallet-epoch-1", "state"]);
}

/// A link in place of a directory is never written through nor wiped through.
#[cfg(unix)]
#[test]
fn a_link_in_place_of_a_partition_reaches_nothing() {
    let root = DataRoot::new();
    let elsewhere = root.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("kept"), "x").unwrap();
    fs::create_dir(root.partitions()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.partitions().join("wallet-epoch-1")).unwrap();
    let backend = root.backend();
    let handle = WebSurfaceHandle(1);
    assert_eq!(backend.create(handle, &policy(&SurfaceSpec::WalletSession, handle)), Err(BackendFailure));
    assert_eq!(backend.surface(handle), None);
    assert_eq!(backend.wipe_partition(&partition("wallet-epoch-1")), Ok(()));
    assert_eq!(root.holds(), ["Partitions", "elsewhere", "elsewhere/kept"]);

    fs::remove_dir(root.partitions()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.partitions()).unwrap();
    assert_eq!(backend.create(handle, &policy(&SurfaceSpec::WalletSession, handle)), Err(BackendFailure));
    assert_eq!(backend.wipe_partition(&partition("kept")), Err(BackendFailure));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
}

#[test]
fn storage_a_surface_still_uses_is_not_wiped() {
    let root = DataRoot::new();
    let (backend, handle) = (root.backend(), WebSurfaceHandle(1));
    backend.create(handle, &policy(&SurfaceSpec::WalletSession, handle)).unwrap();
    assert_eq!(backend.wipe_partition(&partition("wallet-epoch-1")), Err(BackendFailure));
    backend.destroy(handle).unwrap();
    assert_eq!(backend.wipe_partition(&partition("wallet-epoch-1")), Ok(()));
    assert_eq!(root.holds(), ["Partitions"]);
}

#[test]
fn a_policy_wider_than_its_profile_opens_nothing() {
    let root = DataRoot::new();
    let (backend, handle) = (root.backend(), WebSurfaceHandle(1));
    let wallet = policy(&SurfaceSpec::WalletSession, handle);
    let mcp = policy(&app("a1"), handle);
    let preview = policy(&SurfaceSpec::HtmlPreviewSandbox, handle);
    let capture = policy(&SurfaceSpec::OffscreenHtmlCapture(CAPTURE), handle);
    let widened = [
        SurfacePolicy { file_urls: true, ..wallet.clone() },
        SurfacePolicy { network: NetworkAccess::None, ..wallet.clone() },
        SurfacePolicy { frame_csp: None, ..mcp.clone() },
        SurfacePolicy { network: NetworkAccess::PinnedOrigin(wallet_origin()), ..mcp },
        SurfacePolicy { document_csp: None, ..preview.clone() },
        SurfacePolicy { credentials: true, ..preview.clone() },
        SurfacePolicy { partition: partition("html-preview-1"), ..preview.clone() },
        SurfacePolicy { network: NetworkAccess::PinnedOrigin(wallet_origin()), ..capture.clone() },
        SurfacePolicy { on_screen: true, ..capture.clone() },
        SurfacePolicy { capture: None, ..capture },
    ];
    for policy in widened {
        assert_eq!(backend.create(handle, &policy), Err(BackendFailure), "{policy:?}");
    }
    assert!(!root.0.exists() && backend.surface(handle).is_none());
    backend.create(handle, &preview).unwrap();
    assert_eq!(backend.create(handle, &wallet), Err(BackendFailure), "a handle is one surface");
}

#[test]
fn a_load_outside_the_scope_is_refused_even_when_nobody_checked_before() {
    let root = DataRoot::new();
    let backend = root.backend();
    backend.serve_documents(Arc::new(Always(HTML)));
    let specs = [
        SurfaceSpec::WalletSession,
        app("a1"),
        SurfaceSpec::HtmlPreviewSandbox,
        SurfaceSpec::OffscreenHtmlCapture(CAPTURE),
    ];
    let document = preview_document_url(&sha256(HTML));
    let admitted =
        ["https://wallet.example.com/checkout", "codepuppy-mcp-app://shell-a1/?theme=dark", &document, &document];
    for ((id, spec), admitted) in (1..).zip(&specs).zip(admitted) {
        let handle = WebSurfaceHandle(id);
        backend.create(handle, &policy(spec, handle)).unwrap();
        for refused in [
            "file:///etc/passwd",
            "https://evil.example.com/",
            "codepuppy-mcp-app://app-a1/",
            "codepuppy-mcp-app://shell-a1/other.html",
            "codepuppy-artifact-preview://other/",
        ] {
            assert_eq!(backend.load(handle, refused), Err(BackendFailure), "{:?} {refused}", spec.profile());
            assert_eq!(backend.surface(handle).unwrap().document, None);
        }
        backend.load(handle, admitted).unwrap();
        assert_eq!(backend.surface(handle).unwrap().document.unwrap().url, admitted);
        backend.destroy(handle).unwrap();
        assert_eq!(backend.load(handle, admitted), Err(BackendFailure), "it is gone");
        assert_eq!(backend.destroy(handle), Err(BackendFailure));
    }
}

#[test]
fn a_preview_shows_exactly_the_registered_bytes_under_its_csp() {
    let root = DataRoot::new();
    let (backend, handle) = (root.backend(), WebSurfaceHandle(1));
    backend.create(handle, &policy(&SurfaceSpec::HtmlPreviewSandbox, handle)).unwrap();
    let url = preview_document_url(&sha256(HTML));
    assert_eq!(backend.load(handle, &url), Err(BackendFailure), "nothing is registered");
    backend.serve_documents(Arc::new(Always(b"something else")));
    assert_eq!(backend.load(handle, &url), Err(BackendFailure), "the bytes are not those of the digest");
    backend.serve_documents(Arc::new(Always(HTML)));
    backend.load(handle, &url).unwrap();
    let shown = backend.surface(handle).unwrap();
    let document = shown.document.unwrap();
    assert_eq!(document.body.as_deref(), Some(HTML));
    assert_eq!(header(&document.headers, "content-security-policy"), Some(HTML_PREVIEW_CSP));
    assert_eq!((document.frame_headers, shown.capture), (Vec::new(), None));
}

#[test]
fn an_mcp_app_shell_frames_its_own_application_under_both_policies() {
    let root = DataRoot::new();
    let (backend, handle) = (root.backend(), WebSurfaceHandle(1));
    let policy = policy(&app("a1"), handle);
    backend.create(handle, &policy).unwrap();
    backend.load(handle, "codepuppy-mcp-app://shell-a1/").unwrap();
    let document = backend.surface(handle).unwrap().document.unwrap();
    let shell = String::from_utf8(document.body.unwrap().to_vec()).unwrap();
    assert!(shell.contains(r#"<iframe src="codepuppy-mcp-app://app-a1/" sandbox="allow-scripts allow-same-origin">"#));
    assert_eq!(header(&document.headers, "content-security-policy"), policy.document_csp.as_deref());
    assert_eq!(header(&document.frame_headers, "content-security-policy"), policy.frame_csp.as_deref());
}

#[test]
fn an_offscreen_capture_has_one_exact_frame_and_never_a_place_on_screen() {
    let root = DataRoot::new();
    let backend = root.backend();
    backend.serve_documents(Arc::new(Always(HTML)));
    let url = preview_document_url(&sha256(HTML));
    let frames: Vec<Option<CaptureFrame>> = (1..3)
        .map(|id| {
            let handle = WebSurfaceHandle(id);
            let policy = policy(&SurfaceSpec::OffscreenHtmlCapture(CAPTURE), handle);
            assert_eq!(policy.network, NetworkAccess::None);
            backend.create(handle, &policy).unwrap();
            assert_eq!(backend.place(handle, ON_SCREEN), Err(BackendFailure));
            assert_eq!(backend.place(handle, SurfacePlacement::Detached), Ok(()));
            backend.load(handle, &url).unwrap();
            let state = backend.surface(handle).unwrap();
            assert_eq!((state.slot, state.placement), (None, SurfacePlacement::Detached));
            state.capture
        })
        .collect();
    let frame = CaptureFrame {
        document: sha256(HTML),
        css_width: 801,
        css_height: 600,
        pixel_width: 1202,
        pixel_height: 900,
        timeout_ms: 5_000,
    };
    assert_eq!(frames, [Some(frame), Some(frame)]);
}

#[test]
fn a_view_keeps_its_slot_while_it_is_covered_and_moved() {
    let root = DataRoot::new();
    let carrier = root.run(1);
    let open = || carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, AccountEpoch::new(1)).unwrap();
    let (first, second) = (open(), open());
    let state = |handle| carrier.backend().surface(handle).unwrap();
    let slot = state(first).slot;
    assert!(slot.is_some() && slot != state(second).slot);
    let SurfacePlacement::Attached { bounds, .. } = ON_SCREEN else { unreachable!() };
    carrier.set_bounds(first, Some(bounds)).unwrap();
    carrier.focus(first).unwrap();
    assert_eq!((state(first).placement, state(second).placement), (ON_SCREEN, SurfacePlacement::Detached));
    carrier.set_bounds(first, None).unwrap();
    assert_eq!((state(first).slot, state(first).placement), (slot, SurfacePlacement::Detached));
    carrier.set_bounds(first, Some(bounds)).unwrap();
    assert_eq!(state(first).placement, ON_SCREEN);
}

#[test]
fn a_wallet_that_cannot_be_stored_is_not_open() {
    let root = DataRoot::new();
    fs::create_dir_all(&root.0).unwrap();
    fs::write(root.partitions(), "a file").unwrap();
    let carrier = root.run(1);
    let refused = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1));
    assert_eq!(refused, Err(WebSurfaceError::Backend(super::super::BackendOperation::Create)));
    assert_eq!(fs::read(root.partitions()).unwrap(), b"a file");
}
