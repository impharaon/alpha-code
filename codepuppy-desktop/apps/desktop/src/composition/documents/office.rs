//! The office program that draws the pages of a document and calculates its sheets. The application does not bring
//! it: it is fetched when a chat first needs it, unpacked to where the fence is closed, and tried out in the fence of
//! the engine before anybody hears that it is there.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::Duration;

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::sidecar_wire::{
    ConnectorLaunchFailure, DocumentNotice, DocumentPlace, DocumentRuntimeStage, DocumentRuntimeState, OfficeTrial,
    OfficeTrialOutcome, OfficeTrialReceipt, OfficeTrialRef, PinnedFileFailure,
};
use codepuppy_platform::assets::AssetFault;
use codepuppy_platform::disk_image::copy_from_image;
use codepuppy_platform::{contained_file, own_files};
use codepuppy_preview::DrawnSlides;
use serde_json::{Value, json};

use super::super::pinned_files::{NotThere, PinnedFile};
use super::{DocumentKit, Documents, Now, Used, below, fresh_name, own_folder, projection, put_json, said, text};

/// Where the programs are, below the folder of the documents. The fence is closed for it.
const PROGRAMS: &str = "libreoffice";
const STAGING: &str = ".staging-";
/// Where it is tried out.
pub(super) const JOBS: &str = "jobs";
const JOB: &str = "verify-";
/// What the image of it holds, and what that is called here. The system keeps a list of whatever is called an
/// application, and offers the user what such a one opens.
const ON_THE_IMAGE: &str = "LibreOffice.app";
const PROGRAM: &str = "LibreOffice";
const ENTRY: &str = "Contents/MacOS/soffice";
/// Says what a program was made from, once it was tried out.
const RECORD: &str = "document-runtime.json";

/// The engine ends a trial itself at that time.
const TRIED_WITHIN: Duration = Duration::from_secs(178);
const STOPPED_WITHIN: Duration = Duration::from_secs(2);
/// How long the end of an engine waits until what was being unpacked for it is gone.
pub(super) const PUT_AWAY_WITHIN: Duration = Duration::from_secs(10);

/// The program is being tried out by the engine.
pub(super) struct Trial {
    reference: OfficeTrialRef,
    /// Its folder is closed.
    pub is_given_up: bool,
    outcome: Option<OfficeTrialOutcome>,
}

impl Trial {
    pub fn is_in(&self, location: &DocumentPlace) -> bool {
        self.reference.location == *location
    }
}

/// Why there is no program.
#[derive(Debug)]
enum NoOffice {
    /// The engine it was for is gone, or its files are given up.
    Closed,
    /// Every folder that asked for it is gone.
    Unneeded,
    Failed(ConnectorLaunchFailure),
}

impl From<String> for NoOffice {
    fn from(detail: String) -> Self {
        Self::Failed(ConnectorLaunchFailure::Unknown { detail })
    }
}

impl From<AssetFault> for NoOffice {
    fn from(fault: AssetFault) -> Self {
        NotThere::from(fault).into()
    }
}

