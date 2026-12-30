//! A whole small installation on disk, with a source of files that answers what each test tells it to.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::{fs, process};

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::layout::{
    BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey, ResolvedDataLayout,
};
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_engine::sidecar_wire::{PackageManagerEnvironment, PinnedFileError, PinnedFileFailure, PinnedFileKey};
use codepuppy_platform::crypto::encode_base64;
use codepuppy_platform::proxy::{DirectDialer, EgressOutcome};
use codepuppy_platform::{FileFetch, FileFetchFailure, FileFetchPort, OsSecretSource};
use codepuppy_storage::resolve_data_layout;
use serde_json::{Value, json};

use super::super::computer::{ComputerDriver, DriverPlan};
use super::super::containers::DockerPlan;
use super::super::egress::EgressListener;
use super::super::services::Installed;
use super::*;
use crate::application::approval_desk::EgressDesk;

const PYTHON: &str = "python/darwin-arm64/3.12.16-20261124";
const MODEL: &str = "speech-model/any/tiny";
const GRAMMAR: &str = "speech-model/any/grammar";
const OF_WINDOWS: &str = "ffmpeg/windows-x64/9";
/// `pinnedRecipeSha256` of the released engine, for the recipe of the installation below and for none.
const RECIPE_SHA256: &str = "742daf9f44f9cea6409918f57d9ccaca304398847c74b34632a367c307df16f2";
const NO_RECIPE_SHA256: &str = "ebdaa4241eec5fa97ea3f0d6c49f5df2269fe8b9bd875ebc83227adef4ad40d4";

fn recipe() -> Value {
    json!([
        { "id": MODEL, "archive": "file", "entry": "tiny.onnx", "required": ["tiny.onnx"] },
        { "id": OF_WINDOWS, "archive": "file", "entry": "ffmpeg.exe", "required": [] },
    ])
}

fn content(id: &str) -> String {
    format!("what {id} is")
}

/// What a host hands out: the bytes, or why not.
type Answer = Result<String, FileFetchFailure>;

struct Sources {
    answers: Box<dyn Fn(&str) -> Answer + Send + Sync>,
    asked: Mutex<Vec<String>>,
    /// Holds every download until it is allowed on.
    held: Mutex<Option<mpsc::Receiver<()>>>,
}

impl FileFetchPort for Sources {
    fn fetch_file(&self, file: FileFetch<'_>, goes_on: &mut dyn FnMut(u64) -> bool) -> Answer {
        let host = file.url.as_str().split('/').nth(2).unwrap().to_owned();
        lock(&self.asked).push(host.clone());
        if let Some(held) = &*lock(&self.held) {
            while held.recv_timeout(Duration::from_millis(5)).is_err() {
                if !goes_on(1) {
                    return Err(FileFetchFailure::Cancelled);
                }
            }
        }
        let bytes = (self.answers)(&host)?;
        goes_on(bytes.len() as u64);
        fs::write(file.into, bytes).map_err(|_| FileFetchFailure::Disk)?;
        Ok(host)
    }
}

/// An installation and a data root, gone with the test.
struct Bench {
    folder: PathBuf,
    layout: ResolvedDataLayout,
    sources: Arc<Sources>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}

