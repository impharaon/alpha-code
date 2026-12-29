//! An application that puts a newer release of itself in its place, quits, and is open again as that
//! release; and what is left of it when the release does not start or the helper is killed.
//!
//! The application is this program in a bundle with an identifier of its own, in a folder of its own. It
//! has a real window behind the others, and the server is on this computer. What `system::app_update` of the
//! platform crate has to do with signatures, broken downloads and full disks is checked there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/supervised.rs"]
mod supervised;

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio, exit};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::ReleaseChannel;
use codepuppy_platform::crypto::{encode_base64, sha256};
use codepuppy_platform::system::app_update::{
    AppUpdatePort, AppUpdates, ReleaseSource, UpdateFailure, run_update_helper,
};
use codepuppy_platform::{
    HostTarget, HttpUrl, ManifestSignatureVerifier, ReleaseTrustRootV1, SystemClock, host_target,
};
use codepuppy_ui::host::{App, AppSpec, Cx, El, announce_start};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ThemeChoice, render_node};

const REOPENS: &str = "an_update_is_put_in_place_and_opens_by_itself";
const COMES_BACK: &str = "a_release_that_does_not_start_leaves_the_old_one_open";
const HELPER_DIES: &str = "a_helper_that_is_killed_leaves_an_application_that_starts_and_tries_again";

const IDENTIFIER: &str = "com.tide.codepuppy.adapter-check.reopen";
const REPOSITORY: &str = "somebody/an-app";
/// Names the folder of a check, and says that this process is the application.
const FOLDER: &str = "--folder";
const PATIENCE: Duration = Duration::from_secs(60);

