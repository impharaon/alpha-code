//! A small installation, a data root and a project on disk. The engine is played by whoever gets the notices, and the
//! office program is a file that nobody runs.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountId, WindowId};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_engine::SlidesMade;
use codepuppy_engine::sidecar_wire::{
    CheckAdmission, CheckRecord, ConnectorLaunchFailure, DeferredCheckState, DeferredDocumentCheck, DocumentArtifact,
    DocumentCheckReport, DocumentIssue, DocumentKind, DocumentRenderRequest, OfficeTrial, OfficeTrialFault,
    OfficeTrialOutcome, OfficeTrialReceipt, PinnedFileKey, UninspectedPage,
};
use codepuppy_preview::{
    CancellationToken, DrawnSlides, PageMeasure, PageTrouble, Picture, PreviewRequestId, SealedPage, SlidesJob,
    UnseenPage,
};
use codepuppy_storage::resolve_data_layout;
use serde_json::json;

use super::super::containers::GONE_WITHIN;
use super::super::managed_engine::tests::EndingEngine;
use super::super::pinned_files::PINNED_FILES_MANIFEST;
use super::slides::Programs;
use super::*;
use crate::runtime::StopReport;

const PIN: &str = "libreoffice/darwin-arm64/26.8.3";
const PATIENCE: Duration = Duration::from_secs(60);

fn write(path: &Path, content: impl AsRef<[u8]>) -> Sha256Digest {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content.as_ref()).unwrap();
    Sha256Digest::hash_bytes(content.as_ref())
}

