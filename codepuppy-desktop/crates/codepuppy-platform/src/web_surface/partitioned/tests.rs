#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, McpAppViewId};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_preview::MediaFormat;
use raw_window_handle::HasWindowHandle;

use super::super::EpochWipeReport;
use super::super::{
    BackendOperation, HTML_PREVIEW_CSP, ManagedWebSurfaceCarrier, McpAppBinding, SurfaceBounds, SurfaceSpec,
    WalletOwner, WebOrigin, WebSurfaceCarrier, WebSurfaceError, WebsiteSession, policy_for, preview_document_url,
    preview_page_url,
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
        document: Arc::from(*b"<p>app"),
        proxy: None,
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

fn account(name: &str) -> AccountId {
    AccountId::new(name).unwrap()
}

/// Opens the wallet of the account of `epoch`; the directory its session is kept in.
fn open_wallet(carrier: &ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>, epoch: u64) -> PathBuf {
    let handle = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(epoch)).unwrap();
    carrier.backend().surface(handle).unwrap().storage.unwrap()
}

/// What the wallet's web view leaves in `storage` while an account is signed in to it.
fn sign_wallet_in(storage: &Path) -> PathBuf {
    let cookies = storage.join("Cookies");
    fs::create_dir(&cookies).unwrap();
    fs::write(cookies.join("session"), "the session of an account").unwrap();
    cookies.join("session")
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

    let storage = open_wallet(&carrier, 1);
    let name = storage.file_name().unwrap().to_str().unwrap();
    assert_eq!(root.holds(), ["Partitions".to_owned(), format!("Partitions/{name}")]);
    for directory in [&root.0, &root.partitions(), &storage] {
        assert_ne!(owner_only_effective(directory).unwrap(), Some(false), "{}", directory.display());
    }
}

#[test]
fn a_restored_account_keeps_its_session_until_it_signs_out() {
    let root = DataRoot::new();
    let ours = || WalletOwner::Restored(account("a"));
    // The first run signs in under epoch 2 and quits.
    let first = root.run(1);
    first.begin_account_epoch(AccountEpoch::new(2), WalletOwner::SignedIn(account("a")));
    let wallet = first.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(2)).unwrap();
    let storage = first.backend().surface(wallet).unwrap().storage.unwrap();
    let session = sign_wallet_in(&storage);
    first.close(wallet).unwrap();
    assert!(session.exists(), "closing the view keeps the session");
    drop(first);
    // What is not a wallet session is not the carrier's to wipe.
    fs::create_dir(root.partitions().join("other")).unwrap();

    // The second run restores that account and never opens its wallet; the third does.
    let second = root.run(1);
    second.begin_account_epoch(AccountEpoch::new(2), ours());
    assert_eq!(second.wipe_ended_wallets().wiped, []);
    assert!(session.exists(), "the restored account keeps its session");
    drop(second);
    let third = root.run(1);
    third.begin_account_epoch(AccountEpoch::new(2), ours());
    assert_eq!(open_wallet(&third, 2), storage, "and goes on with it");
    assert_eq!(third.wipe_ended_wallets().wiped, []);
    assert!(session.exists());

    // It signs out: nothing of it is left, whatever comes next.
    third.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
    let report = third.wipe_ended_wallets();
    assert_eq!((report.wiped, report.failures), (vec![partition("wallet-epoch-2")], Vec::new()));
    assert_eq!(root.holds(), ["Partitions", "Partitions/other"]);
}

/// Clearing the data root takes the directory of a session nobody opened in this run. The web view's own
/// storage of it lies elsewhere and goes with the sign-out that follows.
#[test]
fn a_session_whose_directory_was_cleared_is_still_wiped_when_its_account_goes() {
    let root = DataRoot::new();
    let epoch = AccountEpoch::new(2);
    let first = root.run(1);
    first.begin_account_epoch(epoch, WalletOwner::SignedIn(account("a")));
    open_wallet(&first, 2);
    drop(first);
    let second = root.run(1);
    second.begin_account_epoch(epoch, WalletOwner::Restored(account("a")));
    assert_eq!(second.wipe_ended_wallets().wiped, []);
    fs::remove_dir_all(root.partitions()).unwrap();
    second.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
    let report = second.wipe_ended_wallets();
    assert_eq!((report.wiped, report.failures), (vec![partition("wallet-epoch-2")], Vec::new()));
}