impl Bench {
    fn new(name: &str, answers: impl Fn(&str) -> Answer + Send + Sync + 'static) -> Self {
        let folder = std::env::temp_dir().join(format!("cp-launches-{name}-{}", process::id()));
        fs::create_dir_all(folder.join("data")).unwrap();
        let folder = fs::canonicalize(folder).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(folder.join("data")).unwrap() };
        let layout = resolve_data_layout(&layout).unwrap();
        let sources = Sources { answers: Box::new(answers), asked: Mutex::default(), held: Mutex::default() };
        let bench = Self { folder, layout, sources: Arc::new(sources) };
        let pinned = |id: &str, name: &str| {
            let mut parts = id.split('/');
            let [family, target, version] = [(); 3].map(|()| parts.next().unwrap());
            let version = version.split('-').next().unwrap();
            json!({
                "id": id, "family": family, "target": target, "version": version,
                "originUrl": format!("https://github.com/someone/something/releases/download/{name}"),
                "sha256": Sha256Digest::hash_bytes(content(id).as_bytes()).to_hex(), "bytes": content(id).len(),
                "provenanceUrl": "https://example.test",
            })
        };
        let files = json!({ "schemaVersion": 1, "files": [
            pinned(PYTHON, "20261124/cpython-3.12.16%2B20261124.tar.gz"),
            pinned(MODEL, "v1/tiny.onnx"),
            pinned(GRAMMAR, "v1/grammar.txt"),
            pinned(OF_WINDOWS, "v1/ffmpeg.exe"),
        ] });
        let launchers = ["uv/uv", "uv/uvx", "node/lib/node_modules/npm/bin/npm-cli.js"];
        for name in launchers {
            bench.put(&format!("connector-launchers/{name}"), name);
        }
        let digests = launchers.map(|name| (name, Sha256Digest::hash_bytes(name.as_bytes()).to_hex()));
        let packed = json!({
            "schemaVersion": 1, "platform": "darwin-arm64", "pinSet": "0".repeat(64), "form": "shared-node",
            "files": BTreeMap::from(digests),
        });
        bench.put("connector-launchers/runtime.json", &packed.to_string());
        bench.put("pinned-files.json", &files.to_string());
        let video = ["{codepuppyNode}", "{codepuppyResources}/video/server.js", "{workspace}", "{codepuppyCacheRoot}"];
        let word = ["{codepuppyResources}/python3", "{codepuppyResources}/server.py", "word", "{workspace}"];
        let declared = json!({ "formats": {
            "video": { "command": video, "environment": {}, "cwd": null, "recipe": recipe() },
            "word": { "command": word, "environment": {}, "cwd": null },
        } });
        bench.put("office-mcp/tools.json", &declared.to_string());
        bench
    }

    fn put(&self, name: &str, bytes: &str) {
        let path = self.engine().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn engine(&self) -> PathBuf {
        self.folder.join("engine")
    }

    fn files(&self) -> Arc<PinnedFiles> {
        let fetcher: Arc<dyn FileFetchPort> = Arc::clone(&self.sources) as _;
        Arc::new(PinnedFiles::new(self.engine().join("pinned-files.json"), &self.layout, Some(fetcher)))
    }

    fn launches(&self, proxied: Option<Proxied>) -> Launches {
        let (engine, files) = (self.engine(), self.files());
        let installed = Installed { node: &engine.join("node"), resources: &engine };
        let data_root = CanonicalDirectory::new(self.layout.root().to_str().unwrap()).unwrap();
        let tools = PackageManagerEnvironment::default();
        let services = Services::of(installed, &files, &data_root, Path::new("/home/user"), tools).unwrap();
        let plan = DriverPlan::of(engine, self.folder.join("driver"), None);
        let computer = ComputerDriver::new(plan, || true, None);
        let reach = LocalReach::new(DockerPlan::at(Vec::new(), Box::new(|| false), self.folder.clone()));
        Launches::new(files, Some(services), PathBuf::from("/home/user"), proxied, computer, reach)
    }

    /// A proxy for the first engine. It listens for as long as what decides about it is there.
    fn proxied(&self) -> (Arc<EgressDesk>, Proxied) {
        let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.layout.root()).unwrap() };
        let policy = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().policy;
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)));
        let desk = EgressDesk::new(
            policy,
            clock,
            Arc::new(SequentialIdMint::default()),
            Arc::new(DirectDialer::default()),
            [7; 16],
        );
        let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
        let port = desk.listen(&proxy, fence).unwrap();
        (desk, Proxied { proxy, port, fence })
    }

    fn runtime(&self) -> PathBuf {
        self.layout.path(LayoutKey::ConnectorRuntime).to_path_buf()
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.sources.asked))
    }

    /// Holds every download from here on. The sender lets one on, and all once it is gone.
    fn hold(&self) -> mpsc::Sender<()> {
        let (goes_on, held) = mpsc::channel();
        *lock(&self.sources.held) = Some(held);
        goes_on
    }
}

/// Answers `asked` for an engine that says nothing of its packages; `report` hears of the connections.
fn answered(
    launches: &Launches,
    asked: &ConnectorLaunchRequest,
    report: impl Fn(EgressEvidence) + Send + Sync + 'static,
) -> ConnectorLaunchReply {
    let by = AskingLaunch { programs: &|_| None, report: Arc::new(report), may_write: &|_| false, opens: &|| None };
    launches.answer(asked, &by)
}

fn key(id: &str) -> PinnedFileKey {
    serde_json::from_value(json!(id)).unwrap()
}

fn whole(id: &str) -> PinnedFileRequest {
    PinnedFileRequest { file: key(id), entry_for: None }
}

fn identity(attempt: &str) -> LaunchIdentity {
    LaunchIdentity { directory: "/work".into(), server: "video".into(), attempt: attempt.into() }
}

fn snapshot(attempt: &str, sequence: u64) -> LaunchSnapshot {
    told(attempt, sequence, &json!({ "phase": "connected" }))
}

