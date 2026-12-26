//! The two large parts of the application over the pinned files of an installation, whose servers are played here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{fs, process, thread};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::sidecar_wire::PinnedFileKey;
use codepuppy_platform::{FileFetch, FileFetchFailure, FileFetchPort};
use codepuppy_settings::runtimes::{RuntimeState, Runtimes};
use codepuppy_storage::resolve_data_layout;
use serde_json::json;

use super::*;

const OFFICE: &str = "libreoffice/darwin-arm64/26.8.3";
const MODEL: &str = "speech-model/any/sensevoice-2024-07-17-int8";

fn content(id: &str) -> String {
    format!("the archive of {id}")
}

type Answer = Result<String, FileFetchFailure>;

/// The servers of the files. While they are held, nothing arrives.
struct Servers {
    answer: Mutex<Answer>,
    is_held: AtomicBool,
}

impl FileFetchPort for Servers {
    fn fetch_file(&self, file: FileFetch<'_>, goes_on: &mut dyn FnMut(u64) -> bool) -> Answer {
        fs::write(file.into, "the first part").unwrap();
        while self.is_held.load(Ordering::SeqCst) {
            if !goes_on(1) {
                return Err(FileFetchFailure::Cancelled);
            }
            thread::sleep(Duration::from_millis(2));
        }
        let bytes = self.answer.lock().unwrap().clone()?;
        fs::write(file.into, &bytes).unwrap();
        goes_on(bytes.len() as u64);
        Ok("github.com".to_owned())
    }
}

/// An installation for `platform` and an empty data root, gone with the test.
struct Bench {
    folder: PathBuf,
    layout: ResolvedDataLayout,
    servers: Arc<Servers>,
    files: Arc<PinnedFiles>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}

impl Bench {
    fn new(name: &str, platform: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("cp-runtimes-{name}-{}", process::id()));
        fs::create_dir_all(folder.join("data")).unwrap();
        fs::create_dir_all(folder.join("app/connector-launchers")).unwrap();
        let folder = fs::canonicalize(folder).unwrap();
        let pinned = |id: &str, family: &str, target: &str, version: &str, file: &str| {
            json!({
                "id": id, "family": family, "target": target, "version": version,
                "originUrl": format!("https://github.com/someone/something/releases/download/v1/{file}"),
                "sha256": Sha256Digest::hash_bytes(content(id).as_bytes()).to_hex(), "bytes": content(id).len(),
                "provenanceUrl": "https://example.test",
            })
        };
        let files = json!({ "schemaVersion": 1, "files": [
            pinned("speech-model/any/silero-vad", "speech-model", "any", "silero-vad", "silero.onnx"),
            pinned("libreoffice/win32-x64/26.8.3", "libreoffice", "win32-x64", "26.8.3", "office.msi"),
            pinned(OFFICE, "libreoffice", "darwin-arm64", "26.8.3", "office.dmg"),
            pinned(MODEL, "speech-model", "any", "2024-07-17", "model.tar.bz2"),
        ] });
        let packed = json!({ "schemaVersion": 1, "platform": platform, "pinSet": "0".repeat(64), "files": {} });
        fs::write(folder.join("app/pinned-files.json"), files.to_string()).unwrap();
        fs::write(folder.join("app/connector-launchers/runtime.json"), packed.to_string()).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.join("data")).unwrap() };
        let layout = resolve_data_layout(&layout).unwrap();
        let servers = Arc::new(Servers { answer: Mutex::new(Ok(String::new())), is_held: AtomicBool::new(false) });
        let fetcher: Arc<dyn FileFetchPort> = servers.clone();
        let files = Arc::new(PinnedFiles::new(folder.join("app/pinned-files.json"), &layout, Some(fetcher)));
        Self { folder, layout, servers, files }
    }

    fn runtimes(&self) -> Arc<Runtimes> {
        let runtimes = Runtimes::new(Arc::new(PinnedRuntimes::of(&self.files, &self.folder.join("app"), &self.layout)));
        runtimes.look();
        runtimes
    }

    fn answers(&self, answer: Answer) {
        *self.servers.answer.lock().unwrap() = answer;
    }

    /// Has the office program `version` unpacked, made from the archive `sha256`.
    fn unpacks(&self, version: &str, sha256: &str) -> PathBuf {
        let documents = self.layout.root().join(relative_path(LayoutKey::DocumentRuntime));
        let place = documents.join("libreoffice/darwin-arm64").join(version);
        let program = place.join("LibreOffice/Contents/MacOS");
        fs::create_dir_all(&program).unwrap();
        fs::write(program.join("soffice"), "a program").unwrap();
        let made_from = json!({ "pinId": OFFICE, "pinSha256": sha256, "version": version });
        fs::write(place.join("document-runtime.json"), made_from.to_string()).unwrap();
        place
    }

    /// Every file below the data root.
    fn files(&self) -> Vec<String> {
        fn below(folder: &Path, found: &mut Vec<String>, root: &Path) {
            for entry in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap()) {
                if entry.file_type().unwrap().is_dir() {
                    below(&entry.path(), found, root);
                } else {
                    found.push(entry.path().strip_prefix(root).unwrap().to_str().unwrap().to_owned());
                }
            }
        }
        let mut found = Vec::new();
        below(self.layout.root(), &mut found, self.layout.root());
        found
    }
}

