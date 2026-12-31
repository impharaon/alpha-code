//! What the document tools of an engine have their host do. The tools run in the fence and make documents there with
//! what the installation brings; the host tells them where that is, has the office program there that draws and
//! calculates ([`office`]), says so to the connectors that work on sheets ([`projection`]) and keeps the checks of
//! documents that were finished before it was there ([`checks`]).
//!
//! What runs in the fence may write nearly every folder this works in, so no link is followed to write anything.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::sidecar_wire::{
    DocumentAnswer, DocumentBootstrap, DocumentCaller, DocumentEnvironment, DocumentKind, DocumentNotice,
    DocumentPlace, DocumentPythonEnvironment, DocumentRequest, DocumentRuntimeStage, DocumentRuntimeState,
    DocumentUserFile, DocumentViewport, LauncherPlatform, PageRender, PinnedArchive, RenderFault, UserFilesQuestion,
};
use codepuppy_extensions::published::{NoList, PublishedPackage};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_platform::crypto::{OsSecretSource, mint_token};
use codepuppy_platform::fs_identity::digest_contained_file;
use codepuppy_platform::own_files;
use codepuppy_platform::page_files::PageRequestFiles;
use codepuppy_platform::process::EndState;
use codepuppy_platform::{PackedPrograms, host_target};
use codepuppy_preview::{NotDrawn, PageFault, PageOrder, PagePort, PageSize, PageUse, PagesUnderWay};
use codepuppy_storage::relative_path;
use codepuppy_storage::runtime_snapshot::read_published;
use serde::Deserialize;
use serde_json::Value;

use self::checks::KeptCheck;
use self::office::Trial;
pub(super) use self::office::{UnpackedOffice, unpacked_office};
use self::projection::Projection;
pub(super) use self::slides::EngineSlides;
pub use self::slides::SlideKit;
use super::pinned_files::{PinnedFile, PinnedFiles};
use super::services::Services;
use crate::runtime::lock;

mod checks;
mod office;
mod projection;
mod slides;

const ASSETS: &str = "document-assets";
const SCRIPTS: &str = "document-runtime";
const OFFICE_PYTHON: &str = PackedPrograms::of(host_target()).office_python;
/// What every connector for documents is, each with its own word.
const OFFICE_SERVER: &str = "office-mcp/server.py";
/// The files among the assets by name and digest, and the templates of the installation.
const ASSETS_LIST: &str = "assets.json";
/// Where a folder keeps what is made and looked at on the way to a document (`DOCUMENT_WORK_DIR`).
const WORK: &str = ".document-output";
/// What the manifest of the installation calls the office program.
const OFFICE_FAMILY: &str = "libreoffice";
/// The package that brings the skills for documents, and the one that leads to the others.
const OFFICE_PACKAGE: &str = "package:office";
const OFFICE_SKILL: &str = "office-docs";

fn text(path: &Path) -> Result<String, String> {
    path.to_str().map(str::to_owned).ok_or_else(|| String::from("a document path is not Unicode"))
}

fn said(error: io::Error) -> String {
    error.to_string()
}

/// A name nobody has yet.
fn fresh_name() -> Result<String, String> {
    mint_token(&OsSecretSource).map(|name| name.expose_secret()[..32].to_owned()).map_err(said)
}

fn own_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    own_files::own_folder(parent, name).map_err(said)
}

fn put(folder: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    own_files::put(folder, name, bytes).map_err(said)
}

fn put_json(folder: &Path, name: &str, value: &impl serde::Serialize) -> Result<(), String> {
    put(folder, name, &serde_json::to_vec(value).map_err(|error| error.to_string())?)
}

// ── what an installation has for documents ───────────────────────────────────────────────────