/// Epochs start over with every run. Account A leaves a session under epoch 2 and never signs out; in
/// the next run the epoch goes from 1 to 2 again.
#[test]
fn a_session_an_earlier_run_left_is_opened_by_nobody_but_its_restored_account() {
    let (a, b) = (account("a"), account("b"));
    let next = [
        ("another account signs in", WalletOwner::SignedIn(b.clone())),
        ("the same account signs in again", WalletOwner::SignedIn(a.clone())),
        ("another account is restored", WalletOwner::Restored(b)),
        ("nobody says who it is", WalletOwner::Nobody),
    ];
    for (case, owner) in next {
        let root = DataRoot::new();
        let first = root.run(1);
        first.begin_account_epoch(AccountEpoch::new(2), WalletOwner::SignedIn(a.clone()));
        let session = sign_wallet_in(&open_wallet(&first, 2));
        drop(first);

        let second = root.run(1);
        second.begin_account_epoch(AccountEpoch::new(2), owner);
        let storage = open_wallet(&second, 2);
        assert_eq!(fs::read_dir(&storage).unwrap().count(), 0, "{case}: it starts with nothing");
        fs::write(storage.join("own"), "").unwrap();
        assert_eq!(second.wipe_ended_wallets().failures, []);
        assert!(!session.exists(), "{case}: what was left is gone");
        assert!(storage.join("own").exists(), "{case}: what is open stays");
    }
}

/// An earlier build named the directory by its epoch alone; nobody can say whose it is.
#[test]
fn a_session_without_an_owner_is_opened_by_nobody() {
    let root = DataRoot::new();
    let left = root.partitions().join("wallet-epoch-2");
    fs::create_dir_all(&left).unwrap();
    let session = sign_wallet_in(&left);
    let carrier = root.run(1);
    carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Restored(account("a")));
    assert_eq!(fs::read_dir(open_wallet(&carrier, 2)).unwrap().count(), 0);
    assert_eq!(carrier.wipe_ended_wallets().wiped, [partition("wallet-epoch-2")]);
    assert!(!session.exists());
}

/// A sign-out is heard on the thread that draws: the session ends there in memory, and only the wipe,
/// which has a thread of its own, uses the disk.
#[test]
fn ending_a_session_uses_no_disk_and_the_next_one_has_a_directory_of_its_own() {
    let root = DataRoot::new();
    let carrier = root.run(1);
    let session = sign_wallet_in(&open_wallet(&carrier, 1));
    let used = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&used);
    carrier.backend().watch_disk(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });

    let report = carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::SignedIn(account("b")));
    assert_eq!((report.closed.len(), report.wiped, report.failures), (1, Vec::new(), Vec::new()));
    assert_eq!(used.load(Ordering::SeqCst), 0, "the thread that draws uses no disk");
    assert!(session.exists(), "it waits for the wipe");
    let next = open_wallet(&carrier, 2);
    assert_eq!(fs::read_dir(&next).unwrap().count(), 0);

    let before = used.load(Ordering::SeqCst);
    assert_eq!(carrier.wipe_ended_wallets().wiped, [partition("wallet-epoch-1")]);
    assert!(used.load(Ordering::SeqCst) > before, "the wipe is seen");
    assert!(!session.exists() && next.is_dir());
}

