//! Preview domain behaviour: re-authorisation on every navigation and identity change, verified
//! chunked reads, Office conversion bounds and cache, and the single native view per window.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;

use codepuppy_contracts::entities::{
    A11yNodeKey, AccountEpoch, ArtifactId, CanonicalDirectory, CloudJobId, EngineGeneration, McpAppViewId, MessageId,
    OcclusionState, PartId, PreviewResourceRef, SurfaceMode, WebSurfaceProfile, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{EpochFence, Sha256Digest};

use super::*;

const WINDOW: WindowId = WindowId::new(1);

#[derive(Clone)]
struct Entry {
    resource: PreviewResourceRef,
    plan: ReadPlan,
    location: Option<ResolvedLocation>,
    /// The account that owns the resource; any other account is refused.
    owner: Option<AccountEpoch>,
}

/// Adapter double: answers authorisation from a table and records every question it is asked.
#[derive(Default)]
struct Adapter {
    entries: Mutex<Vec<Entry>>,
    revoked: Mutex<Vec<PreviewResourceRef>>,
    asked: Mutex<Vec<PreviewResourceRef>>,
}

impl Adapter {
    fn serve(&self, entry: Entry) {
        self.entries.lock().unwrap().push(entry);
    }

    fn revoke(&self, resource: &PreviewResourceRef) {
        self.revoked.lock().unwrap().push(resource.clone());
    }

    fn restore(&self, resource: &PreviewResourceRef) {
        self.revoked.lock().unwrap().retain(|revoked| revoked != resource);
    }

    fn take_asked(&self) -> Vec<PreviewResourceRef> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl Ports for Adapter {
    fn authorise(&self, resource: &PreviewResourceRef, fence: &EpochFence) -> Result<AuthorisedResource, DomainError> {
        self.asked.lock().unwrap().push(resource.clone());
        if self.revoked.lock().unwrap().contains(resource) {
            return Err(DomainError::NotAuthorised);
        }
        let entries = self.entries.lock().unwrap();
        let entry = entries.iter().find(|entry| &entry.resource == resource).ok_or(DomainError::NotAuthorised)?;
        if entry.owner.is_some_and(|owner| owner != fence.account_epoch) {
            return Err(DomainError::NotAuthorised);
        }
        Ok(AuthorisedResource { fence: fence.clone(), location: entry.location.clone(), plan: entry.plan.clone() })
    }
}

fn workspace() -> WorkspaceId {
    WorkspaceId::new("ws_repo").unwrap()
}

fn root() -> CanonicalDirectory {
    CanonicalDirectory::new("/Users/a/repo").unwrap()
}

fn file(path: &str) -> PreviewResourceRef {
    PreviewResourceRef::WorkspaceFile { workspace_id: workspace(), relative_path: path.to_owned() }
}

fn artifact(job: &str, id: &str) -> PreviewResourceRef {
    PreviewResourceRef::RunArtifact { job_id: CloudJobId::new(job).unwrap(), artifact_id: ArtifactId::new(id).unwrap() }
}

fn facts(name: &str) -> ContentFacts {
    ContentFacts { name: name.to_owned(), ..ContentFacts::default() }
}

/// A recorded byte resource cut into `chunk` sized pieces, with every digest recorded.
fn recorded(name: &str, bytes: &[u8], chunk: usize) -> (ReadPlan, Vec<Vec<u8>>) {
    let chunks: Vec<Vec<u8>> = bytes.chunks(chunk).map(<[u8]>::to_vec).collect();
    let integrity = ExpectedIntegrity {
        total_bytes: Some(bytes.len() as u64),
        final_digest: Some(Sha256Digest::hash_bytes(bytes)),
        chunk_digests: chunks.iter().map(|piece| Sha256Digest::hash_bytes(piece)).collect(),
    };
    (ReadPlan::Bytes { facts: facts(name), integrity }, chunks)
}

fn serve_file(adapter: &Adapter, path: &str, bytes: &[u8]) -> Vec<Vec<u8>> {
    let (plan, chunks) = recorded(path, bytes, 4);
    let real_path = format!("{}/{path}", root().as_str());
    adapter.serve(Entry {
        resource: file(path),
        plan,
        location: Some(ResolvedLocation { root: root(), real_path }),
        owner: None,
    });
    chunks
}

fn serve_artifact(
    adapter: &Adapter,
    resource: &PreviewResourceRef,
    name: &str,
    bytes: &[u8],
    owner: u64,
) -> Vec<Vec<u8>> {
    let (plan, chunks) = recorded(name, bytes, 4);
    adapter.serve(Entry { resource: resource.clone(), plan, location: None, owner: Some(AccountEpoch::new(owner)) });
    chunks
}

fn service() -> PreviewService {
    PreviewService::new(AccountEpoch::new(1), EngineGeneration::new(1))
}

fn service_in_workspace(adapter: &Adapter) -> PreviewService {
    let mut service = service();
    service.apply(Command::WorkspaceChanged { window: WINDOW, workspace: Some(workspace()) }, adapter).unwrap();
    service
}

/// What a read is asked for with, but for its grant.
type Asked = (PreviewRequestId, ReadCheck);

fn fetch_of(outcome: &Outcome) -> (Asked, ReadGrant) {
    outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Fetch { request, grant, check, .. } => Some(((*request, check.clone()), grant.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no fetch in {outcome:?}"))
}

/// Ends the read `asked` for with `chunks`, once they went through its check.
fn deliver(service: &mut PreviewService, adapter: &Adapter, asked: Asked, chunks: &[Vec<u8>]) -> Outcome {
    let (request, check) = asked;
    let read = check.check(chunks);
    service.apply(Command::ReadEnded { window: WINDOW, request, read }, adapter).unwrap()
}

fn open(service: &mut PreviewService, adapter: &Adapter, resource: PreviewResourceRef) -> Outcome {
    service.apply(Command::Open { window: WINDOW, resource }, adapter).unwrap()
}

fn status(service: &PreviewService) -> PreviewStatus {
    service.pane(WINDOW).unwrap().status
}

fn shown_text(service: &PreviewService) -> Option<String> {
    match status(service) {
        PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Text { text, .. }, .. }) => Some(text.to_string()),
        _ => None,
    }
}

#[test]
fn snapshot_starts_without_panes() {
    assert!(service().snapshot().panes.is_empty());
}

#[test]
fn back_and_forward_re_authorise_before_anything_is_shown() {
    let adapter = Adapter::default();
    let readme = serve_file(&adapter, "README.md", b"# Puppy\nhello");
    let report = artifact("job_1", "art_job_1_0_aaaaaaaa");
    let report_chunks = serve_artifact(&adapter, &report, "report.txt", b"quarterly", 1);
    let mut service = service_in_workspace(&adapter);
    adapter.take_asked();

    let (request, _) = fetch_of(&open(&mut service, &adapter, file("README.md")));
    deliver(&mut service, &adapter, request, &readme);
    assert_eq!(shown_text(&service).as_deref(), Some("# Puppy\nhello"));
    let (request, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    deliver(&mut service, &adapter, request, &report_chunks);
    assert_eq!(adapter.take_asked(), [file("README.md"), report.clone()]);

    let back = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
    assert_eq!(adapter.take_asked(), [file("README.md")], "going back asks again");
    assert_eq!(fetch_of(&back).1.resource, file("README.md"));
    assert!(
        matches!(status(&service), PreviewStatus::Loading { .. }),
        "nothing is shown before the bytes are read again"
    );

    adapter.revoke(&report);
    service.apply(Command::Forward { window: WINDOW }, &adapter).unwrap();
    assert_eq!(adapter.take_asked(), std::slice::from_ref(&report));
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
    assert_eq!(service.apply(Command::Forward { window: WINDOW }, &adapter), Err(DomainError::NoHistory));

    // Access granted again: re-authorising reloads the blocked entry.
    adapter.restore(&report);
    let again = service.apply(Command::Reauthorise, &adapter).unwrap();
    assert_eq!(fetch_of(&again).1.resource, report);
}

#[test]
fn an_account_switch_evicts_run_artifact_content_at_once() {
    let adapter = Adapter::default();
    let report = artifact("job_1", "art_job_1_0_aaaaaaaa");
    let chunks = serve_artifact(&adapter, &report, "report.md", b"SECRET-QUARTERLY-NUMBERS", 1);
    let mut service = service();

    let (request, grant) = fetch_of(&open(&mut service, &adapter, report.clone()));
    assert_eq!(grant.fence.account_epoch, AccountEpoch::new(1));
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!(shown_text(&service).as_deref(), Some("SECRET-QUARTERLY-NUMBERS"));

    let switched =
        Command::FenceChanged { account_epoch: AccountEpoch::new(2), engine_generation: EngineGeneration::new(1) };
    service.apply(switched, &adapter).unwrap();
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
    assert!(!format!("{:?}", service.snapshot()).contains("SECRET"), "no content survives the switch");

    // A read still in flight when the account changes is cancelled and its late chunks are ignored.
    let other = artifact("job_2", "art_job_2_0_bbbbbbbb");
    let other_chunks = serve_artifact(&adapter, &other, "notes.txt", b"later", 2);
    let (asked, _) = fetch_of(&open(&mut service, &adapter, other));
    let request = asked.0;
    let back =
        Command::FenceChanged { account_epoch: AccountEpoch::new(3), engine_generation: EngineGeneration::new(1) };
    let outcome = service.apply(back, &adapter).unwrap();
    assert!(outcome.effects.contains(&Effect::CancelFetch { window: WINDOW, request }));
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
    deliver(&mut service, &adapter, asked, &other_chunks);
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised, "stale answers show nothing");
}

#[test]
fn tampered_chunks_and_content_are_rejected() {
    let adapter = Adapter::default();
    let report = artifact("job_1", "art_job_1_0_aaaaaaaa");
    let chunks = serve_artifact(&adapter, &report, "report.txt", b"0123456789", 1);
    let mut service = service();

    let (asked, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    let tampered = [chunks[0].clone(), b"45X7".to_vec(), chunks[2].clone()];
    deliver(&mut service, &adapter, asked.clone(), &tampered);
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);
    deliver(&mut service, &adapter, asked, &chunks);
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch, "the mismatch is final");

    // Only a final digest recorded: the whole content is checked when the read ends.
    let whole = artifact("job_1", "art_job_1_1_cccccccc");
    let integrity = ExpectedIntegrity {
        total_bytes: Some(4),
        final_digest: Some(Sha256Digest::hash_bytes(b"good")),
        chunk_digests: Vec::new(),
    };
    adapter.serve(Entry {
        resource: whole.clone(),
        plan: ReadPlan::Bytes { facts: facts("a.txt"), integrity },
        location: None,
        owner: Some(AccountEpoch::new(1)),
    });
    let (request, _) = fetch_of(&open(&mut service, &adapter, whole));
    deliver(&mut service, &adapter, request, &[b"evil".to_vec()]);
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);

    // Chunks out of order are not reassembled.
    let (asked, _) = fetch_of(&open(&mut service, &adapter, report));
    deliver(&mut service, &adapter, asked, &[chunks[1].clone(), chunks[0].clone(), chunks[2].clone()]);
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);
}