impl From<NotThere> for NoOffice {
    fn from(not_there: NotThere) -> Self {
        let Some(failure) = not_there.failure else { return Self::Closed };
        let is_temporary = match &failure {
            PinnedFileFailure::Connect { .. } | PinnedFileFailure::Timeout { .. } => true,
            PinnedFileFailure::Http { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        };
        let (PinnedFileFailure::Connect { detail }
        | PinnedFileFailure::Timeout { detail }
        | PinnedFileFailure::Http { detail, .. }
        | PinnedFileFailure::Resolution { detail }
        | PinnedFileFailure::Integrity { detail }
        | PinnedFileFailure::Disk { detail }
        | PinnedFileFailure::Other { detail }) = failure;
        Self::Failed(if is_temporary {
            ConnectorLaunchFailure::Download { detail }
        } else {
            ConnectorLaunchFailure::Unknown { detail }
        })
    }
}

impl DocumentKit {
    /// Where the program is, once it was tried out.
    fn place(&self) -> PathBuf {
        self.root.join(PROGRAMS).join(&self.office.target).join(&self.office.version)
    }
}

/// What a program that was unpacked and tried out was made from.
fn record_of(pin: &PinnedFile) -> Value {
    json!({ "pinId": pin.id, "pinSha256": pin.sha256, "version": pin.version })
}

fn record_in(place: &Path) -> io::Result<Option<Value>> {
    Ok(own_files::read_if_there(&place.join(RECORD))?.and_then(|record| serde_json::from_slice(&record).ok()))
}

impl UnpackedOffice {
    /// The program to run, of the pinned one.
    pub fn entry(&self) -> Option<PathBuf> {
        if let Self::Whole(place) = self { Some(place.join(PROGRAM).join(ENTRY)) } else { None }
    }
}

/// What lies unpacked where a data root makes its documents.
pub(in super::super) enum UnpackedOffice {
    None,
    /// Only one of this version.
    Other(String),
    /// The pinned one, in this folder. It was tried out.
    Whole(PathBuf),
}

/// What of the program `pin` lies unpacked below `documents`. Fails when nobody can tell.
pub(in super::super) fn unpacked_office(documents: &Path, pin: &PinnedFile) -> io::Result<UnpackedOffice> {
    let programs = documents.join(PROGRAMS).join(&pin.target);
    let place = programs.join(&pin.version);
    if record_in(&place)? == Some(record_of(pin)) && own_files::is_there(&place.join(PROGRAM).join(ENTRY))? {
        return Ok(UnpackedOffice::Whole(place));
    }
    // A damaged one of the pinned version is as good as none.
    let mut others = own_files::entries(&programs).into_iter().map(|entry| entry.name).filter(|v| *v != pin.version);
    let other = others.find(|version| matches!(record_in(&programs.join(version)), Ok(Some(_))));
    Ok(other.map_or(UnpackedOffice::None, UnpackedOffice::Other))
}

/// The PDF at `path` that a job in the real folder `job` made, if it is the one with `sha256`. What runs in the fence
/// writes there as well.
pub(super) fn made_pdf(job: &Path, path: &str, sha256: Sha256Digest) -> Result<Vec<u8>, String> {
    let made = below(path, &job.to_string_lossy(), job).ok_or("PDF escaped its job")?;
    let made = contained_file(job, made).map_err(said)?.file;
    if own_files::bytes_of(&made) > DrawnSlides::MOST_BYTES {
        return Err(String::from("PDF is too large"));
    }
    let bytes = own_files::read(&made).map_err(said)?;
    let is_it = bytes.starts_with(b"%PDF-") && Sha256Digest::hash_bytes(&bytes) == sha256;
    if is_it { Ok(bytes) } else { Err(String::from("PDF identity mismatch")) }
}

impl Documents {
    /// Has the program brought here for the chats of `location`, and says how far that is. What failed before is
    /// tried again.
    pub(super) fn need_office(self: &Arc<Self>, location: &DocumentPlace) -> DocumentRuntimeState {
        let mut now = self.now();
        if now.is_closed || now.office.is_ready() {
            return now.office.clone();
        }
        now.waiting.insert(location.clone());
        self.moved.notify_all();
        let is_again = now.said > 0;
        if now.is_brought {
            return now.office.clone();
        }
        now.is_brought = true;
        drop(now);
        if is_again {
            // The engine goes by what it heard last.
            self.publish(DocumentRuntimeState::preparing(DocumentRuntimeStage::Download));
        }
        let documents = Arc::clone(self);
        let bring = move || documents.bring_office();
        if let Err(error) = thread::Builder::new().name(String::from("codepuppy-documents")).spawn(bring) {
            self.now().is_brought = false;
            self.publish(DocumentRuntimeState::Failed {
                failure: ConnectorLaunchFailure::Unknown { detail: said(error) },
            });
        }
        self.now().office.clone()
    }

    /// Takes back what `location` needed if that is gone: it may have closed while the request of its chat was answered,
    /// and nothing says so again.
    pub(super) fn needs_no_more_if_gone(&self, location: &DocumentPlace) {
        self.now().needs_no_more_if_gone(location);
        self.moved.notify_all();
    }