type Case = fn(&Check);

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let folder = match words.as_slice() {
        [flag, folder] if flag == FOLDER => Some(Path::new(folder)),
        _ => None,
    };
    // Whoever opened it waits for a word of this very start, which is not to be taken before it is the last one.
    folder.inspect(|folder| supervised::behind_the_others(folder));
    run_update_helper();
    announce_start();
    if let Some(folder) = folder {
        return run_as_the_application(folder);
    }
    // No other system replaces an application this way.
    if host_target() != HostTarget::MacOs {
        return;
    }
    let (chosen, home) = supervised::begin(&[REOPENS, COMES_BACK, HELPER_DIES]);
    let cases: [(&'static str, Case); 3] = [(REOPENS, reopens), (COMES_BACK, comes_back), (HELPER_DIES, helper_dies)];
    let cases = cases.into_iter().filter(|(name, _)| chosen.contains(name)).enumerate();
    supervised::run_beside(
        cases
            .map(|(index, (name, case))| {
                let folder = home.join(index.to_string());
                (name, Box::new(move || case(&Check::new(folder))) as supervised::Work)
            })
            .collect(),
    );
    loop {
        thread::park();
    }
}

// ── the application ──────────────────────────────────────────────────────────────────────────

static DRAWN: AtomicBool = AtomicBool::new(false);

fn view((): &(), _: &mut Cx<()>) -> El {
    DRAWN.store(true, Ordering::Release);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let theme = DesktopTheme::resolve(ThemeChoice::System, false, 14);
    let nothing = Node::Column { key: "check", children: Vec::new() };
    render_node(&nothing, RenderContext { catalog: &catalog, theme: &theme }, |(), _| {})
}

/// Draws, looks for a newer release, takes it and quits; writes down each step in `folder`.
fn run_as_the_application(folder: &Path) {
    // Else its window would stay when something beside the main thread goes wrong.
    std::panic::set_hook(Box::new(|said| {
        eprintln!("{said}");
        exit(4);
    }));
    let program = std::env::current_exe().unwrap();
    let contents = program.ancestors().nth(2).unwrap().to_path_buf();
    let version = version_of(contents.parent().unwrap());
    let log = folder.join("log");
    let note = move |what: &str| {
        let line = format!("{version} {what} {}\n", std::process::id());
        OpenOptions::new().create(true).append(true).open(&log).unwrap().write_all(line.as_bytes()).unwrap();
    };
    note("started");
    if contents.join("Resources/fails").exists() {
        exit(3);
    }
    let updates = AppUpdates::new(
        program,
        folder.join("updates"),
        source(&fs::read_to_string(folder.join("origin")).unwrap()),
        Arc::new(AnyKey),
        Arc::new(SystemClock::default()),
    );
    let failed = updates.take_failed_installation();
    let mut app: App<()> =
        AppSpec::without_init("Code Puppy (test)", (320.0, 200.0), view).with_state(()).args(Vec::new());
    // Behind the keyboard: whoever works on this computer goes on typing where they are.
    (app.accessory, app.open_inactive) = (true, true);
    let handle = app.handle();
    let stays = folder.join("stays");
    thread::spawn(move || {
        until("the window draws", || DRAWN.load(Ordering::Acquire));
        if let Some(failed) = failed {
            note(&format!("is-told-{}-{:?}", failed.version, failed.how));
            // One that ends at once is opened again.
            until("the helper ended", || helper_of(&contents).is_none());
            return handle.quit();
        }
        note("draws");
        let took = updates.check().and_then(|release| match release {
            Some(release) => updates.prepare(&release, &mut |_| true).and_then(|()| updates.install_after_quit()),
            None => Err(UpdateFailure::Stopped),
        });
        note(match took {
            Ok(()) => "hands-over",
            Err(UpdateFailure::Stopped) => "is-the-newest",
            Err(_) => "fails",
        });
        until("it may quit", || !stays.exists());
        handle.quit();
    });
    app.run();
}

/// Stands for the key of the releases, which these checks do not have.
struct AnyKey;

fn signature(message: &[u8]) -> Vec<u8> {
    [*sha256(message).as_bytes(); 2].concat()
}

impl ManifestSignatureVerifier for AnyKey {
    fn verify_ed25519(&self, _: &[u8], message: &[u8], signed: &[u8]) -> bool {
        signature(message) == signed
    }
}

fn key_id() -> String {
    sha256(&[7; 44]).to_hex()
}

fn source(origin: &str) -> ReleaseSource {
    let key = encode_base64(&[7; 44]);
    let trust = format!(
        r#"{{"schema":"codepuppy.release-manifest.trust.v1","sequence":1,"publishedAt":"2026-08-19T05:08:13Z",
        "keys":[{{"keyId":"{}","publicKey":"{key}","status":"active","notBefore":"2026-08-19T05:08:13Z"}}],
        "revokedManifests":[]}}"#,
        key_id()
    );
    ReleaseSource {
        origins: vec![HttpUrl::parse(origin).unwrap()],
        repository: REPOSITORY.to_owned(),
        channel: ReleaseChannel::Stable,
        trust: ReleaseTrustRootV1::parse(trust.as_bytes()).unwrap(),
    }
}

fn version_of(app: &Path) -> String {
    let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    let (_, after) = plist.split_once("<key>CFBundleShortVersionString</key><string>").unwrap();
    after.split_once('<').unwrap().0.to_owned()
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(15));
    }
}

// ── the checks ───────────────────────────────────────────────────────────────────────────────

/// An installed application of version 1.0.0 and a server that offers 1.1.0.
struct Check {
    folder: PathBuf,
    app: PathBuf,
}

impl Check {
    fn new(folder: PathBuf) -> Self {
        let app = bundle(&folder.join("installed"), "1.0.0");
        Self { folder: folder.canonicalize().unwrap(), app: app.canonicalize().unwrap() }
    }

    fn offer(&self, fails: bool) {
        let newer = bundle(&self.folder.join("newer"), "1.1.0");
        if fails {
            fs::write(newer.join("Contents/Resources/fails"), "").unwrap();
        }
        sign(&newer);
        let archive = self.folder.join("newer.zip");
        tool("/usr/bin/ditto", &["-c", "-k", "--zlibCompressionLevel", "1", "--keepParent"], &[&newer, &archive]);
        let archive = fs::read(archive).unwrap();
        fs::write(self.folder.join("origin"), serve(archive)).unwrap();
    }

