//! Copies of a small application with an identifier of their own, in a folder of their own, and a server on
//! this computer. The manifest is signed with a key of these tests; the signature, the archive, the unpacking
//! and the disk that runs full are the real ones. `native_app_update` lets such a copy replace itself.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::ed25519::tests::signed_by_the_key_of_one;
use crate::network::test_server::{Reply, TestServer};
use crate::{Ed25519Verifier, SystemClock, crypto};

const IDENTIFIER: &str = "com.tide.codepuppy.adapter-check.update";
const REPOSITORY: &str = "somebody/an-app";

/// A folder that is gone when the test ends, and with it the disk that was mounted there.
struct Folder {
    path: PathBuf,
    disk: Option<PathBuf>,
}

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("codepuppy-update-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().canonicalize().unwrap().join(name);
        fs::create_dir_all(&path).unwrap();
        Self { path, disk: None }
    }

    /// A disk of `megabytes` of its own.
    fn small_disk(&mut self, megabytes: u32) -> PathBuf {
        let (image, disk) = (self.path.join("disk.dmg"), self.path.join("disk"));
        let size = format!("{megabytes}m");
        tool("/usr/bin/hdiutil", &["create", "-quiet", "-size", &size, "-fs", "HFS+", "-volname", "check"], &[&image]);
        tool("/usr/bin/hdiutil", &["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"], &[&disk, &image]);
        self.disk = Some(disk.clone());
        disk
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Some(disk) = &self.disk {
            Command::new("/usr/bin/hdiutil").args(["detach", "-quiet", "-force"]).arg(disk).status().ok();
        }
        fs::remove_dir_all(&self.path).ok();
    }
}

fn tool(program: &str, words: &[&str], paths: &[&Path]) {
    let ran = Command::new(program).args(words).args(paths).output().unwrap();
    assert!(ran.status.success(), "{program} {words:?}: {}", String::from_utf8_lossy(&ran.stderr));
}

/// `<folder>/Check.app` of `version`, with `payload` bytes nothing can compress.
fn application(folder: &Path, identifier: &str, version: &str, payload: usize) -> PathBuf {
    let app = folder.join("Check.app");
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    fs::create_dir_all(contents.join("Resources")).unwrap();
    let program = contents.join("MacOS/Check");
    // Started as the helper of an update it only says so.
    let script = format!("#!/bin/sh\n[ $# = 0 ] || echo \"$1\" >> '{}'\nexit 0\n", folder.join("helpers").display());
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let noise = std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()
    });
    let noise: Vec<u8> = noise.flatten().take(payload).collect();
    fs::write(contents.join("Resources/payload"), noise).unwrap();
    let entry = |key: &str, value: &str| format!("<key>{key}</key><string>{value}</string>");
    let entries = [
        entry("CFBundleIdentifier", identifier),
        entry("CFBundleExecutable", "Check"),
        entry("CFBundlePackageType", "APPL"),
        entry("CFBundleShortVersionString", version),
    ];
    let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat());
    fs::write(contents.join("Info.plist"), plist).unwrap();
    tool("/usr/bin/codesign", &["--force", "--sign", "-"], &[&app]);
    app
}

fn archived(app: &Path) -> Vec<u8> {
    let archive = app.with_extension("zip");
    tool("/usr/bin/ditto", &["-c", "-k", "--keepParent"], &[app, &archive]);
    fs::read(archive).unwrap()
}

/// What a release says of itself.
struct Said {
    channel: &'static str,
    repository: &'static str,
    version: &'static str,
}

const NEWER: Said = Said { channel: "prod", repository: REPOSITORY, version: "1.1.0" };