/// The engine says that the start `attempt` is in `state`, as the `sequence`th thing about it.
fn told(attempt: &str, sequence: u64, state: &Value) -> LaunchSnapshot {
    let of = json!({ "directory": "/work", "server": "video", "attempt": attempt });
    let snapshot = json!({ "identity": of, "sidecarGeneration": "1", "sequence": sequence, "state": state });
    serde_json::from_value(snapshot).unwrap()
}

#[test]
fn a_file_is_fetched_once_for_all_who_ask_and_kept() {
    let bench = Bench::new("once", |host| {
        assert_eq!(host, "github-hk.codepuppy.cn");
        Ok(content(MODEL))
    });
    let goes_on = bench.hold();
    let files = bench.files();
    let place = bench.layout.path(LayoutKey::PinnedFiles).join(MODEL).join("tiny.onnx");
    let total = content(MODEL).len() as u64;
    let (heard, hears) = mpsc::channel();
    thread::scope(|scope| {
        let waiting = [(); 2].map(|()| {
            let (files, heard) = (Arc::clone(&files), heard.clone());
            scope.spawn(move || {
                let mut told = Vec::new();
                let ended = files.ensure(&key(MODEL), &|| true, &mut |received, of| {
                    told.push((received, of));
                    heard.send(received).ok();
                });
                (ended, told)
            })
        });
        // Both hear of the first byte before the rest arrives.
        assert_eq!(hears.iter().filter(|received| *received == 1).take(2).count(), 2);
        goes_on.send(()).unwrap();
        for waited in waiting {
            let (ended, told) = waited.join().unwrap();
            assert_eq!(ended, Ok((place.clone(), PinnedFileSource::Relay)));
            assert_eq!(told.last(), Some(&(total, total)));
        }
    });
    assert_eq!(bench.asked().len(), 1);
    let mut told = Vec::new();
    let again = files.ensure(&key(MODEL), &|| true, &mut |received, of| told.push((received, of)));
    assert_eq!(again, Ok((place.clone(), PinnedFileSource::Cache)));
    assert_eq!((told.last(), bench.asked().len()), (Some(&(total, total)), 0));
    // One that is not what it has to be any more is brought again.
    fs::write(&place, "somebody else's").unwrap();
    goes_on.send(()).unwrap();
    assert_eq!(files.ensure(&key(MODEL), &|| true, &mut |_, _| {}), Ok((place.clone(), PinnedFileSource::Relay)));
    assert_eq!(fs::read_to_string(place).unwrap(), content(MODEL));
}

#[test]
fn the_origin_is_asked_where_the_relay_does_not_have_the_file() {
    let of_the_relay: [(&str, Answer); 3] = [
        ("away", Err(FileFetchFailure::Unreachable)),
        ("none", Err(FileFetchFailure::Status(404))),
        ("other", Ok("another file".into())),
    ];
    for (name, answer) in of_the_relay {
        let bench =
            Bench::new(name, move |host| if host == "github.com" { Ok(content(MODEL)) } else { answer.clone() });
        let (_, via) = bench.files().ensure(&key(MODEL), &|| true, &mut |_, _| {}).unwrap();
        assert_eq!((via, bench.asked().len()), (PinnedFileSource::Origin, 2), "{name}");
    }
    let bench = Bench::new("nowhere", |host| {
        Err(if host == "github.com" { FileFetchFailure::Status(503) } else { FileFetchFailure::TimedOut })
    });
    let NotThere { error, failure } = bench.files().ensure(&key(MODEL), &|| true, &mut |_, _| {}).unwrap_err();
    assert_eq!(error, PinnedFileError::Network);
    assert!(matches!(failure, Some(PinnedFileFailure::Http { status: 503, .. })), "of the origin: {failure:?}");
    // Another source does not help a full disk.
    let bench = Bench::new("full", |_| Err(FileFetchFailure::Disk));
    let ended = bench.files().ensure(&key(MODEL), &|| true, &mut |_, _| {});
    assert_eq!((ended.unwrap_err().error, bench.asked().len()), (PinnedFileError::Disk, 1));
    let unknown = bench.files().ensure(&key("speech-model/any/unheard-of"), &|| true, &mut |_, _| {});
    assert_eq!((unknown.unwrap_err().error, bench.asked().len()), (PinnedFileError::UnknownFile, 0));
}