    fn start(&self) -> Child {
        let mut program = Command::new(self.app.join("Contents/MacOS/Check"));
        program.arg(FOLDER).arg(&self.folder).stdin(Stdio::null()).spawn().unwrap()
    }

    /// What the processes of the application wrote down, and which they were.
    fn log(&self) -> Vec<(String, u32)> {
        let log = fs::read_to_string(self.folder.join("log")).unwrap_or_default();
        let line = |line: &str| {
            let (what, process) = line.rsplit_once(' ').unwrap();
            (what.to_owned(), process.parse().unwrap())
        };
        log.lines().map(line).collect()
    }

    /// Waits for exactly `steps` and for the end of every process that took one.
    fn went(&self, steps: &[&str]) {
        until(&format!("{steps:?}: {:?}", self.log()), || self.log().len() >= steps.len());
        let log = self.log();
        assert_eq!(log.iter().map(|(what, _)| what.as_str()).collect::<Vec<_>>(), steps);
        until("nothing is left of it", || log.iter().all(|(_, process)| !runs(*process)) && self.helper().is_none());
        assert_eq!(self.log().len(), steps.len(), "it was opened once");
    }

    fn helper(&self) -> Option<u32> {
        helper_of(&self.app)
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        // The system remembers every application it opened.
        const REGISTER: &str =
            "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        for app in [&self.app, &self.folder.join("newer/Check.app")] {
            Command::new(REGISTER).arg("-u").arg(app).output().ok();
        }
    }
}

/// The process that puts a release in the place of `app`, which may also be named by what is in it.
fn helper_of(app: &Path) -> Option<u32> {
    let listed = Command::new("/bin/ps").args(["-axww", "-o", "pid=,command="]).output().unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let app = app.ancestors().find(|part| part.extension().is_some_and(|extension| extension == "app"))?;
    let line = listed.lines().find(|line| line.contains("--apply-update") && line.contains(app.to_str().unwrap()))?;
    line.split_whitespace().next()?.parse().ok()
}

fn runs(process: u32) -> bool {
    let state = Command::new("/bin/ps").args(["-o", "state=", "-p", &process.to_string()]).output().unwrap();
    // One this test started is a zombie until it is waited for.
    !matches!(state.stdout.first(), None | Some(b'Z'))
}

fn tool(program: &str, words: &[&str], paths: &[&Path]) {
    let ran = Command::new(program).args(words).args(paths).output().unwrap();
    assert!(ran.status.success(), "{program} {words:?}: {}", String::from_utf8_lossy(&ran.stderr));
}

fn sign(app: &Path) {
    tool("/usr/bin/codesign", &["--force", "--sign", "-"], &[app]);
}

/// This program as `<folder>/Check.app` of `version`.
fn bundle(folder: &Path, version: &str) -> PathBuf {
    let app = folder.join("Check.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(app.join("Contents/Resources")).unwrap();
    fs::copy(std::env::current_exe().unwrap(), app.join("Contents/MacOS/Check")).unwrap();
    let entry = |key: &str, value: &str| format!("<key>{key}</key><string>{value}</string>");
    let entries = [
        entry("CFBundleIdentifier", IDENTIFIER),
        entry("CFBundleExecutable", "Check"),
        entry("CFBundlePackageType", "APPL"),
        entry("CFBundleShortVersionString", version),
        String::from("<key>LSUIElement</key><true/>"),
    ];
    let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat());
    fs::write(app.join("Contents/Info.plist"), plist).unwrap();
    sign(&app);
    app
}