/// The manifest of a release with `archive`, and its signature.
fn manifest(said: &Said, archive: &[u8]) -> (String, String) {
    let (key, _) = signed_by_the_key_of_one(b"");
    let Said { channel, repository, version } = said;
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let (key_id, digest, size) = (crypto::sha256(&key).to_hex(), crypto::sha256(archive).to_hex(), archive.len());
    // The file for electron-updater is checked there and not here.
    let sha512 = format!("{}==", "A".repeat(86));
    let text = format!(
        r#"{{"schema":"codepuppy.release.manifest.v1","channel":"{channel}","version":"{version}",
        "releaseTag":"v{version}","repo":"{repository}","publishedAt":"2026-12-24T00:00:00.000Z","keyId":"{key_id}",
        "artifacts":[{{"filename":"check-mac.zip","platform":"darwin","arch":"{arch}","kind":"updater-archive",
        "size":{size},"sha512":"{sha512}","sha256":"{digest}"}}],
        "updater":{{"feeds":[{{"filename":"latest-mac.yml","size":1,"sha256":"{digest}","version":"{version}"}}]}},
        "sbom":{{"filename":"sbom.json","size":1,"sha256":"{digest}","format":"CycloneDX-1.6","componentCount":1}}}}"#
    );
    let signature = crypto::encode_base64(&signed_by_the_key_of_one(text.as_bytes()).1);
    (text, signature)
}

/// The release `version`, of which nothing is on the disk.
pub(super) fn offered(version: &'static str) -> OfferedRelease {
    let (text, signature) = manifest(&Said { version, ..NEWER }, &[0; 1000]);
    let clock = SystemClock::default();
    let manifest = verify_release_manifest(text.as_bytes(), &signature, &trust(), &Ed25519Verifier, &clock).unwrap();
    OfferedRelease::of(manifest).unwrap()
}

fn trust() -> ReleaseTrustRootV1 {
    let (key, _) = signed_by_the_key_of_one(b"");
    let (key_id, key) = (crypto::sha256(&key).to_hex(), crypto::encode_base64(&key));
    let text = format!(
        r#"{{"schema":"codepuppy.release-manifest.trust.v1","sequence":1,"publishedAt":"2026-08-19T05:08:13Z",
        "keys":[{{"keyId":"{key_id}","publicKey":"{key}","status":"active","notBefore":"2026-08-19T05:08:13Z"}}],
        "revokedManifests":[]}}"#
    );
    ReleaseTrustRootV1::parse(text.as_bytes()).unwrap()
}

/// The whole file, or as much of it as `sent` before the connection breaks off.
fn file(bytes: &[u8], sent: usize) -> Reply {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", bytes.len());
    Reply::Raw([head.as_bytes(), &bytes[..sent]].concat())
}

fn whole(text: &str) -> Reply {
    file(text.as_bytes(), text.len())
}

/// What a server sends that was asked for the file from the byte at `from` on, as far as `sent`.
fn rest(bytes: &[u8], from: usize, sent: usize) -> Reply {
    let (last, size) = (bytes.len() - 1, bytes.len());
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{last}/{size}\r\n\r\n",
        size - from
    );
    Reply::Raw([head.as_bytes(), &bytes[from..sent]].concat())
}

fn updates(app: &Path, folder: &Path, servers: &[&TestServer]) -> AppUpdates {
    let source = ReleaseSource {
        origins: servers.iter().map(|server| HttpUrl::parse(&server.base()).unwrap()).collect(),
        repository: REPOSITORY.to_owned(),
        channel: ReleaseChannel::Stable,
        trust: trust(),
    };
    let program = app.join("Contents/MacOS/Check");
    AppUpdates::new(program, folder.to_path_buf(), source, Arc::new(Ed25519Verifier), Arc::new(SystemClock::default()))
}

/// The application is whole and what it was.
fn is_as_it_was(app: &Path) {
    tool("/usr/bin/codesign", &["--verify", "--strict", "--deep"], &[app]);
    assert!(fs::read_to_string(app.join("Contents/Info.plist")).unwrap().contains("<string>1.0.0</string>"));
    let started = Command::new(app.join("Contents/MacOS/Check")).status().unwrap();
    assert!(started.success(), "it starts");
}