#[test]
fn content_without_a_recorded_digest_is_shown_as_unverified() {
    let adapter = Adapter::default();
    let log = artifact("job_9", "art_job_9_0_dddddddd");
    let plan = ReadPlan::Bytes { facts: facts("build.txt"), integrity: ExpectedIntegrity::default() };
    adapter.serve(Entry { resource: log.clone(), plan, location: None, owner: Some(AccountEpoch::new(1)) });
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, log));
    deliver(&mut service, &adapter, request, &[b"ok".to_vec()]);
    let PreviewStatus::Ready(ready) = status(&service) else { panic!("not ready") };
    assert_eq!(ready.content.unwrap().status, IntegrityStatus::Unverified);
}

#[test]
fn reopening_a_run_artifact_only_reads_it_again() {
    let adapter = Adapter::default();
    let report = artifact("job_1", "art_job_1_0_aaaaaaaa");
    let chunks = serve_artifact(&adapter, &report, "report.txt", b"result", 1);
    let notes = serve_file(&adapter, "notes.md", b"notes");
    let mut service = service_in_workspace(&adapter);

    let (request, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    deliver(&mut service, &adapter, request, &chunks);
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("notes.md")));
    deliver(&mut service, &adapter, request, &notes);
    adapter.take_asked();

    let back = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
    assert_eq!(adapter.take_asked(), std::slice::from_ref(&report), "the adapter is only asked for access");
    assert_eq!(back.effects.len(), 1, "a read-only fetch is the only work: {back:?}");
    let (request, grant) = fetch_of(&back);
    assert_eq!(grant.resource, report);
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!(shown_text(&service).as_deref(), Some("result"));
}

#[test]
fn workspace_paths_cannot_leave_the_workspace() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    adapter.take_asked();
    for spelling in ["../secrets.env", "src/../../etc/passwd", "/etc/passwd", "C:\\Windows\\win.ini", "a//b", "./a", ""]
    {
        open(&mut service, &adapter, file(spelling));
        assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised, "{spelling:?}");
    }
    assert!(adapter.take_asked().is_empty(), "escaping spellings are refused before any adapter is asked");

    // A link inside the workspace that resolves outside it.
    let (plan, _) = recorded("link.txt", b"outside", 4);
    let escaped = ResolvedLocation { root: root(), real_path: String::from("/Users/a/elsewhere/key.txt") };
    adapter.serve(Entry { resource: file("link.txt"), plan: plan.clone(), location: Some(escaped), owner: None });
    let outcome = open(&mut service, &adapter, file("link.txt"));
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
    assert!(outcome.effects.iter().all(|effect| !matches!(effect, Effect::Fetch { .. })));
    // A sibling directory sharing the root's prefix is outside too.
    let sibling = ResolvedLocation { root: root(), real_path: String::from("/Users/a/repo-other/key.txt") };
    adapter.serve(Entry { resource: file("sibling.txt"), plan, location: Some(sibling), owner: None });
    open(&mut service, &adapter, file("sibling.txt"));
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);

    // A file of another workspace than the window's is refused.
    let foreign = PreviewResourceRef::WorkspaceFile {
        workspace_id: WorkspaceId::new("ws_other").unwrap(),
        relative_path: String::from("main.rs"),
    };
    open(&mut service, &adapter, foreign);
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
}

#[test]
fn switching_workspace_re_authorises_the_open_file() {
    let adapter = Adapter::default();
    let chunks = serve_file(&adapter, "main.rs", b"fn main() {}");
    let mut service = service_in_workspace(&adapter);
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("main.rs")));
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!(shown_text(&service).as_deref(), Some("fn main() {}"));
    let other = Command::WorkspaceChanged { window: WINDOW, workspace: Some(WorkspaceId::new("ws_other").unwrap()) };
    service.apply(other, &adapter).unwrap();
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
}

#[test]
fn a_new_entry_supersedes_the_read_in_flight() {
    let adapter = Adapter::default();
    let first = serve_file(&adapter, "a.txt", b"first");
    let second = serve_file(&adapter, "b.txt", b"second");
    let mut service = service_in_workspace(&adapter);
    let (stale, _) = fetch_of(&open(&mut service, &adapter, file("a.txt")));
    let outcome = open(&mut service, &adapter, file("b.txt"));
    assert!(outcome.effects.contains(&Effect::CancelFetch { window: WINDOW, request: stale.0 }));
    let (request, _) = fetch_of(&outcome);
    deliver(&mut service, &adapter, stale, &first);
    assert!(matches!(status(&service), PreviewStatus::Loading { .. }));
    deliver(&mut service, &adapter, request, &second);
    assert_eq!(shown_text(&service).as_deref(), Some("second"));
    let pane = service.pane(WINDOW).unwrap();
    assert_eq!(pane.history.len(), 2);
    assert!(pane.can_go_back() && !pane.can_go_forward());
}

#[test]
fn a_read_that_takes_its_time_says_how_far_it_is() {
    let adapter = Adapter::default();
    serve_file(&adapter, "big.txt", b"0123456789abcdef");
    let mut service = service_in_workspace(&adapter);
    let ((request, _), _) = fetch_of(&open(&mut service, &adapter, file("big.txt")));
    let far = |request, received_bytes| {
        let progress = ChunkProgress { received_bytes, total_bytes: Some(16), chunks: 1 };
        Command::ReadGoesOn { window: WINDOW, request, progress }
    };
    service.apply(far(request, 4), &adapter).unwrap();
    service.apply(far(PreviewRequestId::new(u64::MAX), 8), &adapter).unwrap();
    let PreviewStatus::Loading { progress, .. } = status(&service) else { panic!("not loading") };
    assert_eq!((progress.received_bytes, progress.total_bytes, progress.chunks), (4, Some(16), 1));
    assert_eq!(progress.percent(), Some(25));
}

fn office_document(adapter: &Adapter, resource: &PreviewResourceRef, bytes: &[u8]) -> Vec<Vec<u8>> {
    serve_artifact(adapter, resource, "plan.docx", bytes, 1)
}

fn page(index: u32) -> RenderedPage {
    RenderedPage { index, title: None, text: format!("page {index}") }
}

fn conversion_of(outcome: &Outcome) -> OfficeConversionJob {
    outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::ConvertOffice(job) => Some(job.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no conversion in {outcome:?}"))
}

#[test]
fn office_pages_are_cached_by_their_verified_digest() {
    let adapter = Adapter::default();
    let plan = artifact("job_1", "art_job_1_0_eeeeeeee");
    let chunks = office_document(&adapter, &plan, b"PK\x03\x04docx-bytes");
    let notes = serve_file(&adapter, "notes.md", b"n");
    let mut service = service_in_workspace(&adapter);

    let (request, _) = fetch_of(&open(&mut service, &adapter, plan.clone()));
    let job = conversion_of(&deliver(&mut service, &adapter, request, &chunks));
    assert_eq!(job.source_digest, Sha256Digest::hash_bytes(b"PK\x03\x04docx-bytes"));
    assert_eq!(job.format, OfficeFormat::Docx);
    assert_eq!(
        status(&service),
        PreviewStatus::Converting { request: job.request, format: OfficeFormat::Docx, pages_ready: 0 }
    );
    let first = Command::OfficePagesArrived {
        window: WINDOW,
        request: job.request,
        source_digest: job.source_digest,
        pages: vec![page(0)],
        advisories: vec![OfficeAdvisory::FontsSubstituted],
        finished: false,
    };
    service.apply(first, &adapter).unwrap();
    assert!(matches!(status(&service), PreviewStatus::Converting { pages_ready: 1, .. }));
    let last = Command::OfficePagesArrived {
        window: WINDOW,
        request: job.request,
        source_digest: job.source_digest,
        pages: vec![page(1)],
        advisories: Vec::new(),
        finished: true,
    };
    service.apply(last, &adapter).unwrap();
    let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Office(rendition), .. }) = status(&service) else {
        panic!("not ready")
    };
    assert_eq!(rendition.pages, [page(0), page(1)]);
    assert_eq!(rendition.advisories, [OfficeAdvisory::FontsSubstituted]);
    assert_eq!(service.cached_renditions(), 1);

    // Reopening the unchanged document reuses its pages: no read, no conversion.
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("notes.md")));
    deliver(&mut service, &adapter, request, &notes);
    let back = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
    assert!(back.effects.is_empty(), "{back:?}");
    assert!(matches!(status(&service), PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Office(_), .. })));
}

#[test]
fn office_conversion_is_bounded_checked_and_cancellable() {
    let adapter = Adapter::default();
    let deck = artifact("job_1", "art_job_1_0_ffffffff");
    let chunks = office_document(&adapter, &deck, b"deck");
    let limits = OfficeLimits { max_pages: 2, ..OfficeLimits::default() };
    let mut service = PreviewService::with_office_limits(AccountEpoch::new(1), EngineGeneration::new(1), limits);

    let (request, _) = fetch_of(&open(&mut service, &adapter, deck.clone()));
    let job = conversion_of(&deliver(&mut service, &adapter, request, &chunks));
    let three = Command::OfficePagesArrived {
        window: WINDOW,
        request: job.request,
        source_digest: job.source_digest,
        pages: vec![page(0), page(1), page(2)],
        advisories: Vec::new(),
        finished: false,
    };
    let outcome = service.apply(three, &adapter).unwrap();
    assert!(job.cancel.is_cancelled(), "the converter is told to stop at the page bound");
    assert!(outcome.effects.contains(&Effect::CancelConversion { window: WINDOW, request: job.request }));
    let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Office(rendition), .. }) = status(&service) else {
        panic!("not ready")
    };
    assert_eq!(rendition.pages.len(), 2);
    assert_eq!(rendition.advisories, [OfficeAdvisory::PagesTruncated { shown: 2 }]);

    // Pages rendered from other bytes than the verified source are refused.
    let other = artifact("job_1", "art_job_1_1_abababab");
    let chunks = office_document(&adapter, &other, b"other-deck");
    let (request, _) = fetch_of(&open(&mut service, &adapter, other.clone()));
    let job = conversion_of(&deliver(&mut service, &adapter, request, &chunks));
    let forged = Command::OfficePagesArrived {
        window: WINDOW,
        request: job.request,
        source_digest: Sha256Digest::hash_bytes(b"forged"),
        pages: vec![page(0)],
        advisories: Vec::new(),
        finished: true,
    };
    service.apply(forged, &adapter).unwrap();
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);
    assert!(job.cancel.is_cancelled());

    // Leaving a document mid-conversion cancels its job.
    let third = artifact("job_1", "art_job_1_2_cdcdcdcd");
    let chunks = office_document(&adapter, &third, b"third-deck");
    let (request, _) = fetch_of(&open(&mut service, &adapter, third));
    let job = conversion_of(&deliver(&mut service, &adapter, request, &chunks));
    let outcome = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
    assert!(job.cancel.is_cancelled());
    assert!(outcome.effects.contains(&Effect::CancelConversion { window: WINDOW, request: job.request }));
}