#[test]
fn a_download_nobody_waits_for_is_given_up_and_the_next_one_begins_anew() {
    let bench = Bench::new("given-up", |_| Ok(content(MODEL)));
    let goes_on = bench.hold();
    let launches = Arc::new(bench.launches(None));
    let (heard, hears) = mpsc::channel();
    launches.awaits(7);
    let asking = {
        let launches = Arc::clone(&launches);
        thread::spawn(move || launches.file(7, &whole(MODEL), &move |progress| drop(heard.send(progress))))
    };
    let first = PinnedFileProgress::Received { received: 1, total: content(MODEL).len() as u64 };
    assert!(hears.iter().any(|progress| progress == first));
    launches.cancelled(7);
    let cancelled = PinnedFileDelivery::Failed { error: PinnedFileError::Cancelled, failure: None };
    assert_eq!(asking.join().unwrap(), cancelled);
    // Asked for at once, while the first one is still being given up.
    launches.awaits(8);
    let ended = thread::scope(|scope| {
        let next = scope.spawn(|| launches.file(8, &whole(MODEL), &|_| {}));
        while lock(&bench.sources.asked).len() < 2 {
            thread::sleep(Duration::from_millis(5));
        }
        goes_on.send(()).unwrap();
        next.join().unwrap()
    });
    assert!(matches!(ended, PinnedFileDelivery::Delivered { via: PinnedFileSource::Relay, .. }), "{ended:?}");
    // One that is on its way as the engine goes is known to be until it was given up.
    launches.awaits(10);
    fs::remove_dir_all(bench.layout.path(LayoutKey::PinnedFiles)).unwrap();
    let (heard, hears) = mpsc::channel();
    let asking = {
        let launches = Arc::clone(&launches);
        thread::spawn(move || launches.file(10, &whole(MODEL), &move |progress| drop(heard.send(progress))))
    };
    assert!(hears.iter().any(|progress| progress == first));
    let gone = launches.close();
    assert_eq!(asking.join().unwrap(), cancelled);
    assert_eq!((gone, launches.close()), (EndState::StillThere, EndState::Ended));
    launches.awaits(9);
    assert_eq!(launches.close(), EndState::Ended);
    assert_eq!(launches.file(9, &whole(MODEL), &|_| {}), cancelled, "the engine is gone");
}

/// Windows runs what ends with `.exe`, and npm lies elsewhere in its Node: the engine is told the names an installation
/// for Windows is packed under, whichever system reads it.
#[test]
fn an_installation_for_windows_names_its_launchers_as_windows_has_them() {
    let bench = Bench::new("of-windows", |_| Ok(content(PYTHON)));
    for name in ["pinned-files.json", "connector-launchers/runtime.json"] {
        let packed = fs::read_to_string(bench.engine().join(name)).unwrap();
        bench.put(name, &packed.replace("darwin-arm64", "win32-x64"));
    }
    let told = serde_json::to_value(bench.launches(None).launchers().unwrap()).unwrap();
    let folder = bench.engine().join("connector-launchers");
    for (name, place) in [
        ("uv", "uv/uv.exe"),
        ("uvx", "uv/uvx.exe"),
        ("npmCli", "node/node_modules/npm/bin/npm-cli.js"),
        ("npxCli", "node/node_modules/npm/bin/npx-cli.js"),
    ] {
        assert_eq!(told[name], json!(folder.join(place)), "{name}");
    }
    assert_eq!(told["platform"], "win32-x64");
}