fn of(runtimes: &Runtimes, id: RuntimeId) -> (RuntimeState, u64) {
    let status = runtimes.statuses().into_iter().find(|status| status.id == id).unwrap();
    (status.state, status.bytes)
}

fn waits_for(what: &str, is_there: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !is_there() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Fetches `id` and gives back where it is once that ended.
fn fetched(runtimes: &Arc<Runtimes>, id: RuntimeId) -> (RuntimeState, u64) {
    assert!(runtimes.fetch(id));
    waits_for("the end of the fetch", || !matches!(of(runtimes, id).0, RuntimeState::Fetching(_)));
    of(runtimes, id)
}

#[test]
fn what_the_page_fetches_is_checked_and_lies_where_the_engine_looks_for_it() {
    let bench = Bench::new("fetched", "darwin-arm64");
    let runtimes = bench.runtimes();
    for (id, file, name) in [(RuntimeId::Documents, OFFICE, "office.dmg"), (RuntimeId::Speech, MODEL, "model.tar.bz2")]
    {
        let bytes = content(file).len() as u64;
        assert_eq!(of(&runtimes, id), (RuntimeState::Missing, bytes));
        // Neither another file nor a server that has none leaves anything behind.
        for (answer, failure) in [
            (Ok("x".repeat(content(file).len())), RuntimeFailure::OtherContent),
            (Err(FileFetchFailure::Status(503)), RuntimeFailure::Refused(503)),
            (Err(FileFetchFailure::Unreachable), RuntimeFailure::Unreachable),
            (Err(FileFetchFailure::TimedOut), RuntimeFailure::TimedOut),
            (Err(FileFetchFailure::Disk), RuntimeFailure::Disk),
        ] {
            bench.answers(answer);
            assert_eq!(fetched(&runtimes, id), (RuntimeState::Failed(failure), bytes));
            assert!(!bench.files().iter().any(|left| left.contains(file)), "{:?}", bench.files());
        }
        bench.answers(Ok(content(file)));
        assert_eq!(fetched(&runtimes, id), (RuntimeState::Ready, bytes));
        let place = Path::new(relative_path(LayoutKey::PinnedFiles)).join(file).join(name);
        assert!(bench.files().contains(&place.to_str().unwrap().to_owned()), "{:?}", bench.files());
    }
    // The next start of the application finds them, and asks nobody.
    bench.answers(Err(FileFetchFailure::Unreachable));
    let next = bench.runtimes();
    let ready = [RuntimeState::Ready, RuntimeState::Ready];
    assert_eq!([RuntimeId::Documents, RuntimeId::Speech].map(|id| of(&next, id).0), ready);
}

#[test]
fn a_fetch_the_user_gives_up_leaves_nothing_and_goes_on_for_an_engine_that_waits_for_it() {
    let bench = Bench::new("given-up", "darwin-arm64");
    let runtimes = bench.runtimes();
    let is = |wanted: RuntimeState| of(&runtimes, RuntimeId::Speech).0 == wanted;
    bench.answers(Ok(content(MODEL)));
    bench.servers.is_held.store(true, Ordering::SeqCst);
    assert!(runtimes.fetch(RuntimeId::Speech));
    waits_for("the first byte", || is(RuntimeState::Fetching(1)));
    assert!(runtimes.stop(RuntimeId::Speech));
    waits_for("the end of it", || is(RuntimeState::Missing));
    waits_for("nothing of it", || bench.files().is_empty());

    assert!(runtimes.fetch(RuntimeId::Speech));
    waits_for("the first byte", || is(RuntimeState::Fetching(1)));
    let hears = AtomicBool::new(false);
    thread::scope(|scope| {
        let engine = scope.spawn(|| {
            let key = PinnedFileKey::new(MODEL).unwrap();
            bench.files.ensure(&key, &|| true, &mut |_, _| hears.store(true, Ordering::SeqCst))
        });
        waits_for("the engine", || hears.load(Ordering::SeqCst));
        assert!(runtimes.stop(RuntimeId::Speech));
        waits_for("the end of it", || is(RuntimeState::Missing));
        bench.servers.is_held.store(false, Ordering::SeqCst);
        assert!(engine.join().unwrap().is_ok());
    });
    runtimes.look();
    assert!(is(RuntimeState::Ready));
}

#[test]
fn the_office_program_is_ready_once_it_was_unpacked_and_tried_out() {
    let bench = Bench::new("unpacked", "darwin-arm64");
    let declared = Sha256Digest::hash_bytes(content(OFFICE).as_bytes()).to_hex();
    let archive = content(OFFICE).len() as u64;
    let older = bench.unpacks("26.2.0", &"0".repeat(64));
    let runtimes = bench.runtimes();
    assert_eq!(of(&runtimes, RuntimeId::Documents), (RuntimeState::Outdated("26.2.0".to_owned()), archive));
    // One without its program is none.
    let place = bench.unpacks("26.8.3", &declared);
    fs::remove_file(place.join("LibreOffice/Contents/MacOS/soffice")).unwrap();
    fs::remove_dir_all(older).unwrap();
    assert_eq!(of(&bench.runtimes(), RuntimeId::Documents), (RuntimeState::Missing, archive));
    bench.unpacks("26.8.3", &declared);
    let record = fs::metadata(place.join("document-runtime.json")).unwrap().len();
    let unpacked = "a program".len() as u64 + record;
    let runtimes = bench.runtimes();
    assert_eq!(of(&runtimes, RuntimeId::Documents), (RuntimeState::Ready, unpacked));
    // What it takes on the disk is its archive and what was unpacked.
    bench.answers(Ok(content(OFFICE)));
    bench.files.ensure(&PinnedFileKey::new(OFFICE).unwrap(), &|| true, &mut |_, _| {}).unwrap();
    runtimes.look();
    assert_eq!(of(&runtimes, RuntimeId::Documents), (RuntimeState::Ready, archive + unpacked));
}

#[test]
fn an_installation_for_another_computer_has_no_office_program_and_one_without_a_list_has_nothing() {
    let bench = Bench::new("elsewhere", "win32-x64");
    let runtimes = bench.runtimes();
    assert_eq!(of(&runtimes, RuntimeId::Documents), (RuntimeState::Unsupported, 0));
    assert_eq!(of(&runtimes, RuntimeId::Speech).0, RuntimeState::Missing);
    fs::remove_file(bench.folder.join("app/pinned-files.json")).unwrap();
    assert_eq!(
        [RuntimeId::Documents, RuntimeId::Speech].map(|id| of(&bench.runtimes(), id).0),
        [RuntimeState::Unsupported, RuntimeState::Unsupported]
    );
}

#[test]
fn stop_all_drops_cached_measurements_so_cleared_runtimes_report_current_disk_state() {
    let bench = Bench::new("reset-measured", "darwin-arm64");
    let declared = Sha256Digest::hash_bytes(content(OFFICE).as_bytes()).to_hex();
    let place = bench.unpacks("26.8.3", &declared);
    let runtimes = bench.runtimes();
    let initial = of(&runtimes, RuntimeId::Documents);
    assert_eq!(initial.0, RuntimeState::Ready);

    // Clear the unpacked folder, reset via stop_all, and confirm look() reports Missing.
    fs::remove_dir_all(&place).unwrap();
    runtimes.stop_all();
    runtimes.look();
    assert_eq!(of(&runtimes, RuntimeId::Documents).0, RuntimeState::Missing);

    // Re-unpack with a larger payload and confirm the old cached byte count is not reused.
    let place2 = bench.unpacks("26.8.3", &declared);
    fs::write(place2.join("LibreOffice/Contents/MacOS/soffice"), "a much larger program binary").unwrap();
    runtimes.look();
    let refreshed = of(&runtimes, RuntimeId::Documents);
    assert_eq!(refreshed.0, RuntimeState::Ready);
    assert!(refreshed.1 > initial.1, "expected fresh byte count {} > {}", refreshed.1, initial.1);
}

#[test]
fn a_data_clear_waits_for_real_pinned_runtime_fetch_mid_write_and_aborts_if_stuck() {
    use std::sync::mpsc;

    use codepuppy_contracts::layout::EngineStorageRoots;
    use codepuppy_workspace::{ClearLevel, ClearPhase, ClearSubsystem};

    struct StuckMidWrite {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl FileFetchPort for StuckMidWrite {
        fn fetch_file(&self, file: FileFetch<'_>, _goes_on: &mut dyn FnMut(u64) -> bool) -> Answer {
            fs::write(file.into, "partial-bytes-mid-write").unwrap();
            if let Some(tx) = self.entered.lock().unwrap().take() {
                tx.send(()).ok();
            }
            // Ignores cancellation until the test releases it, proving clear must wait with a limit and abort.
            let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(10));
            Err(FileFetchFailure::Cancelled)
        }
    }

    let bench = Bench::new("clear-stuck-real-port", "darwin-arm64");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let stuck: Arc<dyn FileFetchPort> =
        Arc::new(StuckMidWrite { entered: Mutex::new(Some(entered_tx)), release: Mutex::new(release_rx) });
    let files = Arc::new(PinnedFiles::new(bench.folder.join("app/pinned-files.json"), &bench.layout, Some(stuck)));
    let port: Arc<dyn RuntimesPort> = Arc::new(PinnedRuntimes::of(&files, &bench.folder.join("app"), &bench.layout));

    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(bench.folder.join("data")).unwrap() };
    let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let mut env = crate::HostEnvironment::system(|_| None);
    env.runtimes = Some(port);
    let host = composed.desktop_host(crate::launch_config(None).unwrap(), env);
    let window = host.open_window(crate::Surface::Settings).window();

    host.look_at_runtimes().unwrap();
    host.flush_background();
    assert!(host.fetch_runtime(window, RuntimeId::Speech));
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("real PinnedFiles fetch entered mid-write");

    let begun = host.begin_clear(ClearLevel::Data, 150);
    let completed = begun.ok().and_then(|generation| {
        let _ = host.report_clear(generation, ClearSubsystem::EngineSidecars, true);
        let _ = host.report_clear(generation, ClearSubsystem::PackageStore, true);
        host.complete_clear(generation).ok()
    });
    let _ = release_tx.send(());
    assert!(
        files.stop_and_wait(Instant::now() + Duration::from_secs(5)),
        "released download thread must exit before test cleanup"
    );
    assert!(
        !matches!(completed, Some(ClearPhase::Completed { .. })),
        "data clear must not report Completed while real PinnedFiles thread is mid-write: {completed:?}"
    );
}