#[test]
fn a_document_is_laid_out_in_the_view_and_its_text_shown_when_that_fails() {
    let adapter = Adapter::default();
    let plan = artifact("job_1", "art_job_1_0_eeeeeeee");
    let chunks = office_document(&adapter, &plan, b"PK\x03\x04docx-bytes");
    let digest = Sha256Digest::hash_bytes(b"PK\x03\x04docx-bytes");
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(vec![PageFormat::Office(OfficeFormat::Docx)]);
    let laid_out = |service: &PreviewService| match status(service) {
        PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Web { profile, target }, .. }) => {
            assert_eq!(profile, WebSurfaceProfile::HtmlPreviewSandbox);
            Some(target)
        }
        _ => None,
    };

    let (request, _) = fetch_of(&open(&mut service, &adapter, plan.clone()));
    let shown = deliver(&mut service, &adapter, request, &chunks);
    assert!(!shown.effects.iter().any(|effect| matches!(effect, Effect::ConvertOffice(_))), "{shown:?}");
    let target =
        NativeTarget::Document { resource: plan.clone(), digest, format: Some(PageFormat::Office(OfficeFormat::Docx)) };
    assert_eq!(laid_out(&service), Some(target.clone()));
    assert!(service.document(&digest).is_some(), "the view loads it");
    service.apply(Command::ShowRegion { window: WINDOW, shown: true }, &adapter).unwrap();
    let place = Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() };
    service.apply(place, &adapter).unwrap();
    assert!(service.pane(WINDOW).unwrap().native.placement.is_some());

    // Another document failed: this one stays as it is.
    let ended = |source_digest, is_drawn| Command::LayoutEnded { window: WINDOW, source_digest, is_drawn };
    let is_laying_out = |service: &PreviewService| service.pane(WINDOW).unwrap().laying_out.is_some();
    for is_drawn in [true, false] {
        let other = ended(Sha256Digest::hash_bytes(b"other"), is_drawn);
        assert_eq!(service.apply(other, &adapter).unwrap(), Outcome::default());
        assert_eq!((laid_out(&service), is_laying_out(&service)), (Some(target.clone()), true));
    }
    service.apply(ended(digest, true), &adapter).unwrap();
    assert_eq!((laid_out(&service), is_laying_out(&service)), (Some(target.clone()), false));

    // A page that ended for good after it was shown has nothing to show either.
    let failed = ended(digest, false);
    let job = conversion_of(&service.apply(failed.clone(), &adapter).unwrap());
    assert_eq!((job.source_digest, job.format), (digest, OfficeFormat::Docx));
    assert!(service.document(&digest).is_some(), "the converter reads it");
    assert_eq!(service.pane(WINDOW).unwrap().native.placement, None, "the view goes");
    let pages = Command::OfficePagesArrived {
        window: WINDOW,
        request: job.request,
        source_digest: digest,
        pages: vec![page(0)],
        advisories: vec![OfficeAdvisory::TextOnly],
        finished: true,
    };
    service.apply(pages, &adapter).unwrap();
    let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Office(rendition), .. }) = status(&service) else {
        panic!("not ready")
    };
    assert_eq!(rendition.advisories, [OfficeAdvisory::LayoutFailed, OfficeAdvisory::TextOnly]);

    // Opened again, it is laid out again. The text is still there if that fails once more.
    let (request, _) = fetch_of(&open(&mut service, &adapter, plan));
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!((laid_out(&service), is_laying_out(&service)), (Some(target), true));
    assert!(service.apply(failed, &adapter).unwrap().effects.is_empty());
    assert!(matches!(status(&service), PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Office(_), .. })));
}

const DECK: &[u8] = include_bytes!("../samples/python-pptx.pptx");

fn slides_of(outcome: &Outcome) -> Option<SlidesJob> {
    outcome.effects.iter().find_map(|effect| match effect {
        Effect::DrawSlides(job) => Some(job.clone()),
        _ => None,
    })
}

/// Which document stands for the presentation in the view, and whether that is waited for.
fn slides_shown(service: &PreviewService) -> Option<(Sha256Digest, OfficeFormat, bool)> {
    let pane = service.pane(WINDOW).unwrap();
    match pane.status {
        PreviewStatus::Ready(ReadyPreview {
            kind: ContentKind::OfficeDocument { format: OfficeFormat::Pptx },
            content: Some(content),
            body: PreviewBody::Web { target: NativeTarget::Document { digest, format, .. }, .. },
        }) => {
            assert_eq!(content.digest, Sha256Digest::hash_bytes(DECK), "what the user opened stays what it is");
            let Some(PageFormat::Office(format)) = format else { panic!("{format:?}") };
            Some((digest, format, pane.laying_out == Some(digest)))
        }
        _ => None,
    }
}

/// The page lays them out at once, and nobody waits for the program. What it made takes that place, whatever it says
/// of the presentation stays, and a view that cannot show it is no reason to show less than before.
#[test]
fn slides_are_shown_as_an_office_program_draws_them_once_it_did() {
    let adapter = Adapter::default();
    let chunks = serve_file(&adapter, "deck.pptx", DECK);
    let (deck, pages) = (Sha256Digest::hash_bytes(DECK), DrawnSlides::of(b"%PDF-1.7 slides".to_vec()).unwrap());
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(PageFormat::all().collect());
    let ended = |source_digest, is_drawn| Command::LayoutEnded { window: WINDOW, source_digest, is_drawn };
    let drawn = |request, pages| Command::SlidesDrawn { window: WINDOW, request, pages };
    let is_held = |service: &PreviewService, digest| service.document(&digest).is_some();

    let (request, _) = fetch_of(&open(&mut service, &adapter, file("deck.pptx")));
    let job = slides_of(&deliver(&mut service, &adapter, request.clone(), &chunks)).unwrap();
    assert_eq!((job.folder, job.file.to_str()), (root(), Some("/Users/a/repo/deck.pptx")));
    assert_eq!((job.source_digest, slides_shown(&service)), (deck, Some((deck, OfficeFormat::Pptx, true))));
    service.apply(ended(deck, true), &adapter).unwrap();
    service.apply(Command::Zoom { window: WINDOW, zoom: PageZoom::Percent(130) }, &adapter).unwrap();
    let place = Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() };
    service.apply(place, &adapter).unwrap();

    // What was made for an earlier one is none of its.
    service.apply(drawn(PreviewRequestId::new(99), Some(pages.clone())), &adapter).unwrap();
    assert_eq!(slides_shown(&service), Some((deck, OfficeFormat::Pptx, false)));
    service.apply(drawn(job.request, Some(pages.clone())), &adapter).unwrap();
    assert_eq!(slides_shown(&service), Some((pages.digest(), OfficeFormat::Pdf, true)));
    assert!(is_held(&service, pages.digest()) && is_held(&service, deck), "the view loads the one");
    let pane = service.pane(WINDOW).unwrap();
    assert_eq!((pane.zoom, pane.native.placement), (PageZoom::FitWidth, None));
    service.apply(ended(pages.digest(), true), &adapter).unwrap();
    assert_eq!(slides_shown(&service), Some((pages.digest(), OfficeFormat::Pdf, false)));

    // It cannot be shown after all, and then the page cannot lay them out either.
    service.apply(ended(pages.digest(), false), &adapter).unwrap();
    assert_eq!(slides_shown(&service), Some((deck, OfficeFormat::Pptx, true)));
    assert!(!is_held(&service, pages.digest()));
    let text = conversion_of(&service.apply(ended(deck, false), &adapter).unwrap());
    assert_eq!((text.source_digest, text.format), (deck, OfficeFormat::Pptx));

    // The page fails first: that is said only once the program made none.
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("deck.pptx")));
    let job = slides_of(&deliver(&mut service, &adapter, request, &chunks)).unwrap();
    assert_eq!(service.apply(ended(deck, false), &adapter).unwrap(), Outcome::default());
    assert_eq!(slides_shown(&service), Some((deck, OfficeFormat::Pptx, true)));
    conversion_of(&service.apply(drawn(job.request, None), &adapter).unwrap());
    let PreviewStatus::Converting { format: OfficeFormat::Pptx, .. } = status(&service) else { panic!("no text") };

    // Without any the layout of the page stays, and nothing is said.
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("deck.pptx")));
    let job = slides_of(&deliver(&mut service, &adapter, request, &chunks)).unwrap();
    service.apply(ended(deck, true), &adapter).unwrap();
    assert_eq!(service.apply(drawn(job.request, None), &adapter).unwrap(), Outcome::default());
    assert_eq!(slides_shown(&service), Some((deck, OfficeFormat::Pptx, false)));
}

#[test]
fn an_office_program_draws_only_slides_that_are_shown_and_can_be() {
    let adapter = Adapter::default();
    let chunks = serve_file(&adapter, "deck.pptx", DECK);
    serve_file(&adapter, "notes.md", b"# notes");
    let of_a_run = artifact("job_1", "art_job_1_0_eeeeeeee");
    serve_artifact(&adapter, &of_a_run, "deck.pptx", DECK, 1);
    let asks = |service: &mut PreviewService, resource| {
        let (request, _) = fetch_of(&open(service, &adapter, resource));
        slides_of(&deliver(service, &adapter, request, &chunks))
    };
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(vec![PageFormat::Office(OfficeFormat::Pptx)]);
    assert_eq!(asks(&mut service, file("deck.pptx")), None, "no view shows the pages");
    service.lay_out_documents(PageFormat::all().collect());
    assert_eq!(asks(&mut service, of_a_run), None, "it is no file of this computer");

    let leaves: [(&str, Command); 5] = [
        ("another file", Command::Open { window: WINDOW, resource: file("notes.md") }),
        ("the same again", Command::Open { window: WINDOW, resource: file("deck.pptx") }),
        ("back", Command::Back { window: WINDOW }),
        ("closed", Command::Close { window: WINDOW }),
        ("the window goes", Command::CloseWindow { window: WINDOW }),
    ];
    for (how, leaves) in leaves {
        let job = asks(&mut service, file("deck.pptx")).unwrap();
        assert!(!job.cancel.is_cancelled());
        let left = service.apply(leaves, &adapter).unwrap();
        assert!(job.cancel.is_cancelled(), "{how}");
        assert!(left.effects.contains(&Effect::CancelConversion { window: WINDOW, request: job.request }), "{how}");
        let pages = DrawnSlides::of(b"%PDF-1.7 slides".to_vec());
        let late = Command::SlidesDrawn { window: WINDOW, request: job.request, pages };
        assert_eq!(service.apply(late, &adapter).unwrap(), Outcome::default(), "{how}");
    }
    assert_eq!(DrawnSlides::of(b"<html>".to_vec()), None);
}