/// A disk that does not answer holds up the wipe and nothing else.
#[test]
fn a_wipe_that_waits_for_the_disk_holds_up_no_surface() {
    let root = DataRoot::new();
    let carrier = Arc::new(root.run(1));
    open_wallet(&carrier, 1);
    let (reached, at_the_disk) = mpsc::channel();
    let (answer, answered) = mpsc::channel::<()>();
    let answered = Mutex::new(answered);
    carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
    let preview = carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, AccountEpoch::new(2)).unwrap();
    carrier.backend().watch_disk(move || {
        reached.send(()).ok();
        answered.lock().unwrap().recv_timeout(Duration::from_secs(30)).ok();
    });
    let wiping = Arc::clone(&carrier);
    let wipe = std::thread::spawn(move || wiping.wipe_ended_wallets());
    // The first use reads what is there, the second removes it.
    at_the_disk.recv_timeout(Duration::from_secs(30)).unwrap();
    answer.send(()).unwrap();
    at_the_disk.recv_timeout(Duration::from_secs(30)).unwrap();

    let (closed, seen) = mpsc::channel();
    let closing = Arc::clone(&carrier);
    std::thread::spawn(move || {
        closing.close(preview).unwrap();
        closing.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
        closed.send(()).ok();
    });
    let undisturbed = seen.recv_timeout(Duration::from_secs(30));
    drop(answer);
    assert_eq!(wipe.join().unwrap().wiped, [partition("wallet-epoch-1")]);
    assert_eq!(undisturbed, Ok(()), "closing a view and the next sign-out do not wait for the disk");
}