    fn bring_office(self: Arc<Self>) {
        let ended = loop {
            let ended = self.office();
            let mut now = self.now();
            // A folder that asked since goes by that somebody brings it.
            now.is_brought = matches!(ended, Err(NoOffice::Unneeded)) && now.needs_office();
            if !now.is_brought {
                break ended;
            }
        };
        match ended {
            Ok(version) => {
                let executable = self.kit.place().join(PROGRAM).join(ENTRY).to_string_lossy().into_owned();
                self.publish(DocumentRuntimeState::Ready { version, executable });
                self.go_on_with_checks();
            }
            Err(NoOffice::Failed(failure)) => self.publish(DocumentRuntimeState::Failed { failure }),
            Err(NoOffice::Closed | NoOffice::Unneeded) => {}
        }
        self.moved.notify_all();
    }

    /// Tells everybody what became of it.
    fn publish(&self, state: DocumentRuntimeState) {
        let mut now = self.now();
        if now.is_closed {
            return;
        }
        now.said += 1;
        now.office = state.clone();
        // One that cannot be written is made anew when it is asked for.
        now.projections.retain(|_, projection| projection.publish(&state).is_ok());
        let sequence = now.said;
        drop(now);
        self.tell(DocumentNotice::RuntimeChanged { sequence, state });
    }

    fn is_closed(&self) -> bool {
        self.now().is_closed
    }

    fn needs_office(&self) -> bool {
        self.now().needs_office()
    }

    /// Has the program at its place, tried out by this engine, and returns its version. What was fetched stays for
    /// whoever asks next; it goes no further once nobody needs it.
    fn office(&self) -> Result<String, NoOffice> {
        let (pin, root) = (&self.kit.office, &self.kit.root);
        let programs = own_folder(root, PROGRAMS)?;
        self.in_use.clear(&programs, STAGING);
        let mut percent = None;
        let mut received = |received: u64, total: u64| {
            let now = received.saturating_mul(100) / total.max(1);
            if percent.replace(now) != Some(now) {
                let stage = DocumentRuntimeStage::Download;
                let (received, total) = (Some(received), Some(total));
                self.publish(DocumentRuntimeState::Preparing { stage, received, total });
            }
        };
        let (image, _) = self.kit.files.ensure(&pin.id, &|| !self.is_closed(), &mut received)?;
        if !self.needs_office() {
            return Err(NoOffice::Unneeded);
        }
        self.publish(DocumentRuntimeState::preparing(DocumentRuntimeStage::Extract));
        own_folder(&programs, &pin.target)?;
        let place = self.kit.place();
        if self.is_whole(&place) {
            self.publish(DocumentRuntimeState::preparing(DocumentRuntimeStage::Verify));
            match self.try_out(&place) {
                Ok(()) => return Ok(pin.version.clone()),
                // It was damaged since: it is unpacked again.
                Err(NoOffice::Failed(_)) => {}
                Err(ended) => return Err(ended),
            }
        }
        own_files::remove_folder(&place).map_err(said)?;
        let staging = self.in_use.take(&programs, &format!("{STAGING}{}", fresh_name()?))?;
        copy_from_image(&image, ON_THE_IMAGE, &staging.folder.join(PROGRAM), &mut || self.needs_office())
            .map_err(|fault| if self.needs_office() { fault.into() } else { NoOffice::Unneeded })?;
        self.publish(DocumentRuntimeState::preparing(DocumentRuntimeStage::Verify));
        self.try_out(&staging.folder)?;
        put_json(&staging.folder, RECORD, &record_of(pin))?;
        match own_files::place_folder(&staging.folder, &place) {
            // Another engine had the same one ready first.
            Err(error) if !self.is_whole(&place) => Err(said(error).into()),
            _ => Ok(pin.version.clone()),
        }
    }

    fn is_whole(&self, place: &Path) -> bool {
        record_in(place).is_ok_and(|record| record == Some(record_of(&self.kit.office)))
    }