#[test]
fn a_recording_is_played_by_the_view_and_read_only_where_there_is_one() {
    let adapter = Adapter::default();
    let film = artifact("job_1", "art_job_1_0_eeeeeeee");
    let chunks = serve_artifact(&adapter, &film, "demo.MP4", b"\0\0\0\x18ftypmp42", 1);
    let digest = Sha256Digest::hash_bytes(b"\0\0\0\x18ftypmp42");
    let mut service = service_in_workspace(&adapter);
    let opened = open(&mut service, &adapter, film.clone());
    assert_eq!((opened.effects, status(&service)), (Vec::new(), PreviewStatus::Unsupported), "no view plays it");

    service.lay_out_documents(PageFormat::all().collect());
    let opened = open(&mut service, &adapter, film.clone());
    deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
    let played = |service: &PreviewService| match status(service) {
        PreviewStatus::Ready(ReadyPreview {
            kind: ContentKind::Recording { format: MediaFormat::Mp4 },
            body: PreviewBody::Web { target: NativeTarget::Document { digest, format, .. }, .. },
            ..
        }) => Some((digest, format)),
        _ => None,
    };
    assert_eq!(played(&service), Some((digest, Some(PageFormat::Media(MediaFormat::Mp4)))));
    assert!(service.document(&digest).is_some(), "the player loads it");
    // The system does not know what it is written in. There is no text to show instead.
    let failed = Command::LayoutEnded { window: WINDOW, source_digest: digest, is_drawn: false };
    assert!(service.apply(failed, &adapter).unwrap().effects.is_empty());
    assert_eq!(status(&service), PreviewStatus::Unsupported);
}

/// A menu over a player leaves it as it is. Whoever goes to another page or chat has stopped it: nothing is held of
/// it any more, and it is read again on the way back.
#[test]
fn a_recording_is_over_once_its_page_is_left_and_there_again_on_the_way_back() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(PageFormat::all().collect());
    let page = |shown| Command::ShowPage { window: WINDOW, shown };
    let region = |shown| Command::ShowRegion { window: WINDOW, shown };
    let place = || Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() };
    let recordings: [(&str, &[u8]); 2] =
        [("demo.mp4", b"\0\0\0\x18ftypmp42"), ("spin.gif", b"GIF89a\x01\0\x01\0\x80\0\0")];
    for (name, bytes) in recordings {
        let file = artifact("job_1", &format!("art_job_1_0_{}", name.replace('.', "0")));
        let chunks = serve_artifact(&adapter, &file, name, bytes, 1);
        let digest = Sha256Digest::hash_bytes(bytes);
        let held = |service: &PreviewService| {
            let pane = service.pane(WINDOW).unwrap();
            (pane.native.placement.is_some(), service.document(&digest).is_some())
        };
        let opened = open(&mut service, &adapter, file.clone());
        deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
        service.apply(place(), &adapter).unwrap();
        service.apply(region(false), &adapter).unwrap();
        assert_eq!(held(&service), (true, true), "{name}: a menu covers it");
        service.apply(region(true), &adapter).unwrap();
        assert!(service.apply(page(true), &adapter).unwrap().effects.is_empty(), "{name}: it was not left");

        let left = service.apply(page(false), &adapter).unwrap();
        assert_eq!(left.effects, [Effect::HideNative { window: WINDOW }], "{name}");
        assert_eq!((held(&service), service.has_native_views()), ((false, false), false), "{name}");
        assert_eq!(service.page_is_shown(WINDOW), Some(false));
        // What the view that is gone still had to say, and where the layout has its place, brings nothing back.
        let late = Command::LayoutEnded { window: WINDOW, source_digest: digest, is_drawn: false };
        service.apply(late, &adapter).unwrap();
        assert!(!service.wants_place(WINDOW, bounds()));
        service.apply(place(), &adapter).unwrap();
        assert_eq!(held(&service), (false, false), "{name}");
        let pane = service.pane(WINDOW).unwrap();
        assert_eq!(
            (pane.current().unwrap().resource.clone(), pane.laying_out),
            (file.clone(), None),
            "{name} is still open"
        );

        let back = service.apply(page(true), &adapter).unwrap();
        // It is left once more before all of it was read.
        service.apply(page(false), &adapter).unwrap();
        deliver(&mut service, &adapter, fetch_of(&back).0, &chunks);
        assert_eq!(held(&service), (false, false), "{name}: read for nobody");
        let back = service.apply(page(true), &adapter).unwrap();
        deliver(&mut service, &adapter, fetch_of(&back).0, &chunks);
        service.apply(place(), &adapter).unwrap();
        assert_eq!(held(&service), (true, true), "{name} is there again");
    }

    // Where the user reads in a document is kept.
    let plan = artifact("job_1", "art_job_1_0_eeeeeeee");
    let chunks = office_document(&adapter, &plan, b"PK\x03\x04docx-bytes");
    let opened = open(&mut service, &adapter, plan);
    deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
    service.apply(place(), &adapter).unwrap();
    service.apply(page(false), &adapter).unwrap();
    assert!(service.pane(WINDOW).unwrap().native.placement.is_some());
    assert!(service.apply(page(true), &adapter).unwrap().effects.is_empty(), "nothing is read again");
}

/// A time is told to the view once, and not before there is something to play. Whoever goes on to something else is not
/// played to later.
#[test]
fn a_time_waits_until_the_recording_is_there_and_goes_with_it() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(PageFormat::all().collect());
    let bytes = b"\0\0\0\x18ftypmp42";
    let film = artifact("job_1", "art_job_1_0_eeeeeeee");
    let chunks = serve_artifact(&adapter, &film, "demo.mp4", bytes, 1);
    let page = |shown| Command::ShowPage { window: WINDOW, shown };
    let press = |seconds| Command::PlayFrom { window: WINDOW, seconds };
    let laid_out =
        |is_drawn| Command::LayoutEnded { window: WINDOW, source_digest: Sha256Digest::hash_bytes(bytes), is_drawn };
    let played = |outcome: Outcome| {
        let told = outcome.effects.into_iter().filter_map(|effect| match effect {
            Effect::PlayFrom { window: WINDOW, seconds } => Some(seconds),
            _ => None,
        });
        told.collect::<Vec<_>>()
    };
    let none = Vec::<u32>::new();
    assert!(!service.has_recording(WINDOW));
    assert_eq!(played(service.apply(press(5), &adapter).unwrap()), none, "nothing is open");

    // It is pressed while all of it is still on its way, once more, and then again where it was.
    let opened = open(&mut service, &adapter, film.clone());
    assert!(service.has_recording(WINDOW));
    assert_eq!(played(service.apply(press(5), &adapter).unwrap()), none);
    assert_eq!(played(deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks)), none);
    assert_eq!(played(service.apply(press(750), &adapter).unwrap()), none);
    assert_eq!(played(service.apply(laid_out(true), &adapter).unwrap()), [750], "the last one counts");
    assert_eq!(played(service.apply(laid_out(true), &adapter).unwrap()), none, "it is told once");
    assert_eq!(played(service.apply(press(750), &adapter).unwrap()), [750]);

    // On the way back it is read again first.
    service.apply(page(false), &adapter).unwrap();
    assert!(service.has_recording(WINDOW), "a press goes back to it");
    assert_eq!(played(service.apply(press(9), &adapter).unwrap()), none);
    let back = service.apply(page(true), &adapter).unwrap();
    deliver(&mut service, &adapter, fetch_of(&back).0, &chunks);
    assert_eq!(played(service.apply(laid_out(true), &adapter).unwrap()), [9]);

    // Left before it was there, or another file by then: nothing begins to play by itself.
    for left in [true, false] {
        service.apply(page(false), &adapter).unwrap();
        let back = service.apply(page(true), &adapter).unwrap();
        service.apply(press(20), &adapter).unwrap();
        let mut read = fetch_of(&back).0;
        if left {
            // What is on its way goes on: there is no other read.
            service.apply(page(false), &adapter).unwrap();
            service.apply(page(true), &adapter).unwrap();
        } else {
            deliver(&mut service, &adapter, read, &chunks);
            read = fetch_of(&open(&mut service, &adapter, film.clone())).0;
        }
        deliver(&mut service, &adapter, read, &chunks);
        assert_eq!(played(service.apply(laid_out(true), &adapter).unwrap()), none, "left: {left}");
    }

    // One the system cannot play has no place to go to.
    service.apply(page(false), &adapter).unwrap();
    let back = service.apply(page(true), &adapter).unwrap();
    service.apply(press(20), &adapter).unwrap();
    deliver(&mut service, &adapter, fetch_of(&back).0, &chunks);
    assert_eq!(played(service.apply(laid_out(false), &adapter).unwrap()), none);
    assert!(!service.has_recording(WINDOW));
    // Neither has a picture that moves, which has the same view.
    let bytes = b"GIF89a\x01\0\x01\0\x80\0\0";
    let picture = artifact("job_1", "art_job_1_0_ffffffff");
    let chunks = serve_artifact(&adapter, &picture, "spin.gif", bytes, 1);
    let opened = open(&mut service, &adapter, picture);
    deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
    assert!(!service.has_recording(WINDOW));
}