#[test]
fn the_engine_hears_where_the_launchers_are_and_none_that_was_changed_runs() {
    let bench = Bench::new("launchers", |_| Ok(content(PYTHON)));
    let launches = bench.launches(None);
    let told = serde_json::to_value(launches.launchers().unwrap()).unwrap();
    let (engine, runtime) = (bench.engine(), bench.runtime());
    let (engine, runtime) = (engine.to_str().unwrap(), runtime.to_str().unwrap());
    let environment = json!({
        "UV_PYTHON": "3.12.16", "UV_PYTHON_CPYTHON_BUILD": "20261124", "UV_PYTHON_PREFERENCE": "only-managed",
        "UV_PYTHON_DOWNLOADS": "manual", "UV_PYTHON_INSTALL_BIN": "false",
        "UV_PYTHON_BIN_DIR": format!("{runtime}/uv/python-bin"),
        "UV_PYTHON_INSTALL_MIRROR": format!("file://{runtime}/python-mirror"),
        "TMPDIR": format!("{runtime}/tmp"), "TMP": format!("{runtime}/tmp"), "TEMP": format!("{runtime}/tmp"),
        "XDG_CACHE_HOME": format!("{runtime}/caches"), "XDG_DATA_HOME": format!("{runtime}/data"),
        "XDG_STATE_HOME": told["environment"]["XDG_STATE_HOME"],
    });
    assert_eq!(told["environment"], environment);
    let npm = format!("{engine}/connector-launchers/node/lib/node_modules/npm/bin");
    for (name, place) in [
        ("node", format!("{engine}/node")),
        ("uv", format!("{engine}/connector-launchers/uv/uv")),
        ("uvx", format!("{engine}/connector-launchers/uv/uvx")),
        ("npmCli", format!("{npm}/npm-cli.js")),
        ("npxCli", format!("{npm}/npx-cli.js")),
        ("runtimeRoot", runtime.to_owned()),
        ("pythonFileId", PYTHON.to_owned()),
    ] {
        assert_eq!(told[name], json!(place), "{name}");
    }
    assert_eq!(told["firstPartyCacheRoots"], json!({ "video": format!("{runtime}/first-party-cache/video") }));

    // Its own connectors are started in the words the engine knows them by.
    let places = launches.app_places("codepuppy-video");
    assert_eq!(places.node, Some(format!("{engine}/node")));
    assert_eq!(places.office_python, Some(format!("{engine}/office-runtime/bin/python3")));
    assert_eq!(places.resources.as_deref(), Some(engine));
    assert_eq!(places.cache_root, Some(format!("{runtime}/first-party-cache/video")));
    assert_eq!(launches.app_places("another").cache_root, None);

    let resolve = |launches: &Launches| {
        answered(launches, &ConnectorLaunchRequest::ResolveAssets, |_| panic!("about no connector"))
    };
    let assets = ConnectorLaunchReply::Assets(Box::new(launches.launchers().unwrap().clone()));
    assert_eq!(resolve(&launches), assets);
    // They are read once for an engine, and a new engine looks again.
    bench.put("connector-launchers/uv/uvx", "something else");
    assert_eq!(resolve(&launches), assets);
    assert!(matches!(resolve(&bench.launches(None)), ConnectorLaunchReply::Failed(_)));
    // What an extension declares runs on them too, with a folder that no fence leaves open for all they load.
    let own = bench.runtime().with_file_name("connector-launchers").join("addons");
    assert_eq!(launches.addon_runners().map(|runners| runners.own), Some(own.clone()));
    assert!(own.is_dir());
    assert_eq!(bench.launches(None).addon_runners(), None);
    bench.put("connector-launchers/uv/uvx", "uv/uvx");
    bench.put("connector-launchers/uv/more", "one more");
    assert!(matches!(resolve(&bench.launches(None)), ConnectorLaunchReply::Failed(_)));

    // `uv` finds the pinned Python where it looks for the build, by the name of the release.
    launches.awaits(1);
    let delivered = launches.file(1, &whole(PYTHON), &|_| {});
    assert!(matches!(delivered, PinnedFileDelivery::Delivered { .. }), "{delivered:?}");
    let mirrored = bench.runtime().join("python-mirror/20261124/cpython-3.12.16+20261124.tar.gz");
    assert_eq!(fs::read_to_string(mirrored).unwrap(), content(PYTHON));
}

#[test]
fn a_connector_of_the_installation_has_its_files_prepared_and_nobody_else() {
    let bench = Bench::new("entries", |_| Ok(content(MODEL)));
    let launches = bench.launches(None);
    let (engine, cache) = (bench.engine(), bench.runtime().join("first-party-cache/video"));
    let (node, server) = (engine.join("node"), engine.join("video/server.js"));
    let own = [node.to_str().unwrap(), server.to_str().unwrap(), "/work", cache.to_str().unwrap()];
    let bound = |attempt: &str, id: &str, command: &[&str], recipe: &str| {
        let binding = json!({
            "identity": { "directory": "/work", "server": "video", "attempt": attempt },
            "sidecarGeneration": "1", "entry": { "type": "local", "command": command },
            "declarationSha256": "0".repeat(64), "recipeSha256": recipe,
        });
        PinnedFileRequest { file: key(id), entry_for: Some(serde_json::from_value(binding).unwrap()) }
    };
    let ask = |request: &PinnedFileRequest| {
        let heard = Mutex::new(Vec::new());
        launches.awaits(1);
        let ended = launches.file(1, request, &|progress| lock(&heard).push(progress));
        (ended, heard.into_inner().unwrap())
    };
    launches.changed(&snapshot("two", 1));
    let (ended, heard) = ask(&bound("two", MODEL, &own, RECIPE_SHA256));
    let entry = bench.runtime().join("assets").join(MODEL).join(RECIPE_SHA256).join("tiny.onnx");
    let path = entry.to_str().unwrap().to_owned();
    assert_eq!(ended, PinnedFileDelivery::Delivered { path, via: PinnedFileSource::Relay });
    assert_eq!(fs::read_to_string(&entry).unwrap(), content(MODEL));
    let phases = heard.into_iter().map(|progress| match progress {
        PinnedFileProgress::Preparation { file, phase, sequence, received, fault: None } => {
            assert_eq!(file, key(MODEL));
            (sequence, phase, received.map(|(received, _)| received))
        }
        other => panic!("{other:?}"),
    });
    let phases: Vec<_> = phases.collect();
    let (total, last) = (content(MODEL).len() as u64, phases.len() as u64);
    assert_eq!(phases[0], (1, PreparationPhase::Download, Some(0)));
    let end = [
        (last - 3, PreparationPhase::Download, Some(total)),
        (last - 2, PreparationPhase::Unpack, None),
        (last - 1, PreparationPhase::Verify, None),
        (last, PreparationPhase::Ready, None),
    ];
    assert_eq!(phases[phases.len() - end.len()..], end);

    let other = [own[0], own[1], "/work/../etc", own[3]];
    for (what, request) in [
        ("an earlier start", bound("one", MODEL, &own, RECIPE_SHA256)),
        ("another command", bound("two", MODEL, &other, RECIPE_SHA256)),
        ("another recipe", bound("two", MODEL, &own, NO_RECIPE_SHA256)),
        ("a file it does not name", bound("two", GRAMMAR, &own, RECIPE_SHA256)),
        ("one of another system", bound("two", OF_WINDOWS, &own, RECIPE_SHA256)),
    ] {
        let (ended, heard) = ask(&request);
        assert!(matches!(ended, PinnedFileDelivery::Failed { error: PinnedFileError::UnknownFile, .. }), "{what}");
        let [PinnedFileProgress::Preparation { phase: PreparationPhase::Failed, sequence: 1, fault, .. }] = &*heard
        else {
            panic!("{what}: {heard:?}")
        };
        assert_eq!(fault.as_ref().map(|(error, _)| *error), Some(PinnedFileError::UnknownFile), "{what}");
    }
    launches.changed(&snapshot("three", 1));
    assert!(!launches.is_current(&identity("two")) && launches.is_current(&identity("three")));
}