#[derive(Deserialize)]
struct ListedAsset {
    path: String,
    sha256: Sha256Digest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetsList {
    schema_version: u32,
    files: Vec<ListedAsset>,
    templates: BTreeMap<String, ListedAsset>,
}

/// The template the office program is tried out with.
struct Template {
    path: PathBuf,
    sha256: Sha256Digest,
}

/// The programs and files an installation makes documents with, and where it works with them.
pub(super) struct DocumentKit {
    node: String,
    python: PathBuf,
    assets: PathBuf,
    scripts: PathBuf,
    /// The office program for this computer.
    office: PinnedFile,
    files: Arc<PinnedFiles>,
    /// What the engine is told of all this as it starts.
    bootstrap: DocumentBootstrap,
    /// Where it works in the data root, by its real path.
    root: PathBuf,
    /// The installed packages, as the engine reads them.
    packages: PathBuf,
    home: PathBuf,
    template: OnceLock<Option<Template>>,
}

/// The office program among `files` for `platform`.
pub(super) fn office_file(files: Vec<PinnedFile>, platform: LauncherPlatform) -> Option<PinnedFile> {
    // It comes as a disk image of this system, and in no other form that is unpacked here.
    let is_unpacked = platform == LauncherPlatform::MacOsArm64;
    let mut files = files.into_iter().filter(|_| is_unpacked);
    files.find(|file| file.family == OFFICE_FAMILY && file.target == platform.as_str())
}

impl DocumentKit {
    /// What the installation of `services` has for an engine that works on `data_root`, for the user whose home is
    /// `home`. `None` for one without it.
    pub fn of(
        services: &Services,
        files: &Arc<PinnedFiles>,
        data_root: &CanonicalDirectory,
        home: &Path,
    ) -> Option<Self> {
        let resources = services.resources();
        let platform = services.launchers().platform();
        let office = office_file(files.listed()?, platform)?;
        let [assets, scripts] = [ASSETS, SCRIPTS].map(|name| resources.join(name));
        let python = own_files::real(&resources.join(OFFICE_PYTHON)).ok()?;
        if !assets.join(ASSETS_LIST).is_file() || !scripts.is_dir() {
            return None;
        }
        let folder = Path::new(relative_path(LayoutKey::DocumentRuntime)).iter();
        let root = PathBuf::from(data_root.as_str());
        let root = folder.map(|part| part.to_str()).try_fold(root, |root, part| own_folder(&root, part?).ok())?;
        let archive = PinnedArchive {
            id: office.id.clone(),
            family: OFFICE_FAMILY,
            target: platform,
            version: office.version.clone(),
            origin_url: office.origin_url.clone(),
            sha256: office.sha256.to_hex(),
            bytes: office.bytes,
            provenance_url: office.provenance_url.clone(),
        };
        Some(Self {
            bootstrap: DocumentBootstrap::new(&python, &assets, &scripts, &root, vec![archive]).ok()?,
            node: services.launchers().node().to_owned(),
            python,
            assets,
            scripts,
            office,
            files: Arc::clone(files),
            packages: Path::new(data_root.as_str()).join(relative_path(LayoutKey::RuntimeSnapshot)),
            root,
            home: home.to_path_buf(),
            template: OnceLock::new(),
        })
    }

    /// The template of the installation, once every file among the assets was found to be what was packed.
    fn template(&self) -> Result<&Template, String> {
        let checked = self.template.get_or_init(|| {
            let bytes = own_files::read(&self.assets.join(ASSETS_LIST)).ok()?;
            let mut list: AssetsList = serde_json::from_slice(&bytes).ok()?;
            let is = |file: &ListedAsset| {
                let found = digest_contained_file(&self.assets, Path::new(&file.path));
                found.is_ok_and(|(_, sha256)| sha256 == file.sha256)
            };
            let ListedAsset { path, sha256 } = list.templates.remove("docx")?;
            let is_whole = list.schema_version == 1 && !list.files.is_empty() && list.files.iter().all(is);
            is_whole.then(|| Template { path: self.assets.join(path), sha256 })
        });
        checked.as_ref().ok_or_else(|| String::from("the bundled document files are not what was packed"))
    }