#[test]
fn a_picture_that_moves_or_is_drawn_is_shown_by_the_view() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let drawing = b"<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'/>";
    let moving = b"GIF89a\x01\0\x01\0\x80\0\0";
    let files: [(&str, &[u8], MediaFormat); 2] =
        [("logo.svg", drawing, MediaFormat::Svg), ("spin.gif", moving, MediaFormat::Gif)];
    for (name, bytes, format) in files {
        let picture = artifact("job_1", &format!("art_job_1_0_{}", name.replace('.', "0")));
        let chunks = serve_artifact(&adapter, &picture, name, bytes, 1);
        let show = |service: &mut PreviewService| {
            let opened = open(service, &adapter, picture.clone());
            deliver(service, &adapter, fetch_of(&opened).0, &chunks);
            status(service)
        };
        // The picture one that moves begins with is decoded, and of a drawing its words are told.
        let is_there = |shown: PreviewStatus| {
            let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Image { picture, .. }, .. }) = shown else {
                return false;
            };
            matches!((format, picture), (MediaFormat::Gif, PictureState::Decoding(_)) | (_, PictureState::NotDecoded))
        };
        service.lay_out_documents(Vec::new());
        assert!(is_there(show(&mut service)), "{name}: no page shows it");
        service.lay_out_documents(PageFormat::all().collect());
        let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Web { target, .. }, .. }) = show(&mut service)
        else {
            panic!("{name} is not in the view")
        };
        let NativeTarget::Document { digest, format: shown, .. } = target else { panic!() };
        assert_eq!(shown, Some(PageFormat::Media(format)));
        // It can be copied while it is seen.
        assert_eq!(service.picture(WINDOW), None, "{name}: the view has nothing of it yet");
        let ended = |is_drawn| Command::LayoutEnded { window: WINDOW, source_digest: digest, is_drawn };
        service.apply(ended(true), &adapter).unwrap();
        assert_eq!(service.picture(WINDOW), Some(PanePicture::OnPage(Arc::from(bytes))), "{name}");
        service.apply(ended(false), &adapter).unwrap();
        assert!(is_there(status(&service)), "{name}: the view could not show it");
        assert_eq!(service.picture(WINDOW), None, "{name}: only words are seen, or nothing yet");
    }

    // AVIF uses the platform media view when available, and reports Unsupported otherwise.
    let avif = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00avifmif1miaf";
    let picture = artifact("job_1", "art_job_1_0_photo0avif");
    let chunks = serve_artifact(&adapter, &picture, "photo.avif", avif, 1);
    service.lay_out_documents(Vec::new());
    let opened = open(&mut service, &adapter, picture.clone());
    deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
    assert_eq!(status(&service), PreviewStatus::Unsupported);

    service.lay_out_documents(PageFormat::all().collect());
    let opened = open(&mut service, &adapter, picture);
    deliver(&mut service, &adapter, fetch_of(&opened).0, &chunks);
    let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Web { target, .. }, .. }) = status(&service) else {
        panic!("AVIF must use the platform view when laid_out includes it")
    };
    let NativeTarget::Document { digest, format: shown, .. } = target else { panic!() };
    assert_eq!(shown, Some(PageFormat::Media(MediaFormat::Avif)));
    service.apply(Command::LayoutEnded { window: WINDOW, source_digest: digest, is_drawn: false }, &adapter).unwrap();
    assert_eq!(status(&service), PreviewStatus::Unsupported);
}

#[test]
fn leaving_a_fetch_cancels_its_token_and_unrecorded_text_sets_an_excerpt_limit() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let resource = file("big.log");
    adapter.serve(Entry {
        resource: resource.clone(),
        location: Some(ResolvedLocation { root: root(), real_path: format!("{}/big.log", root().as_str()) }),
        plan: ReadPlan::Bytes { facts: facts("big.log"), integrity: ExpectedIntegrity::default() },
        owner: None,
    });
    let opened = open(&mut service, &adapter, resource);
    let (_, check) = fetch_of(&opened).0;
    assert_eq!(check.excerpt_limit(), Some(MAX_TEXT_PREVIEW_BYTES as u64));
    assert_eq!(check.read_limit(), ReadLimit::ByResolvedName { text_excerpt: Some(MAX_TEXT_PREVIEW_BYTES as u64) });
    assert!(!check.cancel().is_cancelled());
    service.apply(Command::Close { window: WINDOW }, &adapter).unwrap();
    assert!(check.cancel().is_cancelled());
    assert_eq!(
        check.check_part(ReadPart { chunks: vec![b"hello".to_vec()], more: false, ..ReadPart::default() }).unwrap(),
        None
    );
}

#[test]
fn workspace_file_classification_follows_resolved_target_name() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let link = file("latest");
    adapter.serve(Entry {
        resource: link.clone(),
        location: Some(ResolvedLocation { root: root(), real_path: format!("{}/latest", root().as_str()) }),
        plan: ReadPlan::Bytes { facts: facts("latest"), integrity: ExpectedIntegrity::default() },
        owner: None,
    });
    let opened = open(&mut service, &adapter, link);
    let ((request, check), _) = fetch_of(&opened);
    let checked = check
        .check_part(ReadPart {
            chunks: vec![b"# Notes\n".to_vec()],
            more: false,
            resolved_name: Some(String::from("notes.md")),
            file_revision: None,
        })
        .unwrap()
        .unwrap();
    assert!(checked.is_markdown());
    service.apply(Command::ReadEnded { window: WINDOW, request, read: Ok(checked) }, &adapter).unwrap();
    let PreviewStatus::Ready(ready) = status(&service) else { panic!("expected ready") };
    assert_eq!(ready.kind, ContentKind::MarkdownDoc);
}

#[test]
fn a_document_keeps_its_size_until_another_one_is_opened() {
    let adapter = Adapter::default();
    let (plan, next) = (artifact("job_1", "art_job_1_0_eeeeeeee"), artifact("job_1", "art_job_1_1_ffffffff"));
    let chunks = [&plan, &next].map(|of| office_document(&adapter, of, b"PK\x03\x04docx-bytes"));
    let mut service = service_in_workspace(&adapter);
    service.lay_out_documents(vec![PageFormat::Office(OfficeFormat::Docx)]);
    let show = |service: &mut PreviewService, outcome: Outcome, chunks: &[Vec<u8>]| {
        deliver(service, &adapter, fetch_of(&outcome).0, chunks);
        let place = Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() };
        service.apply(place, &adapter).unwrap();
        let pane = service.pane(WINDOW).unwrap();
        assert_eq!(pane.native.placement.unwrap().zoom, pane.zoom);
        pane.zoom
    };
    let opened = open(&mut service, &adapter, plan.clone());
    assert_eq!(show(&mut service, opened, &chunks[0]), PageZoom::FitWidth);
    service.apply(Command::Zoom { window: WINDOW, zoom: PageZoom::Percent(150) }, &adapter).unwrap();
    assert_eq!(service.pane(WINDOW).unwrap().native.placement.unwrap().zoom, PageZoom::Percent(150));
    // It was written anew and is read again.
    let again = open(&mut service, &adapter, plan);
    assert_eq!(show(&mut service, again, &chunks[0]), PageZoom::Percent(150));
    let opened = open(&mut service, &adapter, next);
    assert_eq!(show(&mut service, opened, &chunks[1]), PageZoom::FitWidth);
    service.apply(Command::Zoom { window: WINDOW, zoom: PageZoom::Percent(50) }, &adapter).unwrap();
    let back = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
    assert_eq!(show(&mut service, back, &chunks[0]), PageZoom::FitWidth);
}

#[test]
fn a_document_grows_and_shrinks_by_the_sizes_there_are() {
    let mut zoom = PageZoom::default();
    assert_eq!((zoom.larger(), zoom.smaller()), (Some(PageZoom::Percent(110)), Some(PageZoom::Percent(90))));
    let mut seen = Vec::new();
    while let Some(larger) = zoom.larger() {
        zoom = larger;
        seen.push(zoom);
    }
    assert_eq!(seen, [110, 125, 150, 175, 200, 250, 300].map(PageZoom::Percent));
    while let Some(smaller) = zoom.smaller() {
        zoom = smaller;
    }
    assert_eq!(zoom, PageZoom::Percent(50));
}

fn html_report(adapter: &Adapter) -> (PreviewResourceRef, Vec<Vec<u8>>) {
    let report = artifact("job_1", "art_job_1_0_12121212");
    let chunks = serve_artifact(adapter, &report, "report.html", b"<h1>report</h1>", 1);
    (report, chunks)
}

fn bounds() -> NativeBounds {
    NativeBounds { x: 640, y: 48, width: 480, height: 600 }
}

fn shown_native(outcome: &Outcome) -> Option<ActiveNativePlacement> {
    outcome.effects.iter().find_map(|effect| match effect {
        Effect::ShowNative { placement, .. } => Some(placement.clone()),
        _ => None,
    })
}

#[test]
fn covering_window_ui_hides_the_native_view_and_restores_focus() {
    let adapter = Adapter::default();
    let (report, chunks) = html_report(&adapter);
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    deliver(&mut service, &adapter, request, &chunks);

    let placed = service
        .apply(Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() }, &adapter)
        .unwrap();
    let placement = shown_native(&placed).unwrap();
    assert_eq!(placement.profile, WebSurfaceProfile::HtmlPreviewSandbox);
    assert_eq!(
        placement.target,
        NativeTarget::Document { resource: report, digest: Sha256Digest::hash_bytes(b"<h1>report</h1>"), format: None }
    );

    let focus = A11yNodeKey::new("workspace/preview-surface").unwrap();
    let modal = Command::OpenOverlay { window: WINDOW, overlay: OverlayKind::Modal, focus: Some(focus.clone()) };
    assert_eq!(service.apply(modal, &adapter).unwrap().effects, [Effect::HideNative { window: WINDOW }]);
    assert_eq!(service.pane(WINDOW).unwrap().native.occlusion, OcclusionState::Occluded);
    let palette = Command::OpenOverlay { window: WINDOW, overlay: OverlayKind::CommandPalette, focus: None };
    assert!(service.apply(palette, &adapter).unwrap().effects.is_empty());
    let closed = service
        .apply(Command::CloseOverlay { window: WINDOW, overlay: OverlayKind::CommandPalette }, &adapter)
        .unwrap();
    assert!(closed.effects.is_empty() && closed.restore_focus.is_none(), "still covered by the modal");
    let closed =
        service.apply(Command::CloseOverlay { window: WINDOW, overlay: OverlayKind::Modal }, &adapter).unwrap();
    assert_eq!(shown_native(&closed), Some(placement.clone()));
    assert_eq!(closed.restore_focus, Some(focus.clone()));

    let settings = Command::SetMode { window: WINDOW, mode: SurfaceMode::Settings, focus: Some(focus.clone()) };
    assert_eq!(service.apply(settings, &adapter).unwrap().effects, [Effect::HideNative { window: WINDOW }]);
    assert_eq!(service.pane(WINDOW).unwrap().native.occlusion, OcclusionState::Hidden);
    let chat =
        service.apply(Command::SetMode { window: WINDOW, mode: SurfaceMode::Chat, focus: None }, &adapter).unwrap();
    assert_eq!(shown_native(&chat), Some(placement.clone()));
    assert_eq!(chat.restore_focus, Some(focus));

    // Another page of the same mode, or a picker over the page.
    let region = |shown| Command::ShowRegion { window: WINDOW, shown };
    assert!(service.shows_region(WINDOW), "a window that never said otherwise draws it");
    assert_eq!(service.apply(region(false), &adapter).unwrap().effects, [Effect::HideNative { window: WINDOW }]);
    assert_eq!(service.pane(WINDOW).unwrap().native.occlusion, OcclusionState::Hidden);
    assert!(!service.shows_region(WINDOW) && service.apply(region(false), &adapter).unwrap().effects.is_empty());
    assert_eq!(shown_native(&service.apply(region(true), &adapter).unwrap()), Some(placement));

    let minimized = service.apply(Command::SetMinimized { window: WINDOW, minimized: true }, &adapter).unwrap();
    assert_eq!(minimized.effects, [Effect::HideNative { window: WINDOW }]);
    let closed = service.apply(Command::CloseWindow { window: WINDOW }, &adapter).unwrap();
    assert!(closed.effects.is_empty(), "already hidden");
    assert!(service.pane(WINDOW).is_none());
}