#[test]
fn a_data_clear_stops_and_drains_real_pinned_runtime_fetch_before_wiping() {
    use std::sync::mpsc;

    use codepuppy_contracts::layout::EngineStorageRoots;
    use codepuppy_workspace::{ClearLevel, ClearPhase, ClearSubsystem};

    struct MidWriteCancellable {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        exited: Arc<AtomicBool>,
    }

    impl FileFetchPort for MidWriteCancellable {
        fn fetch_file(&self, file: FileFetch<'_>, goes_on: &mut dyn FnMut(u64) -> bool) -> Answer {
            fs::write(file.into, "partial-bytes-mid-write").unwrap();
            if let Some(tx) = self.entered.lock().unwrap().take() {
                tx.send(()).ok();
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if !goes_on(16) {
                    // Simulate flush/cleanup before releasing WriteGate.
                    thread::sleep(Duration::from_millis(20));
                    self.exited.store(true, Ordering::SeqCst);
                    return Err(FileFetchFailure::Cancelled);
                }
                thread::sleep(Duration::from_millis(5));
            }
            self.exited.store(true, Ordering::SeqCst);
            Ok("github.com".to_owned())
        }
    }

    let bench = Bench::new("clear-drain-real-port", "darwin-arm64");
    let (entered_tx, entered_rx) = mpsc::channel();
    let exited = Arc::new(AtomicBool::new(false));
    let fetcher: Arc<dyn FileFetchPort> =
        Arc::new(MidWriteCancellable { entered: Mutex::new(Some(entered_tx)), exited: Arc::clone(&exited) });
    let files = Arc::new(PinnedFiles::new(bench.folder.join("app/pinned-files.json"), &bench.layout, Some(fetcher)));
    let port: Arc<dyn RuntimesPort> = Arc::new(PinnedRuntimes::of(&files, &bench.folder.join("app"), &bench.layout));

    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(bench.folder.join("data")).unwrap() };
    let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let mut env = crate::HostEnvironment::system(|_| None);
    env.runtimes = Some(port);
    let host = composed.desktop_host(crate::launch_config(None).unwrap(), env);
    let window = host.open_window(crate::Surface::Settings).window();

    host.look_at_runtimes().unwrap();
    host.flush_background();
    assert!(host.fetch_runtime(window, RuntimeId::Speech));
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("real PinnedFiles fetch entered mid-write");

    let generation = host.begin_clear(ClearLevel::Data, 5_000).unwrap();
    assert!(exited.load(Ordering::SeqCst), "begin_clear must wait until the real download thread exits");
    host.report_clear(generation, ClearSubsystem::EngineSidecars, true).unwrap();
    host.report_clear(generation, ClearSubsystem::PackageStore, true).unwrap();
    let done = host.complete_clear(generation).unwrap();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    assert!(bench.files().is_empty(), "wiped data root must contain no resurrected pinned files: {:?}", bench.files());
}