    /// The folder of the skill that leads to all others for documents, of the installed package.
    fn skills(&self) -> Result<String, String> {
        let unavailable = |why: &str| format!("document environment unavailable: {why}");
        let place = "in the Customization Center";
        let absent =
            || unavailable(&format!("the Office documents plugin is not installed; install or turn it on {place}"));
        let list = read_published(&self.packages).map_err(|none| match none {
            NoList::Missing => absent(),
            // The application publishes it anew when it starts.
            NoList::Unreadable | NoList::Damaged | NoList::OtherVersion => {
                unavailable("the list of installed plugins cannot be read; restart the application")
            }
        })?;
        let is_office = |package: &&PublishedPackage| package.id() == OFFICE_PACKAGE && package.project().is_none();
        let office = list.packages.iter().find(is_office).ok_or_else(|| {
            let is_refused = list.refused.iter().any(|refused| refused.id.as_deref() == Some(OFFICE_PACKAGE));
            let damaged = "the record of the Office documents plugin is damaged; remove it and install it again";
            if is_refused { unavailable(&format!("{damaged} {place}")) } else { absent() }
        })?;
        let is = |of: &Value, name: &str, what: &str| of.get(name).and_then(Value::as_str) == Some(what);
        let mut parts = office.parts();
        let skill = parts.find(|part| is(part.entry, "kind", "skill") && is(part.entry, "sourceName", OFFICE_SKILL));
        let no_skill = || unavailable("the Office documents plugin has no office-docs skill; install it again");
        let skill = skill.ok_or_else(no_skill)?;
        if !skill.is_live {
            let off = format!("the Office documents plugin is turned off; install or turn it on {place}");
            return Err(unavailable(&off));
        }
        let folder = skill.entry.get("directory").and_then(Value::as_str).map(|folder| office.root().join(folder));
        text(&folder.and_then(|folder| own_files::real(&folder).ok()).ok_or_else(no_skill)?)
    }
}

// ── the folders every engine of a data root shares ───────────────────────────────────────────

/// The folders the engines of one data root work in now. What nobody uses is left behind by an engine, or an
/// application, that is gone.
#[derive(Default)]
pub(super) struct InUse(Mutex<BTreeSet<PathBuf>>);

/// A folder that goes when nobody uses it any more.
struct Used {
    folder: PathBuf,
    by: Arc<InUse>,
}

impl InUse {
    /// The new folder `name` of `parent`, and nobody else's.
    fn take(self: &Arc<Self>, parent: &Path, name: &str) -> Result<Used, String> {
        let mut used = lock(&self.0);
        let folder = own_folder(parent, name)?;
        used.insert(folder.clone());
        Ok(Used { folder, by: Arc::clone(self) })
    }

    /// Removes the folders of `parent` whose name begins with `begins` and that nobody uses.
    fn clear(&self, parent: &Path, begins: &str) {
        let used = lock(&self.0);
        let left_behind = own_files::entries(parent).into_iter().filter(|entry| entry.name.starts_with(begins));
        for folder in left_behind.map(|entry| parent.join(entry.name)).filter(|folder| !used.contains(folder)) {
            codepuppy_platform::disk_image::discard_copy(&folder).ok();
        }
    }
}

impl Drop for Used {
    fn drop(&mut self) {
        let mut used = lock(&self.by.0);
        codepuppy_platform::disk_image::discard_copy(&self.folder).ok();
        used.remove(&self.folder);
    }
}

// ── the documents of one engine ──────────────────────────────────────────────────────────────

/// What draws pages of HTML, once the host has it.
pub(super) type PageDrawer = Arc<OnceLock<Arc<dyn PagePort>>>;

/// What is known of the engine that asks.
pub(super) struct Asking<'a> {
    /// The number of its request.
    pub request: u64,
    /// Whether it may write there itself: the host writes nothing for it that it could not.
    pub may_write: &'a dyn Fn(&Path) -> bool,
    pub user_files: &'a dyn Fn(&UserFilesQuestion) -> Result<Vec<DocumentUserFile>, String>,
}

/// Tells the engine something.
pub(super) type Tells = Box<dyn Fn(DocumentNotice) + Send + Sync>;

/// The documents of one engine, from before it runs until it is gone.
pub(super) struct Documents {
    kit: DocumentKit,
    /// Whose engine it is.
    account: AccountPartition,
    generation: EngineGeneration,
    in_use: Arc<InUse>,
    drawer: PageDrawer,
    /// The pages of HTML that are drawn for it now.
    pages: PagesUnderWay,
    tells: OnceLock<Tells>,
    now: Mutex<Now>,
    /// Something of it moved.
    moved: Condvar,
}