/// The engine writes down what a connector said while it started, and says itself only what the start stopped at. The one
/// is read once the other is known. Where nothing can be read of it, or something about another start, the user is told
/// what the engine said.
#[test]
fn what_is_written_down_of_a_start_is_read_once_that_stopped() {
    let bench = Bench::new("written-down", |_| Err(FileFetchFailure::Unreachable));
    let launches = bench.launches(None);
    let stopped = json!({ "phase": "failed", "failure": { "kind": "unknown", "detail": "exit 3" }, "diagnostic": "" });
    let file = |attempt: &str| identity(attempt).transcript(&bench.runtime());
    let writes = |to: &str, about: &str, said: &str| {
        let identity = json!({ "directory": "/work", "server": "video", "attempt": about });
        fs::create_dir_all(file(to).parent().unwrap()).unwrap();
        fs::write(file(to), json!({ "identity": identity, "stderr": said }).to_string()).unwrap();
    };
    // What the user reads of the last start.
    let known = || {
        let starts = launches.starts();
        starts.of("video").next().unwrap().stopped().map(|(_, known)| known.text().to_string())
    };

    assert!(!launches.changed(&told("one", 1, &json!({ "phase": "connecting" }))), "it goes on");
    assert_eq!(known(), None);
    assert!(launches.changed(&told("one", 2, &stopped)));
    launches.look_into(&identity("one"));
    assert!(known().unwrap().contains("exit 3"), "nothing is written down");
    writes("one", "one", "no such package");
    launches.look_into(&identity("one"));
    assert!(known().unwrap().ends_with("no such package"), "{:?}", known());

    // The engine numbers what it says of each start by itself.
    assert!(!launches.changed(&told("two", 0, &json!({ "phase": "connecting" }))));
    assert!(!launches.changed(&told("one", 3, &stopped)), "that one is over");
    launches.look_into(&identity("one"));
    assert!(launches.is_current(&identity("two")) && known().is_none());
    assert!(launches.changed(&told("two", 1, &stopped)));
    let much = "x".repeat(usize::try_from(MOST_WRITTEN_DOWN).unwrap());
    for (about, said) in [("one", "of another start"), ("two", much.as_str())] {
        writes("two", about, said);
        launches.look_into(&identity("two"));
        let known = known().unwrap();
        assert!(known.contains("exit 3") && known.len() < 1024, "{about}");
    }
}

