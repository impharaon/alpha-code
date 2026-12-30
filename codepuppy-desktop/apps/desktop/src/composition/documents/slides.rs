//! The slides of a presentation for the preview, as the office program of the installation draws them: the engine runs
//! it in its fence, on the program and the Python its documents are made with. It is never fetched for a preview, and
//! what was drawn once is kept by what it was drawn from and with.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::{EngineConnectionHandle, SlidesMade, SlidesToDraw};
use codepuppy_platform::own_files;
use codepuppy_platform::programs::locate_program;
use codepuppy_preview::{DrawnSlides, PreviewRequestId, SlidesJob, SlidesPort, is_slides_folder};
use codepuppy_storage::relative_path;

use super::super::engine::{EngineDemand, LazyEngine};
use super::super::pinned_files::PinnedFiles;
use super::super::services::platform_of;
use super::office::{JOBS, made_pdf};
use super::{OFFICE_PYTHON, OFFICE_SERVER, office_file, own_folder, put, unpacked_office};
use crate::runtime::lock;

/// What an installation draws slides with, and where in the data root.
pub struct SlideKit {
    files: Arc<PinnedFiles>,
    /// The folder everything the installation carries lies in.
    resources: PathBuf,
    data: PathBuf,
}

/// The programs that draw, and what their pages are kept under.
pub(super) struct Programs {
    pub python: PathBuf,
    pub office: PathBuf,
    pin: Sha256Digest,
}

impl SlideKit {
    pub(in super::super) fn of(files: &Arc<PinnedFiles>, resources: &Path, layout: &ResolvedDataLayout) -> Self {
        Self { files: Arc::clone(files), resources: resources.to_path_buf(), data: layout.root().to_path_buf() }
    }

    /// The folder `key` of the data root by its real path, made where it is missing.
    fn folder(&self, key: LayoutKey) -> Option<PathBuf> {
        let root = own_files::real(&self.data).ok()?;
        let parts = Path::new(relative_path(key)).iter().map(|part| part.to_str());
        parts.into_iter().try_fold(root, |folder, part| own_folder(&folder, part?).ok())
    }

    /// Whether the installation has what the connectors for documents run on: its Python, which can be run, and the
    /// program they all are, in the installation itself (`officeRuntimeReadiness` of
    /// `packages/ui-mac/src/main/ext-mcp-policy.ts`).
    pub(in super::super) fn has_runtime(&self) -> bool {
        let Ok(own) = own_files::real(&self.resources) else { return false };
        let python = own.join(OFFICE_PYTHON);
        let can_run = python.to_str().is_some_and(|python| locate_program(python, &own).is_some());
        can_run && own_files::real(&own.join(OFFICE_SERVER)).is_ok_and(|server| server.starts_with(&own))
    }

    /// The office program, if it lies unpacked in `documents` and was tried out, with the Python that runs it.
    fn programs(&self, documents: &Path) -> Option<Programs> {
        let file = office_file(self.files.listed()?, platform_of(&self.resources)?)?;
        let office = unpacked_office(documents, &file).ok()?.entry()?;
        let python = own_files::real(&self.resources.join(OFFICE_PYTHON)).ok()?;
        Some(Programs { python, office, pin: file.sha256 })
    }

    /// The slides of `job`: those that were drawn before, or those `draws` makes now.
    pub(super) fn slides(
        &self,
        job: &SlidesJob,
        draws: impl FnOnce(&Programs) -> Option<SlidesMade>,
    ) -> Option<DrawnSlides> {
        if job.cancel.is_cancelled() {
            return None;
        }
        let documents = self.folder(LayoutKey::DocumentRuntime)?;
        let programs = self.programs(&documents)?;
        let cache = self.folder(LayoutKey::OfficePreview)?;
        let name = job.kept_as(programs.pin);
        if let Some(slides) = kept(&cache, &name) {
            return Some(slides);
        }
        let jobs = own_folder(&documents, JOBS).ok()?;
        // Nothing is drawn now: what is there was left by an application that is gone.
        for left in own_files::entries(&jobs).into_iter().filter(|entry| is_slides_folder(&entry.name)) {
            own_files::remove_folder(&jobs.join(left.name)).ok();
        }
        let slides = taken(&jobs, &draws(&programs)?)?;
        // Without its place in the cache it is drawn again the next time.
        put(&cache, &name, slides.bytes()).ok();
        Some(slides)
    }
}

/// The slides that were drawn under this `name`.
fn kept(folder: &Path, name: &str) -> Option<DrawnSlides> {
    let file = folder.join(name);
    let is_shown = own_files::bytes_of(&file) <= DrawnSlides::MOST_BYTES;
    is_shown.then(|| own_files::read(&file).ok()).flatten().and_then(DrawnSlides::of)
}

/// Takes the PDF out of the folder of `jobs` it was `made` in, which goes. The engine is not believed.
fn taken(jobs: &Path, made: &SlidesMade) -> Option<DrawnSlides> {
    let job = own_files::real(Path::new(&made.job_root)).ok()?;
    let is_one = job.file_name().and_then(|name| name.to_str()).is_some_and(is_slides_folder);
    if !is_one || job.parent() != Some(jobs) {
        return None;
    }
    let pdf = made_pdf(&job, &made.pdf_path, made.pdf_sha256).ok();
    own_files::remove_folder(&job).ok();
    pdf.and_then(DrawnSlides::of)
}

/// Has the engine draw slides, which is started for it if none runs. One presentation is drawn at a time.
pub(in super::super) struct EngineSlides {
    engine: Arc<LazyEngine>,
    kit: SlideKit,
    /// What is being drawn, and the engine that does.
    at_work: Mutex<Option<(PreviewRequestId, EngineConnectionHandle)>>,
}

impl EngineSlides {
    /// `None` for an engine that runs from no installation.
    pub fn of(engine: &Arc<LazyEngine>) -> Option<Self> {
        Some(Self { kit: engine.slide_kit()?, engine: Arc::clone(engine), at_work: Mutex::default() })
    }

    fn made(&self, job: &SlidesJob, with: &Programs) -> Option<SlidesMade> {
        let asked = SlidesToDraw {
            source_path: &job.file,
            source_sha256: job.source_digest,
            python: &with.python,
            soffice: &with.office,
        };
        let draw = |engine: &EngineConnectionHandle| {
            *lock(&self.at_work) = Some((job.request, engine.clone()));
            // Whoever stops it from now on finds the engine there.
            let is_wanted = !job.cancel.is_cancelled();
            let made = is_wanted.then(|| engine.draw_slides(&name_of(job.request), &job.folder, &asked));
            *lock(&self.at_work) = None;
            made.flatten()
        };
        self.engine.on_connection(EngineDemand::user("preview.slides"), draw).flatten()
    }
}

/// What the request to the engine is ended by.
fn name_of(request: PreviewRequestId) -> String {
    format!("slides-{}", request.get())
}

impl SlidesPort for EngineSlides {
    fn draw(&self, job: &SlidesJob) -> Option<DrawnSlides> {
        self.kit.slides(job, |programs| self.made(job, programs))
    }

    fn stop(&self, request: PreviewRequestId) {
        if let Some((_, engine)) = lock(&self.at_work).as_ref().filter(|(drawn, _)| *drawn == request) {
            engine.end_slides(&name_of(request));
        }
    }
}