struct Now {
    office: DocumentRuntimeState,
    /// Counts what was said of it.
    said: u64,
    /// Somebody has it brought here.
    is_brought: bool,
    /// The folders the engine has open, each with the name it tries out the office program under.
    open: BTreeMap<DocumentPlace, String>,
    /// The folders that need it and are not gone. One may ask before it is open.
    waiting: BTreeSet<DocumentPlace>,
    trial: Option<Trial>,
    /// Where the connectors of a folder read what counts of it. They lie in the folder of this engine.
    projections: BTreeMap<DocumentPlace, Projection>,
    projected: Option<Used>,
    /// The checks that wait for it or were gone on with; `None` before they were read.
    checks: Option<BTreeMap<String, KeptCheck>>,
    /// The folders whose chats go on with a check, and the checks the engine was told of and has not answered.
    goes_on: BTreeSet<DocumentPlace>,
    told: BTreeSet<String>,
    is_closed: bool,
    /// Until when that is waited for which is brought here as this is closed.
    put_away_by: Option<Instant>,
}

impl Documents {
    pub fn new(
        kit: DocumentKit,
        account: AccountPartition,
        generation: EngineGeneration,
        in_use: Arc<InUse>,
        drawer: PageDrawer,
    ) -> Self {
        let now = Now {
            office: DocumentRuntimeState::preparing(DocumentRuntimeStage::Download),
            said: 0,
            is_brought: false,
            open: BTreeMap::new(),
            waiting: BTreeSet::new(),
            trial: None,
            projections: BTreeMap::new(),
            projected: None,
            checks: None,
            goes_on: BTreeSet::new(),
            told: BTreeSet::new(),
            is_closed: false,
            put_away_by: None,
        };
        let (pages, tells, now, moved) = (PagesUnderWay::default(), OnceLock::new(), Mutex::new(now), Condvar::new());
        Self { kit, account, generation, in_use, drawer, pages, tells, now, moved }
    }

    /// What the engine is told of it as it starts.
    pub fn bootstrap(&self) -> DocumentBootstrap {
        self.kit.bootstrap.clone()
    }

    /// Has the engine told by `tells` from here on.
    pub fn speak_by(&self, tells: Tells) {
        let now = self.now();
        self.tells.set(tells).ok();
        drop(now);
        self.moved.notify_all();
    }