fn downloads(folder: &Path) -> usize {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files.filter(|file| file.path().extension().is_some_and(|extension| extension == "download")).count()
}

#[test]
fn a_release_is_fetched_from_where_it_broke_off_and_is_ready_at_the_next_start() {
    let root = Folder::new();
    let [here, there] = ["here", "there"].map(|name| root.path.join(name));
    let (app, folder) = (application(&here, IDENTIFIER, "1.0.0", 0), root.path.join("updates"));
    let archive = archived(&application(&there, IDENTIFIER, "1.1.0", 900_000));
    let (text, signature) = manifest(&NEWER, &archive);
    // The first server has the manifest and breaks off twice; the last piece comes from the other one.
    let relay = TestServer::start(vec![
        whole(&text),
        whole(&signature),
        file(&archive, 300_000),
        rest(&archive, 300_000, 700_000),
        Reply::Status(502, ""),
    ]);
    let direct = TestServer::start(vec![rest(&archive, 700_000, archive.len())]);
    let first = updates(&app, &folder, &[&relay, &direct]);
    let release = first.check().unwrap().unwrap();
    assert_eq!((release.version.as_str(), release.size_bytes), ("1.1.0", archive.len() as u64));
    assert_eq!(first.prepared(), None, "nothing was fetched yet");
    let mut seen = Vec::new();
    let mut going = |there| {
        seen.push(there);
        there < 300_000
    };
    assert_eq!(first.prepare(&release, &mut going), Err(UpdateFailure::Stopped));
    assert_eq!(seen.last(), Some(&300_000));
    assert_eq!(relay.drain().len(), 3);

    // The user quits and comes back: what is there is not fetched again.
    drop(first);
    let second = updates(&app, &folder, &[&relay, &direct]);
    let mut seen = 0;
    let mut going = |there| {
        seen = there;
        true
    };
    second.prepare(&release, &mut going).unwrap();
    assert_eq!(seen, archive.len() as u64);
    let asked = [relay.drain(), direct.drain()].concat();
    let ranges: Vec<_> = asked.iter().map(|request| request.header("range").unwrap()).collect();
    assert_eq!(ranges, ["bytes=300000-", "bytes=700000-", "bytes=700000-"]);
    assert!(asked.iter().all(|request| {
        request.request_line() == "GET /somebody/an-app/releases/download/v1.1.0/check-mac.zip HTTP/1.1"
    }));
    assert_eq!(downloads(&folder), 0, "it is unpacked");

    drop(second);
    let third = updates(&app, &folder, &[]);
    assert_eq!(third.prepared(), ReleaseVersion::parse("1.1.0"));
    assert_eq!(third.take_failed_installation(), None);
    is_as_it_was(&app);
}