#[test]
fn verified_bytes_are_handed_to_a_view_only_while_a_pane_shows_them() {
    let adapter = Adapter::default();
    let (report, chunks) = html_report(&adapter);
    let digest = Sha256Digest::hash_bytes(b"<h1>report</h1>");
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    assert_eq!(service.document(&digest), None, "nothing is handed out before it is checked");
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!(service.document(&digest).as_deref(), Some(b"<h1>report</h1>".as_slice()));
    let modal = Command::OpenOverlay { window: WINDOW, overlay: OverlayKind::Modal, focus: None };
    service.apply(modal, &adapter).unwrap();
    assert!(service.document(&digest).is_some(), "a covered view is still there");

    adapter.revoke(&report);
    service.apply(Command::Reauthorise, &adapter).unwrap();
    assert_eq!(service.document(&digest), None, "a refused entry leaves no bytes behind");

    // Bytes that are not the recorded ones never become a document.
    let forged = artifact("job_1", "art_job_1_1_34343434");
    let mut chunks = serve_artifact(&adapter, &forged, "forged.html", b"<h1>report</h1>", 1);
    let (request, _) = fetch_of(&open(&mut service, &adapter, forged));
    chunks[0][0] ^= 1;
    deliver(&mut service, &adapter, request, &chunks);
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);
    assert_eq!(service.document(&digest), None);
    assert_eq!(service.document(&Sha256Digest::hash_bytes(&chunks.concat())), None);
}

#[test]
fn a_document_being_converted_keeps_its_bytes_until_its_pages_are_there_or_it_is_left() {
    let adapter = Adapter::default();
    let deck = artifact("job_1", "art_job_1_0_56565656");
    let chunks = office_document(&adapter, &deck, b"deck-bytes");
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, deck));
    let job = conversion_of(&deliver(&mut service, &adapter, request, &chunks));
    assert_eq!(service.document(&job.source_digest).as_deref(), Some(b"deck-bytes".as_slice()));
    service.apply(Command::OfficeFailed { window: WINDOW, request: job.request }, &adapter).unwrap();
    assert_eq!(service.document(&job.source_digest), None);
}

/// A real PNG of more than one colour.
const PICTURE: &[u8] = include_bytes!("../samples/pillow-rgb.png");

fn decode_of(outcome: &Outcome) -> PictureJob {
    let job = outcome.effects.iter().find_map(|effect| match effect {
        Effect::DecodePicture(job) => Some(job.clone()),
        _ => None,
    });
    job.unwrap_or_else(|| panic!("no picture to decode in {outcome:?}"))
}

fn picture(service: &PreviewService) -> PictureState {
    match status(service) {
        PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Image { picture, .. }, .. }) => picture,
        other => panic!("{other:?}"),
    }
}

/// What an adapter answers to `job`.
fn answer(job: &PictureJob, picture: Option<Picture>) -> Command {
    let (window, request, source_digest) = (job.window, job.request, job.source_digest);
    Command::PictureDecoded { window, request, source_digest, picture }
}

#[test]
fn an_image_shows_its_facts_at_once_and_its_pixels_once_they_are_decoded() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let chunks = serve_file(&adapter, "chart.png", PICTURE);
    let (request, _) = fetch_of(&open(&mut service, &adapter, file("chart.png")));
    let job = decode_of(&deliver(&mut service, &adapter, request, &chunks));
    assert_eq!((job.window, job.source_digest), (WINDOW, Sha256Digest::hash_bytes(PICTURE)));
    assert_eq!(picture(&service), PictureState::Decoding(job.request));
    assert_eq!(service.picture(WINDOW), None);

    let source = service.documents().document(&job.source_digest).unwrap();
    let decoded = decode_picture(&job, &source).unwrap();
    service.apply(answer(&job, Some(decoded.clone())), &adapter).unwrap();
    assert_eq!(picture(&service), PictureState::Drawn(decoded.clone()));
    let colours: std::collections::BTreeSet<&[u8]> = decoded.rgba.chunks(4).collect();
    assert_eq!(((decoded.width, decoded.height), colours.len()), ((40, 24), 642));
    // An answer that comes twice changes nothing.
    service.apply(answer(&job, None), &adapter).unwrap();
    assert_eq!(picture(&service), PictureState::Drawn(decoded));
    assert!(!job.cancel.is_cancelled());
}

#[test]
fn pixels_of_an_entry_that_was_left_are_neither_waited_for_nor_shown() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let chunks = serve_file(&adapter, "chart.png", PICTURE);
    let broken = serve_file(&adapter, "cut.png", &PICTURE[..200]);
    serve_file(&adapter, "notes.txt", b"notes");
    let drawing = serve_file(&adapter, "drawing.svg", b"<svg viewBox='0 0 3 2'/>");
    let ready = |service: &mut PreviewService, path: &str, chunks: &[Vec<u8>]| {
        let (request, _) = fetch_of(&open(service, &adapter, file(path)));
        deliver(service, &adapter, request, chunks)
    };
    let decoded = |job: &PictureJob| decode_picture(job, PICTURE);
    let whole = |job: &PictureJob| {
        let job = PictureJob { cancel: CancellationToken::new(), ..job.clone() };
        decoded(&job).unwrap()
    };

    // Each of these takes the image off the pane while its pixels are on their way.
    let left: [(&str, Command); 5] = [
        ("another file", Command::Open { window: WINDOW, resource: file("notes.txt") }),
        ("a closed pane", Command::Close { window: WINDOW }),
        (
            "another account",
            Command::FenceChanged { account_epoch: AccountEpoch::new(2), engine_generation: EngineGeneration::new(1) },
        ),
        ("a closed folder", Command::WorkspaceChanged { window: WINDOW, workspace: None }),
        ("a closed window", Command::CloseWindow { window: WINDOW }),
    ];
    for (why, command) in left {
        let workspace = Command::WorkspaceChanged { window: WINDOW, workspace: Some(workspace()) };
        service.apply(workspace, &adapter).unwrap();
        let job = decode_of(&ready(&mut service, "chart.png", &chunks));
        service.apply(command, &adapter).unwrap();
        assert!(job.cancel.is_cancelled(), "{why}");
        assert_eq!(decoded(&job), None, "{why}: the decoder stops");
        assert_eq!(service.documents().document(&job.source_digest), None, "{why}");
        service.apply(answer(&job, Some(whole(&job))), &adapter).unwrap();
        let shown = service.pane(WINDOW).map(|pane| format!("{:?}", pane.status)).unwrap_or_default();
        assert!(!shown.contains("Picture {"), "{why}: {shown}");
    }

    // The bytes of a file that is cut have facts and no pixels, and nothing of the image before.
    let workspace = Command::WorkspaceChanged { window: WINDOW, workspace: Some(workspace()) };
    service.apply(workspace, &adapter).unwrap();
    let job = decode_of(&ready(&mut service, "chart.png", &chunks));
    service.apply(answer(&job, Some(whole(&job))), &adapter).unwrap();
    let job = decode_of(&ready(&mut service, "cut.png", &broken));
    assert_eq!(picture(&service), PictureState::Decoding(job.request));
    service.apply(answer(&job, decode_picture(&job, &PICTURE[..200])), &adapter).unwrap();
    assert_eq!(picture(&service), PictureState::Unreadable);

    // Pixels decoded from other bytes are not those of this image.
    let job = decode_of(&ready(&mut service, "chart.png", &chunks));
    let other = PictureJob { source_digest: Sha256Digest::hash_bytes(b"other"), ..job.clone() };
    service.apply(answer(&other, Some(whole(&job))), &adapter).unwrap();
    assert_eq!(picture(&service), PictureState::Unreadable);

    // A drawing has words and no pixels to decode.
    let outcome = ready(&mut service, "drawing.svg", &drawing);
    assert_eq!((picture(&service), outcome.effects), (PictureState::NotDecoded, Vec::new()));
}

#[test]
fn losing_access_takes_the_native_view_down_in_the_same_command() {
    let adapter = Adapter::default();
    let (report, chunks) = html_report(&adapter);
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, report.clone()));
    deliver(&mut service, &adapter, request, &chunks);
    service
        .apply(Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() }, &adapter)
        .unwrap();

    adapter.revoke(&report);
    let outcome = service.apply(Command::Reauthorise, &adapter).unwrap();
    assert_eq!(outcome.effects, [Effect::HideNative { window: WINDOW }]);
    let pane = service.pane(WINDOW).unwrap();
    assert_eq!(pane.status, PreviewStatus::BlockedNotAuthorised);
    assert!(pane.native.placement.is_none());
    // The layout asking to place it again places nothing.
    let again = service
        .apply(Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() }, &adapter)
        .unwrap();
    assert!(again.effects.is_empty());
}

#[test]
fn an_mcp_app_view_is_live_in_its_own_sandbox() {
    let adapter = Adapter::default();
    let view_id = McpAppViewId::new("view_calendar").unwrap();
    let resource = PreviewResourceRef::McpAppView { view_id: view_id.clone() };
    adapter.serve(Entry {
        resource: resource.clone(),
        plan: ReadPlan::McpApp { view_id: view_id.clone() },
        location: None,
        owner: None,
    });
    let mut service = service();
    let opened = open(&mut service, &adapter, resource.clone());
    assert!(opened.effects.is_empty(), "a live view reads nothing");
    let placed = service
        .apply(Command::PlaceNative { window: WINDOW, mode: SurfaceMode::Chat, bounds: bounds() }, &adapter)
        .unwrap();
    let placement = shown_native(&placed).unwrap();
    assert_eq!(placement.profile, WebSurfaceProfile::McpAppSandbox);
    assert_eq!(placement.target, NativeTarget::McpApp { view_id: view_id.clone() });

    // An adapter answering for another view is refused.
    let wrong = McpAppViewId::new("view_other").unwrap();
    let mismatched = PreviewResourceRef::McpAppView { view_id: wrong.clone() };
    adapter.serve(Entry {
        resource: mismatched.clone(),
        plan: ReadPlan::McpApp { view_id },
        location: None,
        owner: None,
    });
    let outcome = open(&mut service, &adapter, mismatched);
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
    assert_eq!(outcome.effects, [Effect::HideNative { window: WINDOW }]);
}