/// A wallet is opened while another window draws: whatever the disk is asked for meanwhile, and however long
/// it takes, no other view waits for it, and neither does a sign-out. That ends the wallet that is on its
/// way, and the next wipe leaves nothing of it.
#[test]
fn a_wallet_that_waits_for_the_disk_holds_up_nothing_that_is_drawn() {
    struct NoWindow;
    impl HasWindowHandle for NoWindow {
        fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::Unavailable)
        }
    }
    const LONG: Duration = Duration::from_secs(30);
    let bounds = Some(SurfaceBounds { x: 0, y: 0, width: 320, height: 200 });
    let (second, third) = (AccountEpoch::new(2), AccountEpoch::new(3));
    // What an account left is looked for, its directory made, its cookie written and read again.
    for waits_at in 1..=4 {
        let root = DataRoot::new();
        let carrier = Arc::new(root.run(1));
        carrier.begin_account_epoch(second, WalletOwner::Restored(account("b")));
        let preview = carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, second).unwrap();
        let (reached, at_the_disk) = mpsc::channel();
        let (answer, answered) = mpsc::channel::<()>();
        let answered = Mutex::new(answered);
        carrier.backend().watch_disk(move || {
            reached.send(()).ok();
            answered.lock().unwrap().recv_timeout(LONG).ok();
        });
        let opening = Arc::clone(&carrier);
        let open = std::thread::spawn(move || opening.open_wallet(second, WALLET_URL, session("b", "ticket")));
        for before in 1..=waits_at {
            at_the_disk.recv_timeout(LONG).unwrap_or_else(|_| panic!("the disk is used {before} times"));
            if before < waits_at {
                answer.send(()).unwrap();
            }
        }

        let (drawn, seen) = mpsc::channel();
        let drawing = Arc::clone(&carrier);
        let draw = std::thread::spawn(move || {
            drawing.set_bounds(preview, bounds).unwrap();
            drawing.host(preview, &NoWindow).unwrap();
            let another = drawing.open_surface(&SurfaceSpec::HtmlPreviewSandbox, second).unwrap();
            drawing.set_bounds(another, bounds).unwrap();
            drawn.send("another view is opened and drawn").unwrap();
            drawing.begin_account_epoch(third, WalletOwner::Nobody);
            drawn.send("the account signs out").unwrap();
        });
        let undisturbed = [seen.recv_timeout(LONG / 5), seen.recv_timeout(LONG / 5)];
        drop(answer);
        draw.join().unwrap();
        let opened = open.join().unwrap();
        let expected = ["another view is opened and drawn", "the account signs out"].map(Ok);
        assert_eq!(undisturbed, expected, "use {waits_at} of the disk");
        assert_eq!(opened, Err(WebSurfaceError::StaleAccountEpoch), "use {waits_at} of the disk");
        assert_eq!(carrier.wipe_ended_wallets().failures, [], "use {waits_at} of the disk");
        let left = root.holds();
        assert!(left.is_empty() || left == ["Partitions"], "use {waits_at} of the disk: {left:?}");
    }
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
    let layout = policy(&SurfaceSpec::OfficeLayout, handle);
    let capture = policy(&SurfaceSpec::OffscreenHtmlCapture(CAPTURE), handle);
    let widened = [
        SurfacePolicy { file_urls: true, ..wallet.clone() },
        SurfacePolicy { network: NetworkAccess::None, ..wallet.clone() },
        SurfacePolicy { frame_csp: None, ..mcp.clone() },
        SurfacePolicy { network: NetworkAccess::PinnedOrigin(wallet_origin()), ..mcp },
        SurfacePolicy { document_csp: None, ..preview.clone() },
        SurfacePolicy { document_csp: Some(OFFICE_LAYOUT_CSP.to_owned()), ..capture.clone() },
        SurfacePolicy { network: NetworkAccess::PinnedOrigin(wallet_origin()), ..layout },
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
fn only_the_application_s_own_page_runs_scripts_and_it_gets_the_document_as_data() {
    let (root, digest) = (DataRoot::new(), sha256(HTML));
    let backend = root.backend();
    backend.serve_documents(Arc::new(Always(HTML)));
    let (sandbox, layout, player) = (WebSurfaceHandle(1), WebSurfaceHandle(2), WebSurfaceHandle(3));
    let views = [
        (sandbox, SurfaceSpec::HtmlPreviewSandbox),
        (layout, SurfaceSpec::OfficeLayout),
        (player, SurfaceSpec::MediaPage),
    ];
    for (handle, spec) in views {
        let policy = policy(&spec, handle);
        assert_eq!(policy.lays_out(), handle != sandbox);
        assert_eq!((policy.profile, &policy.network), (WebSurfaceProfile::HtmlPreviewSandbox, &NetworkAccess::None));
        backend.create(handle, &policy).unwrap();
    }
    let office = [OfficeFormat::Docx, OfficeFormat::Xlsx, OfficeFormat::Pptx].map(|of| Some(PageFormat::Office(of)));
    let pdf = Some(PageFormat::Office(OfficeFormat::Pdf));
    for format in [None, pdf] {
        assert_eq!(backend.load(layout, &preview_page_url(&digest, format)), Err(BackendFailure), "{format:?}");
        assert_eq!(backend.load(player, &preview_page_url(&digest, format)), Err(BackendFailure), "{format:?}");
    }
    for format in MediaFormat::ALL.map(|of| Some(PageFormat::Media(of))) {
        let url = preview_page_url(&digest, format);
        assert_eq!([sandbox, layout].map(|view| backend.load(view, &url)), [Err(BackendFailure); 2], "{format:?}");
        backend.load(player, &url).unwrap();
    }
    for format in office {
        assert_eq!(backend.load(sandbox, &preview_page_url(&digest, format)), Err(BackendFailure), "{format:?}");
        assert_eq!(backend.load(player, &preview_page_url(&digest, format)), Err(BackendFailure), "{format:?}");
        // Nobody named the folder of the page, so there is none.
        assert_eq!(backend.load(layout, &preview_page_url(&digest, format)), Err(BackendFailure), "{format:?}");
    }
    let pdf = preview_page_url(&digest, pdf);
    backend.load(sandbox, &pdf).unwrap();
    let document = backend.surface(sandbox).unwrap().document.unwrap();
    assert_eq!((document.url.as_str(), document.body.as_deref()), (pdf.as_str(), Some(HTML)));
    assert_eq!(header(&document.headers, "content-type"), Some("application/pdf"));

    let folder = root.0.join("page");
    fs::create_dir_all(&folder).unwrap();
    for (name, _) in OFFICE_FILES {
        assert!(read_office_page(&folder).is_none(), "a page without {name} is none");
        fs::write(folder.join(name), name).unwrap();
    }
    let files = read_office_page(&folder).unwrap();
    assert!(files.iter().all(|file| header(&file.headers, "content-security-policy") == Some(OFFICE_LAYOUT_CSP)));
    assert_eq!(header(&files[1].headers, "content-type"), Some("text/javascript; charset=utf-8"));
    assert!(files[1].url.ends_with("/__codepuppy_office__/app.js"), "{}", files[1].url);
    let files = media_page();
    assert!(files.iter().all(|file| header(&file.headers, "content-security-policy") == Some(MEDIA_PAGE_CSP)));
    assert_eq!(header(&files[1].headers, "content-type"), Some("text/css; charset=utf-8"));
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
    assert_eq!(refused, Err(WebSurfaceError::Backend(BackendOperation::Create)));
    assert_eq!(fs::read(root.partitions()).unwrap(), b"a file");
}

const WALLET_URL: &str = "https://wallet.example.com/wallet";

fn session(name: &str, ticket: &str) -> WebsiteSession {
    let expires_at = UtcTimestamp::from_epoch_millis(1_800_000_000_000);
    WebsiteSession { account: account(name), ticket: Redacted::new(ticket.to_owned()), expires_at, page: "/wallet" }
}

#[test]
fn a_wallet_is_signed_in_with_a_cookie_of_its_partition_that_no_file_and_no_script_gives_away() {
    let root = DataRoot::new();
    let carrier = root.run(1);
    let epoch = AccountEpoch::new(2);
    carrier.begin_account_epoch(epoch, WalletOwner::SignedIn(account("b")));
    let handle = carrier.open_wallet(epoch, WALLET_URL, session("b", "ticket-of-b")).unwrap();
    let shown = carrier.backend().surface(handle).unwrap();
    assert_eq!(shown.document.unwrap().url, WALLET_URL);
    let cookie = carrier.backend().session_cookie(handle).unwrap();
    let header = "alpha_session=ticket-of-b; Path=/; HttpOnly; SameSite=Lax; Secure";
    assert_eq!((cookie.header().expose_secret().as_str(), cookie.origin()), (header, &wallet_origin()));
    assert_eq!(cookie.expires_at(), session("b", "").expires_at);
    assert!(!format!("{cookie:?}").contains("ticket-of-b"));

    let file = shown.storage.unwrap().join(SESSION_FILE);
    let sealed = fs::read(&file).unwrap();
    assert!(!sealed.windows(6).any(|bytes| bytes == b"ticket"));
    assert_ne!(owner_only_effective(&file).unwrap(), Some(false));
    // Only the process that sealed it can open it, and only as long as nobody changed it.
    fs::write(&file, &sealed[..sealed.len() - 1]).unwrap();
    assert_eq!(carrier.backend().session_cookie(handle), None);
    fs::write(&file, &sealed).unwrap();
    assert!(carrier.backend().session_cookie(handle).is_some());
    let later = root.run(1);
    later.begin_account_epoch(epoch, WalletOwner::Restored(account("b")));
    let restored = later.open_surface(&SurfaceSpec::WalletSession, epoch).unwrap();
    assert_eq!(later.backend().surface(restored).unwrap().storage.as_deref(), file.parent());
    assert_eq!(later.backend().session_cookie(restored), None);

    // Asked for again it goes on in the same partition, with the newer session.
    assert_eq!(carrier.open_wallet(epoch, WALLET_URL, session("b", "newer")), Ok(handle));
    let newer = carrier.backend().session_cookie(handle).unwrap().header();
    assert!(newer.expose_secret().starts_with("alpha_session=newer;"));
    // On this computer itself there is no https to ask for.
    let local = carrier.open_wallet(epoch, "http://127.0.0.1:5173/wallet", session("b", "local")).unwrap();
    assert_eq!(carrier.policy(handle), None, "one wallet of the account is open at a time");
    let header = carrier.backend().session_cookie(local).unwrap().header();
    assert_eq!(header.expose_secret(), "alpha_session=local; Path=/; HttpOnly; SameSite=Lax");

    let ended = carrier.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
    assert_eq!((ended.closed, carrier.backend().session_cookie(local)), (vec![local], None));
    carrier.wipe_ended_wallets();
    assert!(!file.exists() && root.holds() == ["Partitions"]);
}

#[test]
fn a_session_of_an_account_that_is_gone_or_that_cannot_be_kept_opens_no_wallet() {
    let root = DataRoot::new();
    let carrier = root.run(1);
    let epoch = AccountEpoch::new(2);
    let vouched = |name| WalletOwner::Vouched(session(name, "late"));
    // Nobody is signed in, then somebody else is, and the epoch is over.
    assert_eq!(carrier.begin_account_epoch(epoch, vouched("a")), EpochWipeReport::default());
    let stale = Err(WebSurfaceError::StaleAccountEpoch);
    assert_eq!(carrier.open_wallet(epoch, WALLET_URL, session("a", "late")), stale);
    carrier.begin_account_epoch(epoch, WalletOwner::SignedIn(account("b")));
    assert_eq!(carrier.begin_account_epoch(epoch, vouched("a")), EpochWipeReport::default());
    assert_eq!(carrier.open_wallet(epoch, WALLET_URL, session("a", "late")), stale);
    assert_eq!(carrier.open_wallet(AccountEpoch::new(1), WALLET_URL, session("b", "late")), stale);
    // A ticket that would say more than itself, and an address no wallet can have.
    for ticket in ["", "a; Domain=example.com", "a\r\nSet-Cookie: b=c", "a b", "\"a\""] {
        let refused = carrier.open_wallet(epoch, WALLET_URL, session("b", ticket));
        assert_eq!(refused, Err(WebSurfaceError::InvalidSession), "{ticket:?}");
    }
    for url in ["http://wallet.example.com/wallet", "", "file:///etc/passwd"] {
        assert_eq!(carrier.open_wallet(epoch, url, session("b", "ticket")), Err(WebSurfaceError::InvalidOrigin));
    }
    assert_eq!(root.holds(), [] as [&str; 0]);

    // The disk has something in the way of the cookie: the surface does not stay open without it.
    let storage = open_wallet(&carrier, 2);
    fs::create_dir(storage.join(SESSION_FILE)).unwrap();
    let refused = carrier.open_wallet(epoch, WALLET_URL, session("b", "ticket"));
    assert_eq!(refused, Err(WebSurfaceError::Backend(BackendOperation::StoreCookie)));
    let report = carrier.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
    assert_eq!(report.closed, [], "nothing was left open");
}

/// macOS has the storages in the home of the account, whatever `HOME` says. A process that was given another
/// home names none of them, for a fence or to be removed, and does not say that nothing is there.
#[cfg(target_os = "macos")]
#[test]
fn a_process_in_another_home_names_no_storage_of_the_account() {
    const PLAYS: &str = "CODEPUPPY_STORAGE_TEST_PLAYS";
    if std::env::var_os(PLAYS).is_some() {
        let stores = stores(Path::new("/data/Partitions")).map_err(|error| error.kind());
        println!("plays {:?} {stores:?} {}", native::storage(), native::remove_store([7; 16]));
        return;
    }
    let root = DataRoot::new();
    fs::create_dir_all(&root.0).unwrap();
    let test = "web_surface::partitioned::tests::a_process_in_another_home_names_no_storage_of_the_account";
    let mut other = std::process::Command::new(std::env::current_exe().unwrap());
    other.args([test, "--exact", "--nocapture"]).env(PLAYS, "").env("HOME", &root.0);
    let said = |other: &mut std::process::Command| {
        let output = String::from_utf8(other.output().unwrap().stdout).unwrap();
        output.lines().find_map(|line| line.split_once("plays ")).unwrap().1.to_owned()
    };
    assert_eq!(said(other.env_remove("CFFIXED_USER_HOME")), "None Err(NotFound) false");
    // Where the system goes by the same home, the folder there is named, and nothing is in it.
    let named = said(other.env("CFFIXED_USER_HOME", &root.0));
    assert!(
        named.starts_with("Some(") && named.contains("/Library/WebKit/") && named.ends_with("Ok([]) true"),
        "{named}"
    );
}

#[test]
fn another_account_and_another_page_get_their_own_wallet_keys_in_the_same_process() {
    const TICKET_A: &str = "FAKE-wallet-ticket-account-a";
    let root = DataRoot::new();
    let carrier = root.run(1);

    // Account A signs in to its wallet page.
    let epoch_a = AccountEpoch::new(2);
    carrier.begin_account_epoch(epoch_a, WalletOwner::SignedIn(account("a")));
    let page_a = carrier.open_wallet(epoch_a, WALLET_URL, session("a", TICKET_A)).unwrap();
    let storage_a = carrier.backend().surface(page_a).unwrap().storage.unwrap();
    let sealed_a = fs::read(storage_a.join(SESSION_FILE)).unwrap();
    assert!(carrier.backend().session_cookie(page_a).is_some());

    // The key never reaches the disk, nor does the plaintext ticket.
    for rel in root.holds() {
        let path = root.0.join(&rel);
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            assert!(!bytes.windows(TICKET_A.len()).any(|w| w == TICKET_A.as_bytes()), "plaintext in {rel}");
        }
    }

    // Another page of the same account in the SAME process gets another key: closing the first page
    // and opening a new handle in the same partition cannot open the closed page's sealed cookie.
    carrier.close(page_a).unwrap();
    let page_a2 = carrier.open_surface(&SurfaceSpec::WalletSession, epoch_a).unwrap();
    assert_ne!(page_a2, page_a);
    assert_eq!(carrier.backend().surface(page_a2).unwrap().storage.as_deref(), Some(storage_a.as_path()));
    assert_eq!(
        carrier.backend().session_cookie(page_a2),
        None,
        "another page in the same process must not open the first page's sealed cookie"
    );

    // Another account in the SAME process gets another key: copying account A's sealed cookie into
    // account B's partition must not open under account B.
    let epoch_b = AccountEpoch::new(3);
    carrier.begin_account_epoch(epoch_b, WalletOwner::SignedIn(account("b")));
    let page_b = carrier.open_surface(&SurfaceSpec::WalletSession, epoch_b).unwrap();
    let storage_b = carrier.backend().surface(page_b).unwrap().storage.unwrap();
    fs::write(storage_b.join(SESSION_FILE), &sealed_a).unwrap();
    assert_eq!(
        carrier.backend().session_cookie(page_b),
        None,
        "another account in the same process must not open account A's sealed cookie"
    );
}