#[test]
fn a_release_is_handed_over_once_however_often_that_is_asked_for() {
    let root = Folder::new();
    let [here, there] = ["here", "there"].map(|name| root.path.join(name));
    let app = application(&here, IDENTIFIER, "1.0.0", 0);
    let archive = archived(&application(&there, IDENTIFIER, "1.1.0", 1000));
    let (text, signature) = manifest(&NEWER, &archive);
    let server = TestServer::start(vec![whole(&text), whole(&signature), file(&archive, archive.len())]);
    let updated = updates(&app, &root.path.join("updates"), &[&server]);
    assert_eq!(updated.install_after_quit(), Err(SystemFailure::Gone.into()), "nothing is ready");
    let release = updated.check().unwrap().unwrap();
    updated.prepare(&release, &mut |_| true).unwrap();
    std::thread::scope(|scope| {
        let asked = [(); 3].map(|()| scope.spawn(|| updated.install_after_quit()));
        assert_eq!(asked.map(|one| one.join().unwrap()), [Ok(()), Ok(()), Ok(())]);
    });
    assert_eq!(updated.install_after_quit(), Ok(()));
    // It is also started once to be warm, which waits for nothing.
    let helpers = || {
        let started = fs::read_to_string(there.join("helpers")).unwrap_or_default();
        started.lines().filter(|started| *started == "--apply-update").count()
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while helpers() == 0 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(helpers(), 1);
}

/// Whoever cleans the disk takes the unpacked application, or what is known of it. Neither is ready then, and
/// the release can be fetched once more by the same process.
#[test]
fn a_release_whose_files_are_gone_is_not_ready_once_it_was_to_be_handed_over() {
    for (name, takes) in [("staged-bundle.json", false), ("unpacked", true)] {
        let root = Folder::new();
        let [here, there] = ["here", "there"].map(|name| root.path.join(name));
        let (app, folder) = (application(&here, IDENTIFIER, "1.0.0", 0), root.path.join("updates"));
        let archive = archived(&application(&there, IDENTIFIER, "1.1.0", 1000));
        let (text, signature) = manifest(&NEWER, &archive);
        let said = || [whole(&text), whole(&signature), file(&archive, archive.len())];
        let server = TestServer::start(said().into_iter().chain(said()).collect());
        let updated = updates(&app, &folder, &[&server]);
        let release = updated.check().unwrap().unwrap();
        updated.prepare(&release, &mut |_| true).unwrap();
        assert_eq!(updated.prepared().as_ref(), Some(&release.version));
        let find = Command::new("/usr/bin/find").arg(&root.path).args(["-name", name]).output().unwrap();
        let found = String::from_utf8(find.stdout).unwrap();
        let gone = Path::new(found.lines().next().expect("it is there"));
        if takes { fs::remove_dir_all(gone) } else { fs::remove_file(gone) }.unwrap();

        assert!(updated.install_after_quit().is_err(), "{name}");
        assert_eq!(updated.prepared(), None, "{name}");
        let release = updated.check().unwrap().unwrap();
        updated.prepare(&release, &mut |_| true).unwrap();
        assert_eq!(updated.install_after_quit(), Ok(()), "{name}");
        is_as_it_was(&app);
    }
}

/// The name of a download is known before it: what is there under it is no file of ours to go on with.
#[test]
fn a_release_is_fetched_through_no_link() {
    let root = Folder::new();
    let [here, there] = ["here", "there"].map(|name| root.path.join(name));
    let (app, folder) = (application(&here, IDENTIFIER, "1.0.0", 0), root.path.join("updates"));
    let archive = archived(&application(&there, IDENTIFIER, "1.1.0", 1000));
    let (text, signature) = manifest(&NEWER, &archive);
    let server = TestServer::start(vec![whole(&text), whole(&signature), file(&archive, archive.len())]);
    let updated = updates(&app, &folder, &[&server]);
    let release = updated.check().unwrap().unwrap();
    let other = root.path.join("other");
    fs::write(&other, "").unwrap();
    fs::create_dir_all(&folder).unwrap();
    std::os::unix::fs::symlink(&other, folder.join(format!("{}.download", release.digest.to_hex()))).unwrap();
    updated.prepare(&release, &mut |_| true).unwrap();
    assert_eq!(length(&other), 0, "it was written somewhere else");
    assert_eq!(updated.prepared(), ReleaseVersion::parse("1.1.0"));
}

#[test]
fn only_a_newer_signed_release_of_this_channel_is_offered() {
    let root = Folder::new();
    let app = application(&root.path, IDENTIFIER, "1.0.0", 0);
    let offer = |said: &Said, signature: Option<&str>| {
        let (text, signed) = manifest(said, b"archive");
        let server = TestServer::start(vec![whole(&text), whole(signature.unwrap_or(&signed))]);
        updates(&app, &root.path.join("updates"), &[&server]).check()
    };
    assert_eq!(offer(&NEWER, None).unwrap().unwrap().version.as_str(), "1.1.0");
    for (version, channel) in [("1.0.0", "prod"), ("0.9.9", "prod"), ("1.0.0-rc.1", "prod"), ("1.1.0", "beta")] {
        assert_eq!(offer(&Said { version, channel, ..NEWER }, None), Ok(None), "{version} of {channel}");
    }
    let refused = |error| Err(UpdateFailure::Refused(error));
    let foreign = Said { repository: "somebody/else", ..NEWER };
    assert_eq!(offer(&foreign, None), refused(ReleaseVerifyError::RepositoryMismatch));
    let another = manifest(&NEWER, b"another archive").1;
    assert_eq!(offer(&NEWER, Some(&another)), refused(ReleaseVerifyError::SignatureInvalid));
    assert_eq!(offer(&NEWER, Some("<html>")), refused(ReleaseVerifyError::MalformedSignature));

    // A relay that is down or lies is not the end of it.
    let (text, signature) = manifest(&NEWER, b"archive");
    for relay in [vec![Reply::Close], vec![Reply::Status(429, "")], vec![whole(&text), whole(&another)]] {
        let relay = TestServer::start(relay);
        let direct = TestServer::start(vec![whole(&text), whole(&signature)]);
        let found = updates(&app, &root.path.join("updates"), &[&relay, &direct]).check();
        assert_eq!(found.unwrap().unwrap().version.as_str(), "1.1.0");
    }
    let server = TestServer::start(vec![Reply::Close]);
    let nobody = updates(&app, &root.path.join("updates"), &[&server]);
    assert_eq!(nobody.check(), Err(UpdateFailure::Unreachable(TransportFailure::ConnectionLost)));
    // A program that lies in no application, as a build of this tree does.
    let mut bare = updates(&app, &root.path.join("updates"), &[]);
    bare.program = PathBuf::from("/usr/bin/true");
    assert_eq!(bare.check(), Err(SystemFailure::Unsupported.into()));
}

#[test]
fn an_archive_that_is_not_the_signed_one_or_not_ours_replaces_nothing() {
    let root = Folder::new();
    let [here, there, elsewhere] = ["here", "there", "elsewhere"].map(|name| root.path.join(name));
    let (app, folder) = (application(&here, IDENTIFIER, "1.0.0", 0), root.path.join("updates"));
    let archive = archived(&application(&there, IDENTIFIER, "1.1.0", 1000));
    let mut changed = archive.clone();
    changed[archive.len() / 2] ^= 1;
    let (text, signature) = manifest(&NEWER, &archive);
    let server = TestServer::start(vec![whole(&text), whole(&signature), file(&changed, changed.len())]);
    let updated = updates(&app, &folder, &[&server]);
    let release = updated.check().unwrap().unwrap();
    let refused = Err(UpdateFailure::Refused(ReleaseVerifyError::ArtifactDigestMismatch));
    assert_eq!(updated.prepare(&release, &mut |_| true), refused);
    assert_eq!((downloads(&folder), updated.prepared()), (0, None), "nothing of it is kept");

    // What was on the disk when the power went is not the beginning it seems to be.
    let begun = folder.join(format!("{}.download", release.digest.to_hex()));
    fs::write(&begun, vec![0; archive.len() - 10]).unwrap();
    let server =
        TestServer::start(vec![rest(&archive, archive.len() - 10, archive.len()), file(&archive, archive.len())]);
    let updated = updates(&app, &folder, &[&server]);
    updated.prepare(&release, &mut |_| true).unwrap();
    assert_eq!(updated.prepared(), ReleaseVersion::parse("1.1.0"));

    // The right key signed an application with another identifier, and one that was changed afterwards.
    let another = application(&elsewhere, "com.tide.codepuppy.adapter-check.another", "1.2.0", 0);
    let altered = application(&elsewhere.join("altered"), IDENTIFIER, "1.2.0", 0);
    fs::write(altered.join("Contents/Resources/payload"), "changed").unwrap();
    for wrong in [another, altered] {
        let archive = archived(&wrong);
        let (text, signature) = manifest(&Said { version: "1.2.0", ..NEWER }, &archive);
        let replies = vec![whole(&text), whole(&signature), file(&archive, archive.len())];
        let server = TestServer::start(replies);
        let updated = updates(&app, &folder, &[&server]);
        let release = updated.check().unwrap().unwrap();
        assert_eq!(updated.prepare(&release, &mut |_| true), Err(UpdateFailure::NotOurs));
        assert_eq!(updated.prepared(), ReleaseVersion::parse("1.1.0"), "the one that was ready stays so");
    }
    is_as_it_was(&app);
}

#[test]
fn a_full_disk_says_so_and_goes_on_where_it_was_when_there_is_room() {
    let mut root = Folder::new();
    let disk = root.small_disk(24);
    let app = application(&disk, IDENTIFIER, "1.0.0", 0);
    let folder = disk.join("updates");
    let archive = archived(&application(&root.path, IDENTIFIER, "1.1.0", 8 << 20));
    let (text, signature) = manifest(&NEWER, &archive);
    let filler = disk.join("filler");
    fs::write(&filler, vec![1; 18 << 20]).unwrap();
    let server = TestServer::start(vec![whole(&text), whole(&signature), file(&archive, archive.len())]);
    let updated = updates(&app, &folder, &[&server]);
    let release = updated.check().unwrap().unwrap();
    let full = Err(UpdateFailure::System(SystemFailure::Device));
    assert_eq!(updated.prepare(&release, &mut |_| true), full, "there is no room for the archive");
    let begun = folder.join(format!("{}.download", release.digest.to_hex()));
    let there = length(&begun);
    assert!(there > 0 && there < archive.len() as u64, "{there}");
    is_as_it_was(&app);

    // Room for the archive and not for what is in it.
    fs::remove_file(&filler).unwrap();
    fs::write(&filler, vec![1; 12 << 20]).unwrap();
    let server = TestServer::start(vec![rest(&archive, usize::try_from(there).unwrap(), archive.len())]);
    let updated = updates(&app, &folder, &[&server]);
    assert_eq!(updated.prepare(&release, &mut |_| true), full, "there is no room to unpack it");
    assert_eq!((length(&begun), updated.prepared()), (archive.len() as u64, None));
    is_as_it_was(&app);

    fs::remove_file(&filler).unwrap();
    let nobody = TestServer::start(Vec::new());
    let updated = updates(&app, &folder, &[&nobody]);
    updated.prepare(&release, &mut |_| true).unwrap();
    assert_eq!(updated.prepared(), ReleaseVersion::parse("1.1.0"));
    assert!(nobody.drain().is_empty(), "the archive was there");
    is_as_it_was(&app);
}

#[test]
fn an_application_on_a_disk_that_cannot_be_written_is_not_replaced() {
    let mut root = Folder::new();
    let disk = root.small_disk(4);
    let app = application(&disk, IDENTIFIER, "1.0.0", 0);
    tool("/usr/bin/hdiutil", &["detach", "-quiet", "-force"], &[&disk]);
    let words = ["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"];
    tool("/usr/bin/hdiutil", &words, &[&disk, &root.path.join("disk.dmg")]);
    let archive = b"never fetched";
    let (text, signature) = manifest(&NEWER, archive);
    let server = TestServer::start(vec![whole(&text), whole(&signature)]);
    let updated = updates(&app, &root.path.join("updates"), &[&server]);
    let release = updated.check().unwrap().unwrap();
    assert_eq!(updated.prepare(&release, &mut |_| true), Err(SystemFailure::NotPermitted.into()));
    assert_eq!(server.drain().len(), 2, "nothing was fetched for it");
}