/// Serves release 1.1.0 with `archive` until the process ends; says where.
fn serve(archive: Vec<u8>) -> String {
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let (key_id, digest, size) = (key_id(), sha256(&archive).to_hex(), archive.len());
    let sha512 = format!("{}==", "A".repeat(86));
    let manifest = format!(
        r#"{{"schema":"codepuppy.release.manifest.v1","channel":"prod","version":"1.1.0","releaseTag":"v1.1.0",
        "repo":"{REPOSITORY}","publishedAt":"2026-12-24T00:00:00.000Z","keyId":"{key_id}",
        "artifacts":[{{"filename":"check-mac.zip","platform":"darwin","arch":"{arch}","kind":"updater-archive",
        "size":{size},"sha512":"{sha512}","sha256":"{digest}"}}],
        "updater":{{"feeds":[{{"filename":"latest-mac.yml","size":1,"sha256":"{digest}","version":"1.1.0"}}]}},
        "sbom":{{"filename":"sbom.json","size":1,"sha256":"{digest}","format":"CycloneDX-1.6","componentCount":1}}}}"#
    );
    let signed = encode_base64(&signature(manifest.as_bytes()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (mut head, mut byte) = (Vec::new(), [0]);
            while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let asked = String::from_utf8(head).unwrap();
            let path = asked.split(' ').nth(1).unwrap_or_default();
            let body = match path.rsplit('/').next() {
                Some("codepuppy-release-manifest.json") => manifest.as_bytes(),
                Some("codepuppy-release-manifest.json.sig") => signed.as_bytes(),
                _ => archive.as_slice(),
            };
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body)).ok();
        }
    });
    origin
}

fn reopens(check: &Check) {
    check.offer(false);
    let mut old = check.start();
    check.went(&[
        "1.0.0 started",
        "1.0.0 draws",
        "1.0.0 hands-over",
        "1.1.0 started",
        "1.1.0 draws",
        "1.1.0 is-the-newest",
    ]);
    old.wait().unwrap();
    let log = check.log();
    assert_ne!(log[0].1, log[3].1, "it is another process");
    assert_eq!(version_of(&check.app), "1.1.0", "at the same place");
    tool("/usr/bin/codesign", &["--verify", "--strict", "--deep"], &[&check.app]);
    let beside: Vec<_> = fs::read_dir(check.app.parent().unwrap()).unwrap().map(|file| file.unwrap().path()).collect();
    assert_eq!(beside, std::slice::from_ref(&check.app), "nothing is left beside it");
}

fn comes_back(check: &Check) {
    check.offer(true);
    let mut old = check.start();
    check.went(&[
        "1.0.0 started",
        "1.0.0 draws",
        "1.0.0 hands-over",
        "1.1.0 started",
        "1.0.0 started",
        "1.0.0 is-told-1.1.0-DidNotStart",
    ]);
    old.wait().unwrap();
    assert_eq!(version_of(&check.app), "1.0.0");
    tool("/usr/bin/codesign", &["--verify", "--strict", "--deep"], &[&check.app]);
}

fn helper_dies(check: &Check) {
    check.offer(false);
    let stays = check.folder.join("stays");
    fs::write(&stays, "").unwrap();
    let mut old = check.start();
    until("it handed over", || check.log().len() >= 3);
    let helper = check.helper().expect("the helper waits for it");
    tool("/bin/kill", &["-KILL", &helper.to_string()], &[]);
    fs::remove_file(&stays).unwrap();
    old.wait().unwrap();
    assert_eq!(version_of(&check.app), "1.0.0");
    check.went(&["1.0.0 started", "1.0.0 draws", "1.0.0 hands-over"]);
    // The next start is the old application, and it takes the release after all.
    let mut again = check.start();
    check.went(&[
        "1.0.0 started",
        "1.0.0 draws",
        "1.0.0 hands-over",
        "1.0.0 started",
        "1.0.0 draws",
        "1.0.0 hands-over",
        "1.1.0 started",
        "1.1.0 draws",
        "1.1.0 is-the-newest",
    ]);
    again.wait().unwrap();
    assert_eq!(version_of(&check.app), "1.1.0");
}