fn json_at(path: impl AsRef<Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

struct Bench {
    root: PathBuf,
    in_use: Arc<InUse>,
    drawer: PageDrawer,
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

impl Bench {
    /// With the packages of an application that was opened once, and `image` as what the office program comes on.
    fn new(image: &[u8]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("cp-documents-{}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("project")).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let bench = Self { root, in_use: Arc::default(), drawer: Arc::default() };
        let listed = json!([{ "path": "templates/a.docx", "sha256": bench.asset("templates/a.docx", "a template") }]);
        let templates = json!({ "docx": listed[0] });
        let list = json!({ "schemaVersion": 1, "files": listed, "templates": templates });
        write(&bench.root.join("app/document-assets/assets.json"), list.to_string());
        write(&bench.root.join("app/document-runtime/recalculate.xba"), "calculates");
        write(&bench.root.join("app/office-runtime/bin/python3"), "python");
        let sha256 = write(&bench.data("pinned-files").join(PIN).join("office.dmg"), image);
        let pin = json!({
            "id": PIN, "family": "libreoffice", "target": "darwin-arm64", "version": "26.8.3", "bytes": image.len(),
            "originUrl": "https://example.test/office.dmg", "sha256": sha256, "provenanceUrl": "https://example.test/",
        });
        let manifest = json!({ "schemaVersion": 1, "files": [pin] });
        write(&bench.root.join("app").join(PINNED_FILES_MANIFEST), manifest.to_string());
        write(&bench.root.join("package/skills/docs/SKILL.md"), "leads to the others");
        bench.installs(true);
        bench
    }

    fn asset(&self, name: &str, content: &str) -> Sha256Digest {
        write(&self.root.join("app/document-assets").join(name), content)
    }

    fn data(&self, runtime: &str) -> PathBuf {
        self.root.join("data/runtimes").join(runtime)
    }

    fn installs(&self, is_on: bool) {
        self.publishes(&[self.package("package:office", is_on)]);
    }

    /// The record of a package with the skill that leads to all others for documents.
    fn package(&self, id: &str, is_on: bool) -> Value {
        let skill = json!({
            "kind": "skill", "id": "skill:docs", "sourceName": "office-docs", "sourcePath": "skills/docs/SKILL.md",
            "directory": "skills/docs", "instruction": [""], "display": {}, "dependencies": [], "mcpDependencies": [],
            "invocation": {
                "fork": false, "userInvocable": true, "implicitInvocation": true, "allowedTools": [],
                "deniedTools": [], "arguments": [], "argumentSyntax": "literal", "paths": [], "preloadSkills": [],
            },
        });
        json!({
            "packageId": id, "provider": "bundled", "name": "office", "scope": "global", "manifestDigest": "sha256:0",
            "packageRoot": self.root.join("package"), "pluginData": "/data", "hostCode": false,
            "entries": [{ "enabled": is_on, "tripped": false, "entry": skill, "hostName": "office-docs" }],
            "secrets": [], "options": {}, "secretRefs": {}, "grants": [],
        })
    }

    fn publishes(&self, packages: &[Value]) {
        let list = json!({
            "v": 1, "revision": 1, "projectTrust": [], "enabledSkillDirs": [], "packages": packages,
        });
        write(&self.packages(), list.to_string());
    }

    fn packages(&self) -> PathBuf {
        self.root.join("packages.json")
    }

    fn kit(&self) -> DocumentKit {
        let layout = DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(self.root.join("data").to_str().unwrap()).unwrap(),
        };
        let layout = resolve_data_layout(&layout).unwrap();
        let app = self.root.join("app");
        let files = Arc::new(PinnedFiles::new(app.join(PINNED_FILES_MANIFEST), &layout, None));
        let [assets, scripts, python] = [ASSETS, SCRIPTS, OFFICE_PYTHON].map(|name| app.join(name));
        let root = self.data("document-runtime");
        fs::create_dir_all(&root).unwrap();
        DocumentKit {
            bootstrap: DocumentBootstrap::new(&python, &assets, &scripts, &root, Vec::new()).unwrap(),
            node: String::from("/app/node"),
            python,
            assets,
            scripts,
            office: files.named(&PinnedFileKey::new(PIN).unwrap()).unwrap(),
            files,
            root,
            packages: self.packages(),
            home: self.root.join("home"),
            template: OnceLock::new(),
        }
    }

    /// An engine that listens, with the project open.
    fn engine(&self, generation: u64) -> Engine {
        self.engine_of("acct_a", generation, 1_000)
    }

    /// The same of `account`, behind a pipe with room for so many notices.
    fn engine_of(&self, account: &str, generation: u64, room: usize) -> Engine {
        let account = AccountPartition::Account { account_id: AccountId::new(account).unwrap() };
        let (generation, in_use) = (EngineGeneration::new(generation), Arc::clone(&self.in_use));
        let documents = Documents::new(self.kit(), account, generation, in_use, Arc::clone(&self.drawer));
        let (tells, told) = mpsc::sync_channel(room);
        documents.speak_by(Box::new(move |notice| tells.send(notice).unwrap()));
        let engine = Engine { documents: Arc::new(documents), told };
        engine.opens(&self.place("project"), "first");
        engine
    }

    fn place(&self, folder: &str) -> DocumentPlace {
        let directory = self.root.join(folder);
        fs::create_dir_all(&directory).unwrap();
        DocumentPlace { directory: directory.to_str().unwrap().to_owned(), workspace: None }
    }

    fn caller(&self) -> DocumentCaller {
        DocumentCaller { location: self.place("project"), session: String::from("ses_1") }
    }

    /// The office program as an engine before this one left it.
    fn has_office(&self) -> PathBuf {
        let place = self.kit().root.join(PIN);
        write(&place.join("LibreOffice/Contents/MacOS/soffice"), "office");
        let pin = self.kit().office;
        let record = json!({ "pinId": PIN, "pinSha256": pin.sha256, "version": pin.version });
        write(&place.join("document-runtime.json"), record.to_string());
        place
    }
}

struct Engine {
    documents: Arc<Documents>,
    told: Receiver<DocumentNotice>,
}

impl Engine {
    fn opens(&self, location: &DocumentPlace, name: &str) {
        let (location, registration_id) = (location.clone(), name.to_owned());
        let asked = DocumentRequest::VerifyRegister { location, registration_id };
        assert_eq!(self.documents.at_once(&asked), Some(DocumentAnswer::Done));
    }

    fn closes(&self, location: &DocumentPlace, name: &str) {
        let (location, registration_id) = (location.clone(), name.to_owned());
        let asked = DocumentRequest::VerifyUnregister { location, registration_id };
        assert_eq!(self.documents.at_once(&asked), Some(DocumentAnswer::Done));
    }

    fn asks(&self, asked: &DocumentRequest) -> DocumentAnswer {
        self.documents.answer(asked, &Asking { request: 1, may_write: &|_| true, user_files: &|_| Ok(Vec::new()) })
    }

    fn environment(&self, caller: DocumentCaller) -> Result<DocumentEnvironment, String> {
        match self.asks(&DocumentRequest::Environment { caller }) {
            DocumentAnswer::Environment(environment) => Ok(*environment),
            DocumentAnswer::Failed(why) => Err(why),
            other => panic!("{other:?}"),
        }
    }

    fn defers(&self, check: &DeferredDocumentCheck) -> DocumentAnswer {
        self.asks(&DocumentRequest::Defer { input: Box::new(check.clone()) })
    }

    /// The chats of `location` go on with the checks that waited.
    fn goes_on_in(&self, location: &DocumentPlace) {
        self.documents.at_once(&DocumentRequest::ReadyRegister { location: location.clone() });
        self.documents.go_on_with_checks();
    }

    /// What it is told next, but for how far a download is.
    fn hears(&self) -> DocumentNotice {
        loop {
            let notice = self.told.recv_timeout(PATIENCE).unwrap();
            let download = DocumentRuntimeStage::Download;
            let is_progress = matches!(&notice, DocumentNotice::RuntimeChanged {
                state: DocumentRuntimeState::Preparing { stage, .. }, ..
            } if *stage == download);
            if !is_progress {
                return notice;
            }
        }
    }

    fn hears_state(&self) -> DocumentRuntimeState {
        match self.hears() {
            DocumentNotice::RuntimeChanged { state, .. } => state,
            other => panic!("{other:?}"),
        }
    }

    fn is_to_try(&self) -> OfficeTrial {
        match self.hears() {
            DocumentNotice::Verify(trial) => trial,
            other => panic!("{other:?}"),
        }
    }

    /// Tries out the program that is at `place`, which works.
    fn has_it_work(&self, place: &Path) {
        assert_eq!([self.hears_state(), self.hears_state()], [EXTRACT, VERIFY]);
        self.tried(&self.is_to_try(), "%PDF-1.7");
        assert_eq!(self.hears_state(), ready(place));
    }

    /// Says that the program made a document of `pdf`.
    fn tried(&self, trial: &OfficeTrial, pdf: &str) {
        let at = Path::new(&trial.job_root).join("verify-output/control.pdf");
        let outcome = OfficeTrialOutcome::Completed {
            version: String::from("26.8.3"),
            pdf_sha256: write(&at, pdf),
            pdf_path: at.to_str().unwrap().to_owned(),
            page_count: 1,
        };
        self.documents.tried(OfficeTrialReceipt { reference: trial.reference.clone(), outcome });
    }

    fn failed(&self, trial: &OfficeTrial) {
        let (detail, stderr) = (String::from("it broke"), String::from("why"));
        let outcome =
            OfficeTrialOutcome::Failed { reason: OfficeTrialFault::Conversion, detail, exit_code: Some(1), stderr };
        self.documents.tried(OfficeTrialReceipt { reference: trial.reference.clone(), outcome });
    }
}

const EXTRACT: DocumentRuntimeState = DocumentRuntimeState::preparing(DocumentRuntimeStage::Extract);
const VERIFY: DocumentRuntimeState = DocumentRuntimeState::preparing(DocumentRuntimeStage::Verify);

fn ready(place: &Path) -> DocumentRuntimeState {
    let executable = place.join("LibreOffice/Contents/MacOS/soffice").to_str().unwrap().to_owned();
    DocumentRuntimeState::Ready { version: String::from("26.8.3"), executable }
}

/// The names in `folder`.
fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
}

/// What the office program comes on.
fn office_image() -> Vec<u8> {
    let made = Bench::new(b"");
    write(&made.root.join("image/LibreOffice.app/Contents/MacOS/soffice"), "office");
    let image = made.root.join("office.dmg");
    let create = ["create", "-quiet", "-fs", "HFS+", "-volname", "cp-documents-test", "-srcfolder"];
    let hdiutil = Command::new("/usr/bin/hdiutil").args(create).arg(made.root.join("image")).arg(&image).status();
    assert!(hdiutil.unwrap().success());
    fs::read(&image).unwrap()
}

#[test]
fn the_office_program_is_tried_out_by_the_engine_before_anybody_hears_of_it() {
    let bench = Bench::new(&office_image());
    let engine = bench.engine(7);
    let environment = engine.environment(bench.caller()).unwrap();
    assert!(matches!(environment.render_state, DocumentRuntimeState::Preparing { .. }), "{environment:?}");
    assert_eq!(environment.skills, bench.root.join("package/skills/docs").to_str().unwrap());
    let work = bench.root.join("project/.document-output");
    assert_eq!((environment.work_root.as_str(), names(&work)), (work.to_str().unwrap(), vec![".gitignore".to_owned()]));
    assert_eq!(engine.hears_state(), EXTRACT);
    assert_eq!(engine.hears_state(), VERIFY);
    let host = json_at(&environment.python_environment.host);
    assert_eq!((&host["runtime"], &host["pinId"]), (&json!({ "phase": "preparing", "stage": "verify" }), &json!(PIN)));

    let trial = engine.is_to_try();
    let (runtime, job) = (Path::new(&trial.runtime_root), PathBuf::from(&trial.job_root));
    assert!(runtime.join("LibreOffice/Contents/MacOS/soffice").is_file() && !runtime.ends_with("26.8.3"));
    assert_eq!(json_at(job.join("verify.json"))["templateSha256"], json!(Sha256Digest::hash_bytes(b"a template")));
    assert!(job.join("fonts.conf").is_file() && job.join("profile/user/registrymodifications.xcu").is_file());
    // The word of another trial says nothing of this one.
    let mut other = trial.clone();
    other.reference.task_id = String::from("other");
    engine.failed(&other);
    engine.tried(&trial, "%PDF-1.7");
    let place = bench.data("document-runtime").join(PIN);
    assert_eq!(engine.hears_state(), ready(&place));
    assert!(!runtime.exists() && !job.exists(), "nothing of the trial stays");
    let later = json_at(&environment.python_environment.host);
    assert_eq!(later["runtime"]["phase"], "ready");
    assert!(later["sequence"].as_u64() > host["sequence"].as_u64());
    assert_eq!(engine.environment(bench.caller()).unwrap().render_state, ready(&place));

    // Another engine tries what is there, and has it unpacked again when it is damaged.
    let second = bench.engine(8);
    second.environment(bench.caller()).unwrap();
    assert_eq!([second.hears_state(), second.hears_state()], [EXTRACT, VERIFY]);
    let trial = second.is_to_try();
    assert_eq!(Path::new(&trial.runtime_root), place);
    second.failed(&trial);
    assert_eq!(second.hears_state(), VERIFY);
    let trial = second.is_to_try();
    assert_ne!(Path::new(&trial.runtime_root), place);
    // A document that is none is no proof.
    second.tried(&trial, "no document");
    let state = second.hears_state();
    let detail = String::from("LibreOffice verification PDF identity mismatch");
    assert_eq!(state, DocumentRuntimeState::Failed { failure: ConnectorLaunchFailure::Unknown { detail } });
    assert_eq!(names(&bench.data("document-runtime").join("libreoffice")), ["darwin-arm64"]);
}

#[test]
fn a_folder_that_closes_leaves_the_trial_to_another() {
    let bench = Bench::new(b"image");
    let place = bench.has_office();
    let engine = bench.engine(7);
    let (project, other) = (bench.place("project"), bench.place("other"));
    let host = engine.environment(bench.caller()).unwrap().python_environment.host;
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    let trial = engine.is_to_try();
    assert_eq!(trial.reference.location, project);
    engine.opens(&other, "second");
    engine.environment(DocumentCaller { location: other.clone(), session: String::from("ses_2") }).unwrap();
    // The name it had before is not the one it has now.
    engine.closes(&project, "older");
    assert_eq!(json_at(&host)["status"], "active");
    engine.closes(&project, "first");
    let said = json_at(&host);
    assert_eq!((&said["status"], &said["reason"]), (&json!("invalidated"), &json!("location-disposed")));
    assert_eq!(engine.hears(), DocumentNotice::VerifyCancelled(trial.reference));
    let trial = engine.is_to_try();
    assert_eq!(trial.reference.location, other);
    engine.tried(&trial, "%PDF-1.7");
    assert_eq!(engine.hears_state(), ready(&place));

    let refused = engine.asks(&DocumentRequest::PythonEnvironment { location: project });
    assert_eq!(
        refused,
        DocumentAnswer::Failed(String::from("document Python environment requires a live Location registration"))
    );
}

/// The only folder that needs the program closes while it is tried out, and the engine lives on. Nothing waits for another
/// folder then: what was unpacked goes, and the next that asks has it brought anew.
#[test]
fn an_office_program_that_nobody_needs_any_more_is_put_away() {
    let bench = Bench::new(&office_image());
    let engine = bench.engine(7);
    let project = bench.place("project");
    engine.environment(bench.caller()).unwrap();
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    let trial = engine.is_to_try();
    let left = [&trial.runtime_root, &trial.job_root].map(PathBuf::from);
    assert!(left.iter().all(|folder| folder.is_dir()));
    engine.closes(&project, "first");
    assert_eq!(engine.hears(), DocumentNotice::VerifyCancelled(trial.reference.clone()));
    engine.failed(&trial);
    until("it waits for a folder that nobody opens", || !engine.documents.now().is_brought);
    assert!(!left.iter().any(|folder| folder.exists()));
    // Nor does a chat that asks as its folder is gone have anything wait.
    assert!(engine.environment(bench.caller()).is_err());
    until("it waits for a folder that is gone", || !engine.documents.now().is_brought);
    // It may have got so far as to say that it unpacks.
    while engine.told.try_recv().is_ok() {}

    engine.opens(&project, "second");
    engine.environment(bench.caller()).unwrap();
    engine.has_it_work(&bench.data("document-runtime").join(PIN));
}

/// The same where only a check waits for the program, in a folder that is still to open and never does.
#[test]
fn an_office_program_that_no_check_waits_for_any_more_is_put_away() {
    let bench = Bench::new(b"image");
    let place = bench.has_office();
    let check = check(&bench);
    let engine = bench.engine(7);
    assert_eq!(engine.defers(&check), DocumentAnswer::Done);
    engine.closes(&check.location, "first");
    engine.goes_on_in(&check.location);
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    engine.documents.at_once(&DocumentRequest::ReadyUnregister { location: check.location.clone() });
    until("it waits for a folder that is gone", || !engine.documents.now().is_brought);

    engine.opens(&check.location, "second");
    engine.goes_on_in(&check.location);
    engine.has_it_work(&place);
}

#[test]
fn nothing_goes_on_for_an_engine_that_is_gone() {
    let bench = Bench::new(b"image");
    bench.has_office();
    let engine = bench.engine(7);
    let host = PathBuf::from(engine.environment(bench.caller()).unwrap().python_environment.host);
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    let job = PathBuf::from(engine.is_to_try().job_root);
    assert!(host.exists() && job.exists());
    assert_eq!(engine.documents.close(), EndState::Ended);
    assert!(!host.exists() && !job.exists());
    assert!(engine.told.try_recv().is_err());
    assert!(engine.environment(bench.caller()).is_err());
    // What an application that broke left behind goes with the next one.
    let left = bench.data("document-runtime").join("python-host/3/x/host.json");
    write(&left, "{}");
    bench.engine(9).environment(bench.caller()).unwrap();
    assert!(!left.exists());
}

#[cfg(unix)]
#[test]
fn a_chat_is_told_why_it_makes_no_documents() {
    let bench = Bench::new(b"image");
    let engine = bench.engine(7);
    let caller = || DocumentRequest::Environment { caller: bench.caller() };
    let may_write = |path: &Path| !path.ends_with(".document-output");
    let closed = Asking { request: 1, may_write: &may_write, user_files: &|_| Ok(Vec::new()) };
    let refused = engine.documents.answer(&caller(), &closed);
    assert_eq!(refused, DocumentAnswer::Failed(String::from("document work root is a protected location")));
    assert_eq!(names(&bench.root.join("project")), Vec::<String>::new());

    let work = bench.root.join("project/.document-output");
    symlink(&bench.root, &work).unwrap();
    let refused = engine.environment(bench.caller()).unwrap_err();
    assert_eq!(refused, ".document-output is not a folder of its own");
    assert!(!bench.root.join(".gitignore").exists());
    fs::remove_file(&work).unwrap();

    bench.installs(false);
    let refused = engine.environment(bench.caller()).unwrap_err();
    assert_eq!(
        refused,
        "document environment unavailable: the Office documents plugin is turned off; install or turn it on in the \
         Customization Center"
    );
    bench.publishes(&[]);
    let why = || engine.environment(bench.caller()).unwrap_err();
    assert!(why().contains("the Office documents plugin is not installed; install or turn it on"), "{}", why());

    // What a list does not say that cannot be read is not said: installing it again would change nothing.
    let office = bench.package("package:office", true);
    for list in ["", "{\"v\":1,\"packages\":[", "{\"v\":2}"] {
        write(&bench.packages(), list);
        assert!(why().contains("the list of installed plugins cannot be read; restart the application"), "{}", why());
    }
    // Nobody can say which of two that claim to be it is, nor what one is that is no whole record.
    let mut partial = office.clone();
    partial.as_object_mut().unwrap().remove("provider");
    for packages in [vec![office.clone(), office.clone()], vec![partial]] {
        bench.publishes(&packages);
        assert!(why().contains("the record of the Office documents plugin is damaged; remove it"), "{}", why());
    }

    // The same installation with a file that is not the one that was packed.
    bench.installs(true);
    bench.asset("templates/a.docx", "another");
    let refused = bench.engine(8).environment(bench.caller()).unwrap_err();
    assert_eq!(refused, "the bundled document files are not what was packed");
}

/// A document of the project with one page drawn of it, as the tools of the engine leave them.
struct Drawn {
    artifact: DocumentArtifact,
    request: DocumentRenderRequest,
    job: PathBuf,
}

fn drawn(bench: &Bench) -> Drawn {
    let source = bench.root.join("project/a.docx");
    let source_sha256 = write(&source, "a document");
    let archive = bench.root.join("project/.document-output/check_1");
    let job = archive.join("0/render_1");
    let page = job.join("page-1.png");
    let pdf = job.join("a.pdf");
    let path = source.to_str().unwrap().to_owned();
    let artifact = DocumentArtifact {
        check_id: String::from("check_1"),
        kind: DocumentKind::Docx,
        source_path: path.clone(),
        source_sha256,
        artifact_path: pdf.to_str().unwrap().to_owned(),
        artifact_sha256: write(&pdf, "%PDF-"),
    };
    let request = DocumentRenderRequest {
        kind: DocumentKind::Docx,
        path,
        output_path: None,
        dpi: None,
        viewport: None,
        template_path: None,
    };
    let page = json!({ "number": 1, "path": page, "sha256": write(&page, "a page"), "width": 1, "height": 1 });
    let mut receipt = serde_json::to_value(&artifact).unwrap();
    for (name, value) in
        [("id", json!("render_1")), ("revision", json!(0)), ("pageCount", json!(1)), ("pages", json!([page]))]
    {
        receipt[name] = value;
    }
    write(&job.join("receipt.json"), receipt.to_string());
    let identity = json!({ "caller": bench.caller(), "request": request });
    write(&archive.join("identity.json"), identity.to_string());
    let view = json!({ "page": 1, "path": page["path"], "sha256": page["sha256"], "inspected": true });
    write(&job.join("read-evidence.json"), json!({ "sessionID": "ses_1", "views": [view] }).to_string());
    Drawn { artifact, request, job }
}

/// The check of that document, which its chat asks for before the office program is there.
fn check(bench: &Bench) -> DeferredDocumentCheck {
    let Drawn { artifact, request, .. } = drawn(bench);
    DeferredDocumentCheck {
        id: String::from("check_1"),
        location: bench.place("project"),
        session: String::from("ses_1"),
        notification: String::from("msg_1"),
        source_sha256: artifact.source_sha256,
        request,
        artifact,
        revision: 0,
        state: DeferredCheckState::Admitted,
        report: None,
    }
}

#[test]
fn a_check_that_waited_goes_on_in_its_chat_once() {
    let bench = Bench::new(b"image");
    let place = bench.has_office();
    let check = check(&bench);
    let kept = || json_at(bench.data("document-runtime").join("checks/check_1.json"));
    let engine = bench.engine(7);
    let of_another = DeferredDocumentCheck { session: String::from("ses_2"), ..check.clone() };
    assert!(matches!(engine.defers(&of_another), DocumentAnswer::Failed(_)), "it is not the check of that chat");
    assert_eq!(engine.defers(&check), DocumentAnswer::Done);
    assert_eq!(kept()["state"], "waiting-runtime");
    // Nobody goes on with it here, and the application ends.
    assert_eq!(engine.documents.close(), EndState::Ended);

    let engine = bench.engine(8);
    engine.goes_on_in(&check.location);
    engine.has_it_work(&place);
    let told = DeferredDocumentCheck { state: DeferredCheckState::Admitting, ..check.clone() };
    assert_eq!(engine.hears(), DocumentNotice::CheckReady(Box::new(told.clone())));
    // It is told again only to a folder that was opened again.
    engine.documents.go_on_with_checks();
    assert!(engine.told.try_recv().is_err());
    engine.documents.at_once(&DocumentRequest::ReadyUnregister { location: check.location.clone() });
    engine.goes_on_in(&check.location);
    assert_eq!(engine.hears(), DocumentNotice::CheckReady(Box::new(told)));
    let admitted = |notification: &str| CheckAdmission::Admitted {
        check: check.id.clone(),
        notification: notification.to_owned(),
    };
    engine.documents.admitted(&check.location, &admitted("msg_1"));
    assert_eq!(kept()["state"], "admitted");
    engine.documents.go_on_with_checks();
    assert!(engine.told.try_recv().is_err());
}

/// Going on with a check is a turn somebody pays for. One that waits is of the account it was asked for by: the engine of
/// another is not told of it and has no office program brought here for it. That account finds it as it was. Another
/// that asks for it in that chat too has it as its own.
#[test]
fn a_check_that_waited_goes_on_only_for_the_account_that_asked_for_it() {
    let bench = Bench::new(b"image");
    let place = bench.has_office();
    let check = check(&bench);
    let kept = || fs::read_to_string(bench.data("document-runtime").join("checks/check_1.json")).unwrap();
    let first = bench.engine(7);
    assert_eq!(first.defers(&check), DocumentAnswer::Done);
    assert_eq!(first.documents.close(), EndState::Ended);
    let waits = kept();

    // Another account signed in, opened the same folder and makes documents itself.
    let other = bench.engine_of("acct_b", 8, 1_000);
    other.goes_on_in(&check.location);
    assert_eq!(other.documents.now().waiting, BTreeSet::new());
    other.environment(bench.caller()).unwrap();
    other.has_it_work(&place);
    other.documents.go_on_with_checks();
    assert_eq!((other.told.try_recv().ok(), kept()), (None, waits));
    assert_eq!(other.documents.close(), EndState::Ended);

    let told = DocumentNotice::CheckReady(Box::new(DeferredDocumentCheck {
        state: DeferredCheckState::Admitting,
        ..check.clone()
    }));
    let back = bench.engine(9);
    back.goes_on_in(&check.location);
    back.has_it_work(&place);
    assert_eq!(back.hears(), told);
    assert_eq!(back.documents.close(), EndState::Ended);

    let other = bench.engine_of("acct_b", 10, 1_000);
    assert_eq!(other.defers(&check), DocumentAnswer::Done);
    other.goes_on_in(&check.location);
    other.has_it_work(&place);
    assert_eq!(other.hears(), told);
}

/// Waits until `is_so`.
fn until(what: &str, is_so: impl Fn() -> bool) {
    let until = Instant::now() + PATIENCE;
    while !is_so() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// An engine crashed as its office program was found to work, and a container of it does not go. It makes room for the
/// next one all the same, and a data clear is told that it is there until it has gone: what went on for the engine
/// until then leaves nothing in the folder the next one makes its documents in.
#[test]
fn an_engine_that_crashed_is_gone_only_when_nothing_goes_on_for_it() {
    let bench = Bench::new(b"image");
    let place = bench.has_office();
    let check = check(&bench);
    // It takes what it is told only as somebody listens.
    let engine = bench.engine_of("acct_a", 7, 0);
    assert_eq!(engine.defers(&check), DocumentAnswer::Done);
    let ending = EndingEngine::new(&bench.root.join("data"), Arc::clone(&engine.documents));
    engine.goes_on_in(&check.location);
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    engine.tried(&engine.is_to_try(), "%PDF-1.7");
    until("the trial", || engine.documents.now().office.is_ready());
    // Its documents are about to say so, and then to go on with the check.
    let broke = Instant::now();
    let sees = ending.breaks();
    let stopped = ending.stops();
    let waited = broke.elapsed();
    let still = ending.left_over();
    ending.container_goes();
    assert_eq!((stopped, still, ending.left_over()), (StopReport::Outlived, EndState::StillThere, EndState::Ended));
    // Whoever saw that and whoever has it end wait for it at the same time.
    assert!((GONE_WITHIN..GONE_WITHIN * 2).contains(&waited), "its container was waited for {waited:?}");

    let documents = bench.data("document-runtime");
    fs::remove_dir_all(&documents).unwrap();
    bench.kit();
    assert_eq!(engine.hears_state(), ready(&place));
    // What it was about to do is done once it is told of the check, or nobody has the documents any more.
    until("the end of what went on", || Arc::strong_count(&engine.documents) == 1 || engine.told.try_recv().is_ok());
    assert_eq!(
        names(&documents),
        Vec::<String>::new(),
        "{:?}",
        fs::read_to_string(documents.join("checks/check_1.json"))
    );
    sees.join().unwrap();
}

/// What is brought here for an engine stands still for longer than this app waits for it, just before it makes the
/// folder it tries the program in. Until it has ended the data root may not be emptied: it would write into the next.
#[test]
fn an_office_program_that_is_still_brought_here_is_not_put_away() {
    let bench = Bench::new(b"image");
    bench.has_office();
    let engine = bench.engine(7);
    let ending = EndingEngine::new(&bench.root.join("data"), Arc::clone(&engine.documents));
    engine.closes(&bench.place("project"), "first");
    engine.documents.need_office(&bench.place("project"));
    assert_eq!([engine.hears_state(), engine.hears_state()], [EXTRACT, VERIFY]);
    let stands = lock(&bench.in_use.0);
    engine.opens(&bench.place("project"), "second");
    let jobs = bench.data("document-runtime").join("jobs");
    until("the folder of the trials", || jobs.is_dir());
    ending.container_goes();
    let sees = ending.breaks();
    let (stopped, still) = (ending.stops(), ending.left_over());
    drop(stands);
    until("the end of it", || ending.left_over() == EndState::Ended);
    assert_eq!((stopped, still), (StopReport::Outlived, EndState::StillThere));
    assert_eq!(names(&jobs), Vec::<String>::new());
    sees.join().unwrap();
}

#[test]
fn what_the_model_saw_counts_for_the_pages_it_was_shown() {
    let bench = Bench::new(b"image");
    let engine = bench.engine(7);
    let Drawn { artifact, job, .. } = drawn(&bench);
    let report = DocumentCheckReport {
        check_id: String::from("check_1"),
        render_id: String::from("render_1"),
        revision: 0,
        is_final: true,
        inspected_pages: vec![1],
        uninspected: Vec::new(),
        observations: vec![DocumentIssue { page: 1, detail: String::from("fine") }],
        fixes: Vec::new(),
        remaining: Vec::new(),
        formula_check: None,
    };
    let record = |report: &DocumentCheckReport| {
        let (check_id, report) = (String::from("check_1"), report.clone());
        let input = CheckRecord { caller: bench.caller(), check_id, report };
        match engine.asks(&DocumentRequest::RecordCheck { input: Box::new(input) }) {
            DocumentAnswer::Done => String::from("kept"),
            DocumentAnswer::Failed(why) => why,
            other => panic!("{other:?}"),
        }
    };
    let twice = UninspectedPage { page: 1, reason: String::from("again") };
    let twice = DocumentCheckReport { uninspected: vec![twice], ..report.clone() };
    assert_eq!(record(&twice), "document check must account for each rendered page exactly once");
    let evidence = fs::read(job.join("read-evidence.json")).unwrap();
    let unread = String::from_utf8(evidence.clone()).unwrap().replace(r#""inspected":true"#, r#""inspected":false"#);
    write(&job.join("read-evidence.json"), unread);
    assert_eq!(record(&report), "document inspection has no successful visual evidence");
    write(&job.join("read-evidence.json"), evidence);
    write(&job.join("page-1.png"), "another page");
    assert_eq!(record(&report), "document page changed since rendering");
    write(&job.join("page-1.png"), "a page");
    write(Path::new(&artifact.source_path), "changed");
    assert_eq!(record(&report), "document source changed since rendering");
    write(Path::new(&artifact.source_path), "a document");
    assert!(!job.join("check.json").exists());
    assert_eq!(record(&report), "kept");
    assert_eq!(json_at(job.join("check.json")), serde_json::to_value(&report).unwrap());
}

/// A page that never gets ready. It says when it was opened.
struct NeverReady(mpsc::SyncSender<()>);

struct Waits(SealedPage);

impl PagePort for NeverReady {
    fn version(&self) -> String {
        String::from("1")
    }

    fn open_unseen<'a>(&'a self, page: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble> {
        self.0.send(()).unwrap();
        Ok(Box::new(Waits(page)))
    }
}

impl UnseenPage for Waits {
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble> {
        let deadline = Instant::now() + PATIENCE;
        while !self.0.stop.is_cancelled() {
            assert!(Instant::now() < deadline, "nobody ended it");
            thread::sleep(Duration::from_millis(2));
        }
        Err(PageTrouble::Over)
    }

    fn canvas(&mut self, _: PageSize) -> Result<Picture, PageTrouble> {
        Err(PageTrouble::NoView)
    }

    fn piece(&mut self, _: u32, _: PageSize) -> Result<Picture, PageTrouble> {
        Err(PageTrouble::NoView)
    }

    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble> {
        Err(PageTrouble::NoView)
    }
}

/// A page of HTML is drawn for an engine as long as that is there, and what kept it from being drawn is told in the words
/// of the engine.
#[test]
fn a_page_that_is_drawn_ends_with_the_engine_that_asked_for_it() {
    let bench = Bench::new(b"image");
    let engine = bench.engine(7);
    let documents = Arc::clone(&engine.documents);
    let page = bench.root.join("project/page.html");
    let source = write(&page, "<p>");
    let asked = |source_sha256| {
        let request = DocumentRenderRequest {
            kind: DocumentKind::Html,
            path: page.to_str().unwrap().to_owned(),
            output_path: None,
            dpi: None,
            viewport: None,
            template_path: None,
        };
        let (caller, check_id) = (bench.caller(), String::from("chk_1"));
        let input = Box::new(PageRender { caller, check_id, revision: 0, request, source_sha256 });
        let host = Asking { request: 1, may_write: &|_| true, user_files: &|_| Ok(Vec::new()) };
        match documents.answer(&DocumentRequest::RenderPage { input }, &host) {
            DocumentAnswer::NotRendered { code, detail, artifact } => (code, detail, artifact.is_some()),
            other => panic!("{other:?}"),
        }
    };
    let nothing_draws = String::from("this computer does not draw pages of HTML now");
    assert_eq!(asked(source), (RenderFault::Runtime, nothing_draws, false));

    let (opens, opened) = mpsc::sync_channel(1);
    assert!(bench.drawer.set(Arc::new(NeverReady(opens))).is_ok());
    assert_eq!(asked(Sha256Digest::hash_bytes(b"another")).0, RenderFault::SourceChanged);
    assert!(opened.try_recv().is_err(), "it is not opened");
    let late = (RenderFault::Timeout, String::from("HTML document rendering timeout"), true);
    thread::scope(|scope| {
        let waits = scope.spawn(|| asked(source));
        opened.recv_timeout(PATIENCE).unwrap();
        assert_eq!(documents.close(), EndState::Ended);
        assert_eq!(waits.join().unwrap(), late);
    });
    assert_eq!(asked(source).0, RenderFault::Timeout);
    assert!(opened.try_recv().is_err(), "nothing is opened for an engine that is gone");
}

/// The office program is never fetched for a preview, and the engine is not asked without it. What it says it made is
/// looked at before it is shown, and drawn once for one presentation and one program.
#[test]
fn slides_are_drawn_with_the_office_program_that_is_there_and_kept() {
    let bench = Bench::new(b"an image");
    let platform = json!({ "schemaVersion": 1, "platform": "darwin-arm64", "pinSet": "0".repeat(64), "files": {} });
    write(&bench.root.join("app/connector-launchers/runtime.json"), platform.to_string());
    let layout = resolve_data_layout(&DataRootLayout {
        channel: BuildChannel::Dev,
        root: DataRoot::new(bench.root.join("data").to_str().unwrap()).unwrap(),
    });
    let kit = SlideKit::of(&bench.kit().files, &bench.root.join("app"), &layout.unwrap());
    let job = |deck: &str| SlidesJob {
        window: WindowId::new(1),
        request: PreviewRequestId::new(1),
        folder: CanonicalDirectory::new(bench.root.join("project").to_str().unwrap()).unwrap(),
        file: bench.root.join("project/deck.pptx"),
        source_digest: Sha256Digest::hash_bytes(deck.as_bytes()),
        cancel: CancellationToken::new(),
    };
    let nobody = |_: &Programs| -> Option<SlidesMade> { panic!("nobody is asked") };
    let jobs = bench.data("document-runtime/jobs");
    let cache = bench.root.join("data/cache/office-preview");
    let makes = |name: &str, pdf: &str, sha256: Sha256Digest| {
        let folder = jobs.join(name);
        write(&folder.join("out/deck.pdf"), pdf);
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        Some(SlidesMade { job_root: text(&folder), pdf_path: text(&folder.join("out/deck.pdf")), pdf_sha256: sha256 })
    };
    let of = |pdf: &str| Sha256Digest::hash_bytes(pdf.as_bytes());

    assert_eq!(kit.slides(&job("a"), nobody), None, "it does not lie here");
    let place = bench.has_office();
    let gone = job("a");
    gone.cancel.cancel();
    assert_eq!(kit.slides(&gone, nobody), None);

    write(&jobs.join("preview-old/render.json"), "of an application that is gone");
    write(&jobs.join("verify-1/verify.json"), "of a trial");
    let drawn = kit.slides(&job("a"), |programs| {
        assert_eq!(programs.office, place.join("LibreOffice/Contents/MacOS/soffice"));
        assert_eq!(programs.python, bench.root.join("app/office-runtime/bin/python3"));
        assert_eq!(names(&jobs), ["verify-1"]);
        makes("preview-1", "%PDF-1", of("%PDF-1"))
    });
    assert_eq!(drawn.as_ref().map(DrawnSlides::bytes), Some(b"%PDF-1".as_slice()));
    assert_eq!((names(&jobs), names(&cache).len()), (vec![String::from("verify-1")], 1));
    assert_eq!(kit.slides(&job("a"), nobody), drawn, "it is drawn once");
    // What is kept is damaged: it is drawn again.
    write(&cache.join(&names(&cache)[0]), "nothing");
    assert_eq!(kit.slides(&job("a"), |_| makes("preview-2", "%PDF-2", of("%PDF-2"))).unwrap().bytes(), b"%PDF-2");

    let elsewhere = SlidesMade {
        job_root: jobs.join("preview-3").to_str().unwrap().to_owned(),
        pdf_path: bench.root.join("project/private.pdf").to_str().unwrap().to_owned(),
        pdf_sha256: write(&bench.root.join("project/private.pdf"), "%PDF-private"),
    };
    fs::create_dir_all(jobs.join("preview-3")).unwrap();
    assert_eq!(kit.slides(&job("b"), |_| Some(elsewhere)), None, "a file of the user");
    assert_eq!(kit.slides(&job("b"), |_| makes("preview-4", "%PDF-4", of("%PDF-5"))), None, "another one");
    assert_eq!(kit.slides(&job("b"), |_| makes("preview-5", "<html>", of("<html>"))), None, "no PDF");
    assert_eq!(kit.slides(&job("b"), |_| None), None);
    assert_eq!((names(&jobs), names(&cache).len()), (vec![String::from("verify-1")], 1), "their folders go");
    // A folder that is no such job stays where it is.
    assert_eq!(kit.slides(&job("b"), |_| makes("verify-1", "%PDF-6", of("%PDF-6"))), None);
    assert_eq!(names(&jobs), ["verify-1"]);
}

/// Its Python has to be one that can be run, and what the connectors are has to lie in the application.
#[cfg(unix)]
#[test]
fn the_document_runtime_is_there_when_its_python_can_be_run_and_the_connectors_are_its_own() {
    let bench = Bench::new(b"an image");
    let (app, data) = (bench.root.join("app"), bench.root.join("data"));
    let root = DataRoot::new(data.to_str().unwrap()).unwrap();
    let layout = resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
    let kit = SlideKit::of(&bench.kit().files, &app, &layout);
    let (python, server) = (app.join(OFFICE_PYTHON), app.join(OFFICE_SERVER));
    let can_be_run = |mode| fs::set_permissions(&python, fs::Permissions::from_mode(mode)).unwrap();

    can_be_run(0o755);
    assert!(!kit.has_runtime(), "the connectors are missing");
    write(&server, "the connectors");
    assert!(kit.has_runtime());
    can_be_run(0o644);
    assert!(!kit.has_runtime(), "nobody can run it");
    can_be_run(0o755);
    let elsewhere = bench.root.join("elsewhere.py");
    fs::rename(&server, &elsewhere).unwrap();
    symlink(&elsewhere, &server).unwrap();
    assert!(!kit.has_runtime(), "they are none of the application");
    fs::remove_file(&server).unwrap();
    fs::rename(&elsewhere, &server).unwrap();
    fs::remove_file(&python).unwrap();
    assert!(!kit.has_runtime(), "it is gone");
}