    /// Tells the engine, once it hears what it is told.
    fn tell(&self, notice: DocumentNotice) {
        let is_deaf = |now: &mut Now| !now.is_closed && self.tells.get().is_none();
        drop(self.moved.wait_while(self.now(), is_deaf));
        if let Some(tells) = self.tells.get() {
            tells(notice);
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        lock(&self.now)
    }

    /// Takes the folders the engine opens and closes, in the order it says so. `None` for any other request. It
    /// waits for nobody, so the engine's pipe may be read by whoever calls it.
    pub fn at_once(&self, asked: &DocumentRequest) -> Option<DocumentAnswer> {
        let mut now = self.now();
        match asked {
            DocumentRequest::VerifyRegister { location, registration_id } => {
                let before = now.open.insert(location.clone(), registration_id.clone());
                if before.is_some_and(|before| before != *registration_id) {
                    now.let_go(location);
                }
            }
            DocumentRequest::VerifyUnregister { location, registration_id } => {
                if now.open.get(location) == Some(registration_id) {
                    now.open.remove(location);
                    now.waiting.remove(location);
                    now.let_go(location);
                }
            }
            DocumentRequest::ReadyRegister { location } => drop(now.goes_on.insert(location.clone())),
            DocumentRequest::ReadyUnregister { location } => {
                now.stop_going_on(location);
                now.needs_no_more_if_gone(location);
            }
            _ => return None,
        }
        self.moved.notify_all();
        Some(DocumentAnswer::Done)
    }

    /// Answers any other request. It may take a while.
    pub fn answer(self: &Arc<Self>, asked: &DocumentRequest, host: &Asking<'_>) -> DocumentAnswer {
        let done = |done: Result<(), String>| done.map(|()| DocumentAnswer::Done);
        let answer = match asked {
            DocumentRequest::PythonEnvironment { location } => {
                self.python_environment(location).map(DocumentAnswer::PythonEnvironment)
            }
            DocumentRequest::Environment { caller } => {
                self.environment(caller, host).map(|environment| DocumentAnswer::Environment(Box::new(environment)))
            }
            DocumentRequest::RenderPage { input } => self.draw_page(input, host),
            DocumentRequest::Defer { input } => done(self.defer(input, host)),
            DocumentRequest::RecordCheck { input } => done(self.record_check(input, host)),
            DocumentRequest::UserFiles { input } => {
                let of = self.workspace(&input.caller, host);
                of.and_then(|_| (host.user_files)(input)).map(DocumentAnswer::UserFiles)
            }
            DocumentRequest::Malformed => Err(String::from("invalid document request")),
            DocumentRequest::VerifyRegister { .. }
            | DocumentRequest::VerifyUnregister { .. }
            | DocumentRequest::ReadyRegister { .. }
            | DocumentRequest::ReadyUnregister { .. } => Ok(self.at_once(asked).unwrap_or(DocumentAnswer::Done)),
        };
        answer.unwrap_or_else(DocumentAnswer::Failed)
    }

    /// The pages of HTML that are drawn for the engine now.
    pub fn pages(&self) -> &PagesUnderWay {
        &self.pages
    }

    /// Has a page of HTML drawn for the chat that asks.
    fn draw_page(&self, asked: &PageRender, host: &Asking<'_>) -> Result<DocumentAnswer, String> {
        let PageRender { caller, check_id, revision, request, source_sha256 } = asked;
        let size = |DocumentViewport { width, height }| PageSize { width, height };
        let order = PageOrder {
            check: check_id.clone(),
            revision: *revision,
            // The wire takes no other document for one.
            is_for: if request.kind == DocumentKind::Design { PageUse::Design } else { PageUse::Html },
            source: request.path.clone(),
            source_digest: *source_sha256,
            target: request.output_path.clone(),
            viewport: request.viewport.map(size),
        };
        let id = fresh_name()?;
        let folder = &caller.location.directory;
        let files = PageRequestFiles::new(folder, &order, [WORK, &id], host.may_write).map_err(said)?;
        let drawer = self.drawer.get().map(|drawer| &**drawer);
        let drawn = self.pages.draw(host.request, (&order, &id), &files, files.beside(), drawer);
        let wrong = |error: serde_json::Error| error.to_string();
        let NotDrawn { fault, detail, artifact } = match drawn {
            Ok(receipt) => return serde_json::to_value(receipt).map(DocumentAnswer::Rendered).map_err(wrong),
            Err(refused) => refused,
        };
        let code = match fault {
            PageFault::InvalidInput => RenderFault::InvalidInput,
            PageFault::SourceMissing => RenderFault::SourceMissing,
            PageFault::SourceChanged => RenderFault::SourceChanged,
            PageFault::Runtime => RenderFault::Runtime,
            PageFault::Raster => RenderFault::Raster,
            PageFault::Timeout => RenderFault::Timeout,
        };
        let artifact = artifact.map(serde_json::to_value).transpose().map_err(wrong)?;
        Ok(DocumentAnswer::NotRendered { code, detail, artifact })
    }

    /// The real folder of the chat that asks, which its engine has to be able to write itself.
    fn workspace(&self, caller: &DocumentCaller, host: &Asking<'_>) -> Result<PathBuf, String> {
        let folder = own_files::real(Path::new(&caller.location.directory)).map_err(said)?;
        let refused = "document workspace is not writable by this engine generation";
        if (host.may_write)(&folder) { Ok(folder) } else { Err(refused.to_owned()) }
    }

    /// What a chat makes documents with. The first one that asks has the office program brought here.
    fn environment(
        self: &Arc<Self>,
        caller: &DocumentCaller,
        host: &Asking<'_>,
    ) -> Result<DocumentEnvironment, String> {
        const IGNORED: (&str, &[u8]) = (".gitignore", b"*\n");
        let folder = self.workspace(caller, host)?;
        let work = folder.join(WORK);
        if ![&work, &work.join(IGNORED.0)].into_iter().all(|path| (host.may_write)(path)) {
            return Err(String::from("document work root is a protected location"));
        }
        let work = own_folder(&folder, WORK)?;
        put(&work, IGNORED.0, IGNORED.1)?;
        self.kit.template()?;
        let of = |name: &str| text(&self.kit.assets.join(name));
        let skills = self.kit.skills()?;
        let render_state = self.need_office(&caller.location);
        self.needs_no_more_if_gone(&caller.location);
        Ok(DocumentEnvironment {
            python: text(&self.kit.python)?,
            node: self.kit.node.clone(),
            node_modules: of("node_modules")?,
            skills,
            templates: of("templates")?,
            fonts: of("fonts")?,
            work_root: text(&work)?,
            render_state,
            python_environment: self.python_environment(&caller.location)?,
        })
    }

    /// Where the connectors of `location` read what counts of the office program.
    fn python_environment(&self, location: &DocumentPlace) -> Result<DocumentPythonEnvironment, String> {
        self.kit.template()?;
        let mut now = self.now();
        let Now { open, projections, projected, office, is_closed, .. } = &mut *now;
        let registration = open.get(location).filter(|_| !*is_closed);
        let registration = registration
            .ok_or_else(|| String::from("document Python environment requires a live Location registration"))?;
        if !projections.contains_key(location) {
            let folder = match projected {
                Some(folder) => folder,
                None => {
                    let hosts = own_folder(&self.kit.root, projection::HOSTS)?;
                    self.in_use.clear(&hosts, "");
                    projected.insert(self.in_use.take(&hosts, &self.generation.get().to_string())?)
                }
            };
            let made = Projection::new(&self.kit, &folder.folder, self.generation, registration, location, office)?;
            projections.insert(location.clone(), made);
        }
        let host = projections.get(location).map(Projection::file).transpose()?;
        host.map(|host| DocumentPythonEnvironment { host }).ok_or_else(|| String::from("no projection was made"))
    }

    /// The engine is gone: nothing goes on for it. Waits until what was being brought here was put away, for as long as
    /// that may take since this was said first. Until it is, it may still write where the documents are made.
    pub fn close(&self) -> EndState {
        self.pages.end();
        let mut now = self.now();
        now.is_closed = true;
        let until = *now.put_away_by.get_or_insert_with(|| Instant::now() + office::PUT_AWAY_WITHIN);
        self.moved.notify_all();
        let left = until.saturating_duration_since(Instant::now());
        let waited = self.moved.wait_timeout_while(now, left, |now| now.is_brought);
        let mut now = waited.unwrap_or_else(PoisonError::into_inner).0;
        now.projections.clear();
        now.projected = None;
        if now.is_brought { EndState::StillThere } else { EndState::Ended }
    }
}

impl Now {
    /// Whether the office program is still to be brought here.
    fn needs_office(&self) -> bool {
        !self.is_closed && !self.waiting.is_empty()
    }