#[test]
fn rich_blocks_render_in_the_networkless_preview_sandbox() {
    let adapter = Adapter::default();
    let block = PreviewResourceRef::RichBlock {
        message_id: MessageId::new("msg_1").unwrap(),
        part_id: PartId::new("prt_1").unwrap(),
    };
    let source = b"graph TD; A-->B";
    let integrity = ExpectedIntegrity {
        total_bytes: Some(source.len() as u64),
        final_digest: Some(Sha256Digest::hash_bytes(source)),
        chunk_digests: Vec::new(),
    };
    adapter.serve(Entry {
        resource: block.clone(),
        plan: ReadPlan::RichBlock { kind: RichBlockKind::Mermaid, integrity },
        location: None,
        owner: None,
    });
    let mut service = service();
    let (request, _) = fetch_of(&open(&mut service, &adapter, block));
    deliver(&mut service, &adapter, request, &[source.to_vec()]);
    let PreviewStatus::Ready(ready) = status(&service) else { panic!("not ready") };
    assert_eq!(ready.kind, ContentKind::RichBlock { kind: RichBlockKind::Mermaid });
    assert!(matches!(ready.body, PreviewBody::Web { profile: WebSurfaceProfile::HtmlPreviewSandbox, .. }));
}

#[test]
fn text_is_capped_at_a_character_boundary_and_binary_is_not_text() {
    let adapter = Adapter::default();
    let mut long = vec![b'a'; MAX_TEXT_PREVIEW_BYTES - 1];
    long.extend_from_slice("é tail".as_bytes());
    let (plan, _) = recorded("long.txt", &long, long.len());
    let real_path = format!("{}/long.txt", root().as_str());
    adapter.serve(Entry {
        resource: file("long.txt"),
        plan,
        location: Some(ResolvedLocation { root: root(), real_path }),
        owner: None,
    });
    let binary = serve_file(&adapter, "data.txt", b"ab\0cd");
    let mut service = service_in_workspace(&adapter);

    let (request, _) = fetch_of(&open(&mut service, &adapter, file("long.txt")));
    deliver(&mut service, &adapter, request, &[long.clone()]);
    let PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Text { text, truncated, .. }, content, .. }) =
        status(&service)
    else {
        panic!("not ready")
    };
    assert!(truncated);
    assert_eq!(text.len(), MAX_TEXT_PREVIEW_BYTES - 1);
    assert_eq!(content.unwrap().byte_len, long.len() as u64, "every byte is still verified");

    let (request, _) = fetch_of(&open(&mut service, &adapter, file("data.txt")));
    deliver(&mut service, &adapter, request, &binary);
    assert_eq!(status(&service), PreviewStatus::Unsupported);
}

#[test]
fn a_table_and_a_json_document_are_laid_out_as_what_they_are() {
    let adapter = Adapter::default();
    let mut service = service_in_workspace(&adapter);
    let mut laid = |name: &str, text: &[u8]| {
        let chunks = serve_file(&adapter, name, text);
        let (request, _) = fetch_of(&open(&mut service, &adapter, file(name)));
        deliver(&mut service, &adapter, request, &chunks);
        match status(&service) {
            PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Text { laid, .. }, .. }) => laid,
            other => panic!("{name}: {other:?}"),
        }
    };
    let columns = |laid: TextLayout| match laid {
        TextLayout::Table(table) => table.rows.iter().map(Vec::len).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(columns(laid("a.csv", b"a,b\n1,2")), [2, 2]);
    assert_eq!(columns(laid("a.TSV", b"a,b\tc\n1\t2")), [2, 2]);
    assert!(matches!(laid("a.json", b"[1, 2]"), TextLayout::Tree(tree) if tree.lines.len() == 3));
    assert_eq!(laid("b.json", b"{ a: 1 }"), TextLayout::NoJson);
    assert_eq!(laid("a.rs", b"[1, 2]"), TextLayout::Lines);
}

#[test]
fn oversized_and_unknown_resources_are_not_read() {
    let adapter = Adapter::default();
    let huge = artifact("job_1", "art_job_1_0_99999999");
    let integrity = ExpectedIntegrity { total_bytes: Some(MAX_PREVIEW_BYTES + 1), ..ExpectedIntegrity::default() };
    adapter.serve(Entry {
        resource: huge.clone(),
        plan: ReadPlan::Bytes { facts: facts("dump.txt"), integrity },
        location: None,
        owner: Some(AccountEpoch::new(1)),
    });
    let opaque = artifact("job_1", "art_job_1_1_88888888");
    adapter.serve(Entry {
        resource: opaque.clone(),
        plan: ReadPlan::Bytes { facts: facts("blob.bin"), integrity: ExpectedIntegrity::default() },
        location: None,
        owner: Some(AccountEpoch::new(1)),
    });
    let mut service = service();
    assert!(open(&mut service, &adapter, huge).effects.is_empty());
    assert_eq!(status(&service), PreviewStatus::Failed(PreviewFailure::TooLarge));
    assert!(open(&mut service, &adapter, opaque).effects.is_empty());
    assert_eq!(status(&service), PreviewStatus::Unsupported);
}

#[test]
fn cancel_and_close_stop_the_read() {
    let adapter = Adapter::default();
    serve_file(&adapter, "a.txt", b"abc");
    let mut service = service_in_workspace(&adapter);
    let ((request, _), _) = fetch_of(&open(&mut service, &adapter, file("a.txt")));
    let cancelled = service.apply(Command::Cancel { window: WINDOW }, &adapter).unwrap();
    assert_eq!(cancelled.effects, [Effect::CancelFetch { window: WINDOW, request }]);
    assert_eq!(status(&service), PreviewStatus::Failed(PreviewFailure::Cancelled));
    let ((request, _), _) = fetch_of(&open(&mut service, &adapter, file("a.txt")));
    let closed = service.apply(Command::Close { window: WINDOW }, &adapter).unwrap();
    assert_eq!(closed.effects, [Effect::CancelFetch { window: WINDOW, request }]);
    let pane = service.pane(WINDOW).unwrap();
    assert!(pane.history.is_empty() && pane.status == PreviewStatus::Empty);
    assert_eq!(service.apply(Command::Back { window: WINDOW }, &adapter), Err(DomainError::NoHistory));
}

#[test]
fn history_keeps_every_entry_and_each_step_back_is_authorised_again() {
    const ENTRIES: usize = 100;
    let adapter = Adapter::default();
    for index in 0..ENTRIES {
        serve_file(&adapter, &format!("f{index}.txt"), b"x");
    }
    let mut service = service_in_workspace(&adapter);
    for index in 0..ENTRIES {
        open(&mut service, &adapter, file(&format!("f{index}.txt")));
    }
    let pane = service.pane(WINDOW).unwrap();
    assert_eq!(pane.history.len(), ENTRIES, "no entry is forgotten");
    assert_eq!(pane.history[0].resource, file("f0.txt"));
    assert_eq!(pane.cursor, Some(ENTRIES - 1));
    adapter.take_asked();

    for index in (0..ENTRIES - 1).rev() {
        let back = service.apply(Command::Back { window: WINDOW }, &adapter).unwrap();
        let entry = file(&format!("f{index}.txt"));
        assert_eq!(adapter.take_asked(), std::slice::from_ref(&entry), "step back to {index} asks again");
        assert_eq!(fetch_of(&back).1.resource, entry);
    }
    assert_eq!(service.pane(WINDOW).unwrap().cursor, Some(0));
    assert!(matches!(status(&service), PreviewStatus::Loading { .. }), "the first entry is read again");
    assert_eq!(service.apply(Command::Back { window: WINDOW }, &adapter), Err(DomainError::NoHistory));

    // The oldest entry is still refused once its access is gone.
    adapter.revoke(&file("f0.txt"));
    service.apply(Command::Reauthorise, &adapter).unwrap();
    assert_eq!(status(&service), PreviewStatus::BlockedNotAuthorised);
}

#[test]
fn classification_trusts_detection_over_claims_and_names() {
    let with = |name: &str, claimed: Option<&str>, detected: Option<&str>| {
        classify(&ContentFacts {
            name: name.to_owned(),
            claimed_media_type: claimed.map(str::to_owned),
            detected_media_type: detected.map(str::to_owned),
        })
    };
    assert_eq!(with("evil.html", Some("text/html"), Some("text/plain")), Some(ContentKind::PlainCodeOrDiff));
    assert_eq!(with("x.bin", None, Some("text/html; charset=utf-8")), Some(ContentKind::SandboxedHtml));
    assert_eq!(
        with("x", Some("text/html-evil"), None),
        Some(ContentKind::PlainCodeOrDiff),
        "a look-alike is never HTML"
    );
    assert_eq!(with("x.html", Some("application/x-unknown"), None), Some(ContentKind::SandboxedHtml));
    assert_eq!(with("REPORT.HTM", None, None), Some(ContentKind::SandboxedHtml));
    assert_eq!(with("a.pptx", None, None), Some(ContentKind::OfficeDocument { format: OfficeFormat::Pptx }));
    assert_eq!(
        with("a.pdf", Some("application/pdf"), None),
        Some(ContentKind::OfficeDocument { format: OfficeFormat::Pdf })
    );
    assert_eq!(with("notes.md", None, None), Some(ContentKind::MarkdownDoc));
    assert_eq!(with("src/main.rs", None, None), Some(ContentKind::PlainCodeOrDiff));
    assert_eq!(with(".hidden", None, None), None);
    let recording = |format| Some(ContentKind::Recording { format });
    assert_eq!(with("clip.M4V", None, None), recording(MediaFormat::Mp4));
    assert_eq!(with("clip", Some("video/quicktime"), None), recording(MediaFormat::Mov));
    assert_eq!(with("say.oga", None, None), recording(MediaFormat::Ogg));
    assert_eq!(with("say.wav", Some("audio/x-wav"), None), recording(MediaFormat::Wav));
    assert_eq!(with("clip.mp4", None, Some("text/plain")), Some(ContentKind::PlainCodeOrDiff));
    assert_eq!([with("a.gif", None, None), with("a.svg", None, None)], [Some(ContentKind::ImageMedia); 2]);
    for format in MediaFormat::ALL.into_iter().filter(|format| !format.is_picture()) {
        assert_eq!(with(&format!("a.{}", format.name()), None, None), recording(format));
        assert_eq!(recording(format).unwrap().carrier(), Carrier::Player);
    }
    assert_eq!(ContentKind::SandboxedHtml.carrier(), Carrier::Web(WebSurfaceProfile::HtmlPreviewSandbox));
    assert_eq!(
        ContentKind::RichBlock { kind: RichBlockKind::Chart }.carrier(),
        Carrier::Web(WebSurfaceProfile::HtmlPreviewSandbox)
    );
    assert_eq!(ContentKind::McpInteractiveApp.carrier(), Carrier::Web(WebSurfaceProfile::McpAppSandbox));
    assert_eq!(ContentKind::OfficeDocument { format: OfficeFormat::Xlsx }.carrier(), Carrier::OfficePages);
    assert_eq!(ContentKind::ImageMedia.carrier(), Carrier::Native);
}