#[test]
fn the_page_that_draws_is_never_on_the_screen_and_no_document_is_loaded_in_it() {
    let (root, digest) = (DataRoot::new(), sha256(HTML));
    let backend = root.backend();
    backend.serve_documents(Arc::new(Always(HTML)));
    let handle = WebSurfaceHandle(1);
    let page = policy(&SurfaceSpec::DrawingPage, handle);
    assert!(page.lays_out() && !page.on_screen && !page.credentials);
    assert_eq!((page.profile, &page.network), (WebSurfaceProfile::OffscreenHtmlCapture, &NetworkAccess::None));
    // Its scripts run in no preview, and the page of a preview is not captured with them.
    let preview = policy(&SurfaceSpec::HtmlPreviewSandbox, handle);
    for (policy, csp) in [(&preview, DRAWING_PAGE_CSP), (&page, OFFICE_LAYOUT_CSP), (&page, MEDIA_PAGE_CSP)] {
        let wider = SurfacePolicy { document_csp: Some(csp.to_owned()), ..policy.clone() };
        assert_eq!(backend.create(handle, &wider), Err(BackendFailure), "{csp}");
    }
    backend.create(handle, &page).unwrap();
    let bounds = SurfaceBounds { x: 0, y: 0, width: 320, height: 200 };
    let place = SurfacePlacement::Attached { bounds, focused: false };
    assert_eq!(backend.place(handle, place), Err(BackendFailure));
    assert_eq!(backend.load(handle, &preview_page_url(&digest, None)), Err(BackendFailure));

    // Nobody waits for a page in a program that shows none.
    let folder = root.0.join("libraries");
    fs::create_dir_all(&folder).unwrap();
    for name in ["katex.js", "katex.css", "mermaid.js"] {
        assert!(drawing_page(&folder).is_none(), "a page without {name} is none");
        fs::write(folder.join(name), name).unwrap();
    }
    let files = drawing_page(&folder).unwrap();
    assert!(files.iter().all(|file| header(&file.headers, "content-security-policy") == Some(DRAWING_PAGE_CSP)));
    assert!(files.iter().any(|file| file.url == drawing_page_url()));
    backend.draw_with(folder);
    let begun = Instant::now();
    assert_eq!(backend.load(handle, &drawing_page_url()), Err(BackendFailure));
    let source = Arc::from("x");
    let kind = codepuppy_preview::DrawingKind::Diagram;
    let drawing = Drawing { kind, source, size: 1400, ink: [0; 3], is_dark: false, width: None, scale: 200 };
    assert_eq!(backend.draw(handle, &drawing, Duration::from_secs(20)), Err(DrawingFailure::NoPage));
    assert!(begun.elapsed() < Duration::from_secs(5));
}