#[test]
fn a_package_hears_what_it_misses_except_for_what_its_launcher_brings() {
    let of = |needed: &[&str], command: &[&str]| ConnectorPrograms {
        needed: needed.iter().map(|program| (*program).to_owned()).collect(),
        command: command.iter().map(|word| Some((*word).to_owned())).collect(),
        is_contained: false,
    };
    let find = |program: &str| (program == "git").then(|| PathBuf::from("/usr/bin/git"));
    let found = dependencies(&of(&["git", "uv", "jq", "git"], &["uvx", "some-connector"]), find);
    assert_eq!(found.runtime_dep, ["git", "uv", "jq"]);
    assert_eq!(found.executables, BTreeMap::from([("git".to_owned(), "/usr/bin/git".to_owned())]));
    assert_eq!(found.missing, ["jq"]);
    let missing = |command: &[&str]| dependencies(&of(&["python3", "node"], command), find).missing;
    let both = &["python3", "node"][..];
    for (command, misses) in [
        (&["npx", "-y", "thing"][..], &both[..1]),
        (&["/opt/homebrew/bin/npx", "thing"], &both[..1]),
        (&["npm", "--yes", "exec", "thing"], &both[..1]),
        (&["npm", "run", "exec"], both),
        (&["uv", "tool", "run", "thing"], &both[1..]),
        (&["uv", "run", "--", "tool", "run"], both),
        (&["some-program"], both),
    ] {
        assert_eq!(missing(command), misses, "{command:?}");
    }
}

#[test]
fn a_start_hears_of_its_own_connections_until_it_gives_its_way_out_back() {
    let bench = Bench::new("egress", |_| Err(FileFetchFailure::Unreachable));
    let begin = ConnectorLaunchRequest::BeginEgress { identity: identity("one") };
    let free = answered(&bench.launches(None), &begin, |_| {});
    assert_eq!(free, ConnectorLaunchReply::WayOut(ConnectorWayOut::default()), "as the user set up");

    let (_desk, proxied) = bench.proxied();
    let port = proxied.port;
    let launches = bench.launches(Some(proxied));
    let (heard, hears) = mpsc::channel();
    let reply = answered(&launches, &begin, move |evidence| drop(heard.send(evidence)));
    let ConnectorLaunchReply::WayOut(way_out) = reply else { panic!("{reply:?}") };
    let address = serde_json::to_value(way_out).unwrap();
    let address = address["proxyEnvironment"]["HTTPS_PROXY"].as_str().unwrap().to_owned();
    let user = address.strip_prefix("http://").unwrap().split_once('@').unwrap().0.to_owned();
    let connect = || {
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let shown = encode_base64(user.as_bytes());
        let head = format!("CONNECT 127.0.0.1:9 HTTP/1.1\r\nProxy-Authorization: Basic {shown}\r\n\r\n");
        client.write_all(head.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).ok();
        answer.split(' ').nth(1).unwrap_or_default().to_owned()
    };
    // Nothing of an engine reaches this computer itself.
    assert_eq!(connect(), "403");
    let evidence = hears.recv_timeout(Duration::from_secs(5)).unwrap();
    let (host, outcome) = (String::from("127.0.0.1"), EgressOutcome::Refused);
    assert_eq!(evidence, EgressEvidence { identity: identity("one"), host, port: 9, outcome });
    // The connector goes on leaving this way, and what it does there is its own.
    launches.ended(LaunchHolding::Egress, &identity("one"));
    assert_eq!(connect(), "403");
    assert!(hears.recv_timeout(Duration::from_millis(50)).is_err());
}

/// A program on this computer that says who asked it for what, once for each connection.
fn program() -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (hears, heard) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if stream.read(&mut byte).unwrap_or_default() == 0 {
                    break;
                }
                head.push(byte[0]);
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhere\n").ok();
            if hears.send(String::from_utf8(head).unwrap()).is_err() {
                return;
            }
        }
    });
    (port, heard)
}

/// What the user wrote of each connector that is on: its name and address.
fn written(connectors: &[(&str, &str)]) -> BTreeMap<String, WrittenAddress> {
    let servers: serde_json::Map<_, _> =
        connectors.iter().map(|(name, url)| ((*name).to_owned(), json!({ "type": "remote", "url": url }))).collect();
    codepuppy_settings::connector_addresses(&json!({ "mcp": { "servers": servers } }).to_string()).unwrap()
}