    /// Has the engine try out the program in `runtime`, for a folder whose chats wait for it.
    fn try_out(&self, runtime: &Path) -> Result<(), NoOffice> {
        loop {
            let (location, registration_id) = self.who_waits()?;
            let job = self.job()?;
            let reference = OfficeTrialRef {
                task_id: fresh_name()?,
                sidecar_generation: self.generation.get(),
                registration_id,
                location,
                pin_id: self.kit.office.id.clone(),
                pin_sha256: self.kit.office.sha256,
            };
            let mut now = self.now();
            if now.open.get(&reference.location) != Some(&reference.registration_id) {
                continue;
            }
            now.trial = Some(Trial { reference: reference.clone(), is_given_up: false, outcome: None });
            drop(now);
            let (runtime_root, job_root) = (text(runtime)?, text(&job.folder)?);
            self.tell(DocumentNotice::Verify(OfficeTrial { reference: reference.clone(), runtime_root, job_root }));
            let (outcome, is_late) = self.outcome(TRIED_WITHIN, |trial| !trial.is_given_up);
            if outcome.is_none() && !self.is_closed() {
                self.tell(DocumentNotice::VerifyCancelled(reference));
                // Nothing is taken from under a program that still ends.
                self.outcome(STOPPED_WITHIN, |_| true);
            }
            self.now().trial = None;
            match outcome {
                Some(outcome) => return self.judge(outcome, runtime, &job).map_err(NoOffice::from),
                None if self.is_closed() => return Err(NoOffice::Closed),
                None if is_late => return Err(String::from("LibreOffice verification timeout (180000ms)").into()),
                None => {}
            }
        }
    }

    /// Waits for a folder that is open and whose chats need the program: it is parked until then, for as long as one that
    /// asked is still to open.
    fn who_waits(&self) -> Result<(DocumentPlace, String), NoOffice> {
        let mut now = self.now();
        loop {
            if !now.needs_office() {
                return Err(NoOffice::Unneeded);
            }
            let Now { waiting, open, .. } = &*now;
            let found = waiting.iter().find_map(|location| Some((location.clone(), open.get(location)?.clone())));
            if let Some(found) = found {
                return Ok(found);
            }
            now = self.moved.wait(now).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// A folder for one trial, with the settings and the document it is done with.
    fn job(&self) -> Result<Used, String> {
        let jobs = own_folder(&self.kit.root, JOBS)?;
        self.in_use.clear(&jobs, JOB);
        let job = self.in_use.take(&jobs, &format!("{JOB}{}", fresh_name()?))?;
        projection::prepare_job(&self.kit, &job.folder)?;
        let template = self.kit.template()?;
        let what = json!({
            "version": self.kit.office.version, "template": text(&template.path)?, "templateSha256": template.sha256,
        });
        put_json(&job.folder, "verify.json", &what)?;
        Ok(job)
    }

    /// Waits for the end of the trial for as long as `goes_on`; with it comes whether `within` passed.
    fn outcome(&self, within: Duration, goes_on: fn(&Trial) -> bool) -> (Option<OfficeTrialOutcome>, bool) {
        let is_open = |now: &mut Now| {
            let trial = now.trial.as_ref().filter(|trial| trial.outcome.is_none() && goes_on(trial));
            !now.is_closed && trial.is_some()
        };
        let waited = self.moved.wait_timeout_while(self.now(), within, is_open);
        let (mut now, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        (now.trial.as_mut().and_then(|trial| trial.outcome.take()), waited.timed_out())
    }

    /// Whether the document of a trial came out of the program that was to be tried.
    fn judge(&self, outcome: OfficeTrialOutcome, runtime: &Path, job: &Used) -> Result<(), String> {
        let refused = |what: &str| format!("LibreOffice verification {what}");
        let (version, pdf_path, pdf_sha256) = match outcome {
            OfficeTrialOutcome::Completed { version, pdf_path, pdf_sha256, .. } => (version, pdf_path, pdf_sha256),
            OfficeTrialOutcome::Failed { reason, detail, exit_code, stderr } => {
                return Err(format!("{reason:?}: {detail}; exit={exit_code:?}; stderr={stderr}"));
            }
            OfficeTrialOutcome::Cancelled {} => return Err(refused("was ended")),
        };
        if version != self.kit.office.version {
            return Err(refused("version mismatch"));
        }
        made_pdf(&job.folder, &pdf_path, pdf_sha256).map_err(|what| refused(&what))?;
        let entry = runtime.join(PROGRAM).join(ENTRY);
        if entry.is_file() { Ok(()) } else { Err(refused("found no program")) }
    }

    /// The engine says what became of a trial.
    pub fn tried(&self, receipt: OfficeTrialReceipt) {
        if let Some(trial) = self.now().trial.as_mut().filter(|trial| trial.reference == receipt.reference) {
            trial.outcome = Some(receipt.outcome);
        }
        self.moved.notify_all();
    }
}