    /// A folder that waits for it and is open, and what it goes by as long as it is.
    fn who_tries(&self) -> Option<(DocumentPlace, String)> {
        self.waiting.iter().find_map(|location| Some((location.clone(), self.open.get(location)?.clone())))
    }

    /// `location` needs the office program no more once it is gone: it is not open and goes on with no check.
    fn needs_no_more_if_gone(&mut self, location: &DocumentPlace) {
        if !self.open.contains_key(location) && !self.goes_on.contains(location) {
            self.waiting.remove(location);
        }
    }

    /// Nothing more is tried out or told in `location` under the name it had.
    fn let_go(&mut self, location: &DocumentPlace) {
        if let Some(mut projection) = self.projections.remove(location) {
            projection.invalidate();
        }
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.is_in(location)) {
            trial.is_given_up = true;
        }
    }
}

/// `path` as seen from `folder`, one of the names of the real folder `real`; `None` for one that is not below it.
fn below<'a>(path: &'a str, folder: &str, real: &Path) -> Option<&'a Path> {
    let path = Path::new(path);
    let inside = path.strip_prefix(real).or_else(|_| path.strip_prefix(folder)).ok()?;
    let is_plain = inside.components().all(|part| matches!(part, Component::Normal(_)));
    (is_plain && !inside.as_os_str().is_empty()).then_some(inside)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../tests/unit/documents.rs"]
mod tests;