/// The fence keeps the engine from every port of this computer but that of the proxy, and the proxy keeps it from this
/// computer. A connector the user wrote there is reached all the same: that one address, by its own pass.
#[test]
fn a_connector_the_user_wrote_on_this_computer_is_reached_and_nothing_else_there() {
    let bench = Bench::new("ways", |_| unreachable!());
    let (port, heard) = program();
    let (other, unheard) = program();
    let design = format!("http://localhost:{port}/mcp?key=mine");
    let mine = written(&[("design", &design), ("docs", "https://docs.example/mcp"), ("lan", "http://10.0.0.9/mcp")]);

    let free = bench.launches(None);
    free.ways_to(|| Some(mine.clone()), |_, _| panic!("without a fence it reaches them by itself"));

    let (_desk, proxied) = bench.proxied();
    let (proxy, by) = (Arc::clone(&proxied.proxy), proxied.port);
    let launches = bench.launches(Some(proxied));
    let told = |launches: &Launches, mine: &BTreeMap<String, WrittenAddress>| {
        let mut told = None;
        launches.ways_to(|| Some(mine.clone()), |revision, ways| told = Some((revision, ways)));
        told
    };
    let (revision, ways) = told(&launches, &mine).unwrap();
    assert_eq!((revision, ways.keys().map(String::as_str).collect::<Vec<_>>()), (1, vec!["design"]));
    let [way] = &ways["design"];
    assert_eq!(way.server_url.expose_secret(), &design, "as the engine has it from the configuration");
    assert_eq!(way.proxy_url, format!("http://127.0.0.1:{by}"));
    let asks = |address: &str, pass: &str| {
        let mut client = TcpStream::connect(("127.0.0.1", by)).unwrap();
        let head = format!("POST {address} HTTP/1.1\r\nHost: here\r\n{pass}Content-Length: 0\r\n\r\n");
        client.write_all(head.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).ok();
        answer.split(' ').nth(1).unwrap_or_default().to_owned()
    };
    let pass_of = |way: &ConnectorWay| format!("Proxy-Authorization: {}\r\n", way.proxy_authorization.expose_secret());
    let pass = pass_of(way);
    assert_eq!(asks(&design, &pass), "200");
    let head = heard.recv().unwrap();
    assert!(head.starts_with("POST /mcp?key=mine HTTP/1.1\r\n") && !head.contains("Proxy-Authorization"), "{head}");
    assert_eq!(asks(&design, ""), "407", "no other program goes this way");
    for elsewhere in [format!("http://localhost:{other}/mcp"), format!("http://localhost:{port}/admin")] {
        assert_eq!(asks(&elsewhere, &pass), "403", "{elsewhere}");
    }

    assert_eq!(told(&launches, &mine), None, "it knows them all");
    launches.ways_to(|| None, |_, _| panic!("nobody could read the configuration"));
    assert_eq!(asks(&design, &pass), "200", "and it is the same way still");
    // Written anew it is another one, and the way to the one before is closed.
    let moved = written(&[("design", &format!("http://localhost:{other}/mcp"))]);
    let (revision, ways) = told(&launches, &moved).unwrap();
    let [anew] = &ways["design"];
    assert_eq!((revision, asks(&design, &pass)), (2, String::from("407")));
    let there = anew.server_url.expose_secret();
    assert_eq!(asks(there, &pass_of(anew)), "200");
    assert!(unheard.recv().unwrap().starts_with("POST /mcp HTTP/1.1\r\n"));

    // The engine that comes next has its own by the same name, which the one before does not take from it.
    let (epoch, next) = (AccountEpoch::new(1), EngineGeneration::new(2));
    let fence = ProxyFence { account_epoch: epoch, engine_generation: next };
    proxy.advance_fence(fence);
    let after = bench.launches(Some(Proxied { proxy: Arc::clone(&proxy), port: by, fence }));
    let (revision, ways) = told(&after, &moved).unwrap();
    let pass = pass_of(&ways["design"][0]);
    assert_eq!(told(&launches, &written(&[])), None);
    assert_eq!((revision, asks(there, &pass_of(anew)), asks(there, &pass)), (1, "407".to_owned(), "200".to_owned()));
    assert_eq!(told(&after, &written(&[])), Some((2, ConnectorWays::new())), "it is off or gone");
    assert_eq!(asks(there, &pass), "407");
}

#[cfg(unix)]
#[test]
fn a_start_may_call_the_computer_driver_until_it_ends_or_its_engine_does() {
    let bench = Bench::new("driver", |_| unreachable!());
    let launches = bench.launches(None);
    let granted = |attempt: &str| {
        let asked = ConnectorLaunchRequest::CuaHostGrant { identity: identity(attempt) };
        let ConnectorLaunchReply::ComputerHost(grant) = answered(&launches, &asked, |_| {}) else { panic!() };
        let grant = serde_json::to_value(grant).unwrap();
        PathBuf::from(grant["unixSockets"][0].as_str().unwrap())
    };
    let (first, second) = (granted("1"), granted("2"));
    assert_eq!(first, second);
    launches.ended(LaunchHolding::ComputerHost, &identity("1"));
    assert!(first.exists(), "the other one still calls it");
    launches.ended(LaunchHolding::ComputerHost, &identity("2"));
    assert!(!first.exists());
    let last = granted("3");
    assert_eq!(launches.close(), EndState::Ended);
    assert!(!last.exists());
}