#[test]
fn each_window_holds_at_most_one_native_view() {
    let fence = EpochFence {
        account_epoch: AccountEpoch::new(1),
        engine_generation: EngineGeneration::new(1),
        workspace_id: None,
    };
    let html = |id: &str| ActiveNativePlacement {
        profile: WebSurfaceProfile::HtmlPreviewSandbox,
        target: NativeTarget::Document {
            resource: artifact("job_1", id),
            digest: Sha256Digest::hash_bytes(id.as_bytes()),
            format: None,
        },
        mode: SurfaceMode::Chat,
        bounds: bounds(),
        zoom: PageZoom::default(),
        fence: fence.clone(),
    };
    let mut coordinator = NativePlacementCoordinator::default();
    coordinator.place(WINDOW, html("art_job_1_0_00000001")).unwrap();
    let view = coordinator.place(WINDOW, html("art_job_1_1_00000002")).unwrap();
    assert_eq!(view.placement, Some(html("art_job_1_1_00000002")), "the second replaces the first");
    let other = WindowId::new(2);
    coordinator.place(other, html("art_job_1_0_00000001")).unwrap();
    assert!(coordinator.view(WINDOW).is_visible() && coordinator.view(other).is_visible());
    coordinator.open_overlay(other, OverlayKind::Popover, None);
    assert!(coordinator.view(WINDOW).is_visible(), "an overlay in one window leaves the other alone");

    let wallet = ActiveNativePlacement { profile: WebSurfaceProfile::WalletSession, ..html("art_job_1_0_00000001") };
    assert_eq!(coordinator.place(WINDOW, wallet), Err(DomainError::UnsupportedProfile));
    let crossed = ActiveNativePlacement { profile: WebSurfaceProfile::McpAppSandbox, ..html("art_job_1_0_00000001") };
    assert_eq!(coordinator.place(WINDOW, crossed), Err(DomainError::UnsupportedProfile));
}

#[test]
fn relative_paths_and_containment() {
    assert!(WorkspaceRelativePath::parse("src/main.rs").is_ok());
    assert_eq!(WorkspaceRelativePath::parse("src\\lib.rs").unwrap().as_str(), "src/lib.rs");
    for bad in ["", "..", "a/../b", "/abs", "C:/x", "a\nb", "a/"] {
        assert_eq!(WorkspaceRelativePath::parse(bad), Err(DomainError::NotAuthorised), "{bad:?}");
    }
    assert!(lies_within(&root(), "/Users/a/repo/src/main.rs"));
    assert!(!lies_within(&root(), "/Users/a/repo"));
    assert!(!lies_within(&root(), "/Users/a/repository/x"));
    assert!(!lies_within(&root(), "/Users/a/repo/../b"));
    assert!(lies_within(&CanonicalDirectory::new("/").unwrap(), "/etc/hosts"));
}

#[test]
fn verifier_bounds_declared_and_hard_sizes() {
    let declared = ExpectedIntegrity { total_bytes: Some(3), ..ExpectedIntegrity::default() };
    let mut verifier = IntegrityVerifier::new(declared, MAX_PREVIEW_BYTES).unwrap();
    assert_eq!(verifier.accept(0, b"abcd"), Err(DomainError::IntegrityMismatch));
    let short = ExpectedIntegrity { total_bytes: Some(3), ..ExpectedIntegrity::default() };
    let mut verifier = IntegrityVerifier::new(short, MAX_PREVIEW_BYTES).unwrap();
    verifier.accept(0, b"ab").unwrap();
    assert_eq!(verifier.finish(), Err(DomainError::IntegrityMismatch));
    let mut capped = IntegrityVerifier::new(ExpectedIntegrity::default(), 4).unwrap();
    assert_eq!(capped.accept(0, b"12345"), Err(DomainError::TooLarge));
    let too_big = ExpectedIntegrity { total_bytes: Some(10), ..ExpectedIntegrity::default() };
    assert!(matches!(IntegrityVerifier::new(too_big, 4), Err(DomainError::TooLarge)));
}

/// Reader double: serves the bytes of one real path and refuses anything else.
struct Reader {
    real_path: String,
    chunks: Vec<Vec<u8>>,
}

impl PreviewReadPort for Reader {
    fn read_chunks(&self, grant: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError> {
        let location = grant.location.as_ref().ok_or(PreviewReadError::NotContained)?;
        if location.real_path != self.real_path {
            return Err(PreviewReadError::NotFound);
        }
        Ok(self.chunks.clone())
    }
}

#[test]
fn a_read_port_serves_only_the_granted_path_and_the_domain_still_verifies_its_bytes() {
    let adapter = Adapter::default();
    let chunks = serve_file(&adapter, "notes.md", b"notes for the reader");
    let mut service = service_in_workspace(&adapter);
    let (request, grant) = fetch_of(&open(&mut service, &adapter, file("notes.md")));
    let real_path = format!("{}/notes.md", root().as_str());
    let reader = Reader { real_path: real_path.clone(), chunks };
    let read = reader.read_chunks(&grant).unwrap();
    deliver(&mut service, &adapter, request, &read);
    assert_eq!(shown_text(&service).as_deref(), Some("notes for the reader"));

    // The same grant read by a reader that hands back other bytes is refused by the domain.
    let (request, grant) = fetch_of(&open(&mut service, &adapter, file("notes.md")));
    let lying = Reader { real_path, chunks: vec![b"evil".to_vec()] };
    deliver(&mut service, &adapter, request, &lying.read_chunks(&grant).unwrap());
    assert_eq!(status(&service), PreviewStatus::IntegrityMismatch);

    let elsewhere = Reader { real_path: String::from("/elsewhere/notes.md"), chunks: Vec::new() };
    assert_eq!(elsewhere.read_chunks(&grant), Err(PreviewReadError::NotFound));
    let ungranted = ReadGrant { location: None, ..grant };
    assert_eq!(elsewhere.read_chunks(&ungranted), Err(PreviewReadError::NotContained));
}

/// The adapter that looks a file up: it is granted, and `why` there is nothing to read of it.
struct Unread(Mutex<Option<PreviewReadError>>, Adapter);

impl Ports for Unread {
    fn authorise(&self, resource: &PreviewResourceRef, fence: &EpochFence) -> Result<AuthorisedResource, DomainError> {
        match *self.0.lock().unwrap() {
            Some(why) => Err(why.into()),
            None => self.1.authorise(resource, fence),
        }
    }
}

/// Why there is nothing to read is told whether it was found while the file was looked up or while it was
/// read. What was shown before goes at once, and the entry is read as soon as it can be.
#[test]
fn a_file_that_cannot_be_read_is_not_one_that_is_refused() {
    let reasons = [
        (PreviewReadError::NotFound, PreviewStatus::Failed(PreviewFailure::Gone)),
        (PreviewReadError::NoPermission, PreviewStatus::Failed(PreviewFailure::NoPermission)),
        (PreviewReadError::TooLarge, PreviewStatus::Failed(PreviewFailure::TooLarge)),
        (PreviewReadError::Io, PreviewStatus::Failed(PreviewFailure::FetchFailed)),
        (PreviewReadError::NotAFile, PreviewStatus::Unsupported),
        (PreviewReadError::NotContained, PreviewStatus::BlockedNotAuthorised),
    ];
    for (why, shown) in reasons {
        let adapter = Unread(Mutex::new(None), Adapter::default());
        let chunks = serve_file(&adapter.1, "notes.md", b"notes");
        let mut service = service_in_workspace(&adapter.1);
        let open = Command::Open { window: WINDOW, resource: file("notes.md") };
        let (request, _) = fetch_of(&service.apply(open.clone(), &adapter).unwrap());
        deliver(&mut service, &adapter.1, request, &chunks);
        assert_eq!(shown_text(&service).as_deref(), Some("notes"));

        *adapter.0.lock().unwrap() = Some(why);
        service.apply(Command::Reauthorise, &adapter).unwrap();
        assert_eq!(status(&service), shown, "{why:?} takes away what was shown");
        service.apply(open.clone(), &adapter).unwrap();
        assert_eq!(status(&service), shown, "{why:?}");
        *adapter.0.lock().unwrap() = None;
        let again = service.apply(Command::Reauthorise, &adapter).unwrap();
        let reads = again.effects.iter().any(|effect| matches!(effect, Effect::Fetch { .. }));
        let refused = matches!(why, PreviewReadError::NotFound | PreviewReadError::NoPermission)
            || shown == PreviewStatus::BlockedNotAuthorised;
        assert_eq!(reads, refused, "{why:?}");

        let ((request, _), _) = fetch_of(&service.apply(open, &adapter).unwrap());
        let failed = |request| Command::ReadEnded { window: WINDOW, request, read: Err(why.into()) };
        service.apply(failed(PreviewRequestId::new(u64::MAX)), &adapter).unwrap();
        assert!(matches!(status(&service), PreviewStatus::Loading { .. }), "an answer to another read");
        service.apply(failed(request), &adapter).unwrap();
        assert_eq!(status(&service), shown, "{why:?} while it was read");
    }
}

/// The files the released client shows as text (`renderers/registry.ts`), and what of them its own
/// "open files with" leaves to the system.
#[test]
fn every_text_file_of_the_released_client_is_one_here_and_opens_in_the_editor() {
    let code = "ts tsx js jsx mjs cjs py rb go rs java kt swift c h cc cpp hpp cs php scss less vue svelte zig lua \
                diff patch ini conf mdx json geojson txt log xml yml yaml toml css sh sql md markdown";
    for extension in code.split_whitespace() {
        let name = format!("src/a.{}", extension.to_uppercase());
        assert!(kind_of_extension(&name).is_some_and(ContentKind::is_text) && opens_in_editor(&name), "{name}");
    }
    for table in ["a.csv", "a.tsv", "a.tab"] {
        assert!(kind_of_extension(table).is_some_and(ContentKind::is_text) && !opens_in_editor(table), "{table}");
    }
    for other in ["a.svg", "a.png", "a.docx", "a.pdf", "a.html", "a.xhtml", "a.bin", "Makefile", ".env"] {
        assert!(!opens_in_editor(other), "{other}");
    }
    assert_eq!(kind_of_extension("a.xhtml"), Some(ContentKind::SandboxedHtml));
}

/// What the released client lists of what a chat wrote (`local-artifacts.ts`, `isDocument`).
#[test]
fn a_document_is_what_is_made_to_be_read_and_no_source_or_setting() {
    for name in "a.docx b.xlsx c.pptx d.pdf e.html f.png g.svg h.md i.csv j.TXT k.log".split_whitespace() {
        assert!(is_document(name), "{name}");
    }
    for name in ["a.rs", "b.json", "c.css", "d.yaml", "e.sh", "f.bin", "Makefile", ".md", ""] {
        assert!(!is_document(name), "{name}");
    }
}
