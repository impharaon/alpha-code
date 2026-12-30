//! Whether a document looks right. The model sees its pages as pictures and says what it saw; that counts only for the
//! pages it was shown, of the document as it is now. A document that was finished before the office program was there
//! is looked at later, in its chat: which ones wait for that outlives the application.
//!
//! The pictures and the records beside them lie where the model writes too, so all of it is looked at again here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::sidecar_wire::{
    CheckAdmission, CheckRecord, DeferredCheckState, DeferredDocumentCheck, DocumentArtifact, DocumentCaller,
    DocumentCheckReport, DocumentNotice, DocumentPlace, DocumentRenderRequest, FormulaError,
};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_platform::fs_identity::digest_contained_file;
use codepuppy_platform::own_files;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Asking, Documents, Now, WORK, below, own_folder, put_json, said};

/// Where the checks are that wait, below the folder of the documents.
const CHECKS: &str = "checks";

/// A check as it is kept. It is of the account whose engine asked for it: going on with it costs a turn.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct KeptCheck {
    account: AccountPartition,
    #[serde(flatten)]
    check: DeferredDocumentCheck,
}

/// What a render was asked for, and by which chat.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    caller: DocumentCaller,
    request: DocumentRenderRequest,
    /// The document as it was corrected, once it was.
    #[serde(default)]
    correction_sha256: Option<Sha256Digest>,
}

#[derive(Deserialize)]
struct Page {
    number: u64,
    path: String,
    sha256: Sha256Digest,
}

/// What came of a render.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    id: String,
    revision: u8,
    #[serde(flatten)]
    artifact: DocumentArtifact,
    pages: Vec<Page>,
    page_count: usize,
}

/// The pictures the model was given.
#[derive(Deserialize)]
struct Evidence {
    #[serde(rename = "sessionID")]
    session: String,
    #[serde(default)]
    views: Vec<View>,
}

#[derive(Deserialize)]
struct View {
    page: u64,
    path: String,
    sha256: Sha256Digest,
    /// Not said of a page the model never read.
    #[serde(default)]
    inspected: bool,
}

/// What came of calculating a sheet.
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", rename_all_fields = "camelCase")]
enum Calculation {
    Recalculated {
        path: String,
        result_sha256: Sha256Digest,
        errors: Vec<FormulaError>,
    },
    #[serde(other)]
    Other,
}

fn kept(parent: &Path, name: &str) -> Result<PathBuf, String> {
    own_files::kept_folder(parent, name).map_err(said)
}

fn read<T: DeserializeOwned>(folder: &Path, name: &str) -> Result<T, String> {
    let bytes = own_files::read(&folder.join(name)).map_err(said)?;
    serde_json::from_slice(&bytes).map_err(|_| format!("invalid document record {name}"))
}

/// The digest of the file at `path` in `folder`, which the chat calls `named`.
fn digest(folder: &Path, named: &str, path: &str) -> Result<Sha256Digest, String> {
    let inside = below(path, named, folder).ok_or_else(|| String::from("a document file is outside its folder"))?;
    let digested = digest_contained_file(folder, inside);
    digested.map(|(_, sha256)| sha256).map_err(|_| String::from("a document file is not there"))
}

/// Where the renders of the check `id` are, in the folder of the chat that asks, and what it was asked for.
fn archive(folder: &Path, caller: &DocumentCaller, id: &str) -> Result<(PathBuf, Identity), String> {
    let archive = kept(&kept(folder, WORK)?, id)?;
    let identity: Identity = read(&archive, "identity.json")?;
    if identity.caller != *caller {
        return Err(String::from("document check does not belong to this session and Location"));
    }
    Ok((archive, identity))
}

/// The render `report` speaks of, of the document as it is now, and where it lies.
fn rendered(
    folder: &Path,
    caller: &DocumentCaller,
    report: &DocumentCheckReport,
) -> Result<(PathBuf, Receipt), String> {
    let (archive, identity) = archive(folder, caller, &report.check_id)?;
    let job = kept(&kept(&archive, &report.revision.to_string())?, &report.render_id)?;
    let receipt: Receipt = read(&job, "receipt.json")?;
    let Receipt { id, revision, artifact, pages, page_count } = &receipt;
    let is_meant = *id == report.render_id
        && artifact.check_id == report.check_id
        && *revision == report.revision
        && artifact.source_path == identity.request.path
        && artifact.kind == identity.request.kind
        && (identity.correction_sha256.is_none() || report.revision == 1);
    if !is_meant || *page_count != pages.len() || !pages.iter().map(|page| page.number).eq(1..=pages.len() as u64) {
        return Err(String::from("document report does not match its current render"));
    }
    let named = &caller.location.directory;
    if digest(folder, named, &artifact.source_path)? != artifact.source_sha256
        || digest(folder, named, &artifact.artifact_path)? != artifact.artifact_sha256
    {
        return Err(String::from("document source changed since rendering"));
    }
    let own = format!("{named}/{WORK}/{}/{revision}/{id}", report.check_id);
    let is_same = |page: &Page| digest(&job, &own, &page.path).is_ok_and(|sha256| sha256 == page.sha256);
    if !pages.iter().all(is_same) {
        return Err(String::from("document page changed since rendering"));
    }
    Ok((job, receipt))
}

/// Every page is spoken of once, and no other.
fn covers(report: &DocumentCheckReport, pages: usize) -> Result<(), String> {
    let spoken = report.inspected_pages.iter().chain(report.uninspected.iter().map(|page| &page.page));
    let mut spoken: Vec<_> = spoken.copied().collect();
    spoken.sort_unstable();
    if !spoken.iter().copied().eq(1..=pages as u64) {
        return Err(String::from("document check must account for each rendered page exactly once"));
    }
    if report.observations.iter().chain(&report.remaining).any(|issue| !spoken.contains(&issue.page)) {
        return Err(String::from("document issue refers to an unknown page"));
    }
    Ok(())
}

impl Now {
    /// The checks that were kept, read once. One nobody can read is left alone.
    fn checks(&mut self, folder: &Path) -> &mut BTreeMap<String, KeptCheck> {
        self.checks.get_or_insert_with(|| {
            let of = |own_files::Entry { name, is_file }| {
                let id = name.strip_suffix(".json")?;
                let kept = is_file.then(|| read::<KeptCheck>(folder, &name).ok()).flatten()?;
                (kept.check.id == id && kept.check.check().is_ok()).then(|| (kept.check.id.clone(), kept))
            };
            own_files::entries(folder).into_iter().filter_map(of).collect()
        })
    }

    /// The chats of `location` go on with no check now. What they were told of and did not answer is told again.
    pub(super) fn stop_going_on(&mut self, location: &DocumentPlace) {
        self.goes_on.remove(location);
        let Self { told, checks, .. } = self;
        let is_there = |id: &String| checks.as_ref()?.get(id).map(|kept| kept.check.location == *location);
        told.retain(|id| is_there(id) != Some(true));
    }
}

impl KeptCheck {
    /// Keeps what became of it, on the disk first.
    fn becomes(&mut self, folder: &Path, check: DeferredDocumentCheck) -> Result<(), String> {
        let next = Self { check, ..self.clone() };
        next.save(folder)?;
        *self = next;
        Ok(())
    }

    fn save(&self, folder: &Path) -> Result<(), String> {
        put_json(folder, &format!("{}.json", self.check.id), self)
    }
}

impl Documents {
    fn check_folder(&self) -> Result<PathBuf, String> {
        own_folder(&self.kit.root, CHECKS)
    }

    /// Keeps a check until the office program is there.
    pub(super) fn defer(self: &Arc<Self>, check: &DeferredDocumentCheck, host: &Asking<'_>) -> Result<(), String> {
        let caller = check.caller();
        let folder = self.workspace(&caller, host)?;
        let (named, artifact) = (&check.location.directory, &check.artifact);
        if digest(&folder, named, &artifact.source_path)? != check.source_sha256
            || artifact.source_sha256 != check.source_sha256
            || digest(&folder, named, &artifact.artifact_path)? != artifact.artifact_sha256
        {
            return Err(String::from("deferred document artifact identity changed"));
        }
        let (_, Identity { request, .. }) = archive(&folder, &caller, &check.id)?;
        let is_same = check.id == artifact.check_id
            && (&request.path, request.kind) == (&check.request.path, check.request.kind)
            && request.output_path == check.request.output_path
            && artifact.source_path == check.request.path;
        if !is_same {
            return Err(String::from("deferred document identity mismatch"));
        }
        let kept = self.check_folder()?;
        {
            let mut now = self.now();
            let checks = now.checks(&kept);
            match checks.get(&check.id) {
                Some(known) if known.check.caller() != caller => {
                    return Err(String::from("deferred document owner changed"));
                }
                // It goes on under the one name the chat knows it by.
                Some(known) if known.account == self.account => return Ok(()),
                // Whoever asks for it last has it, and pays for it.
                Some(_) | None => {
                    let check = DeferredDocumentCheck { state: DeferredCheckState::WaitingRuntime, ..check.clone() };
                    let check = KeptCheck { account: self.account.clone(), check };
                    check.save(&kept)?;
                    checks.insert(check.check.id.clone(), check);
                }
            }
        }
        self.go_on_with_checks();
        Ok(())
    }

    /// Tells the chats that are open of the checks that waited for this account, or has the office program brought here
    /// for them.
    pub fn go_on_with_checks(self: &Arc<Self>) {
        let (mut due, mut waiting) = (Vec::new(), BTreeSet::new());
        {
            let mut now = self.now();
            if now.is_closed {
                return;
            }
            let Ok(folder) = self.check_folder() else { return };
            let is_ready = now.office.is_ready();
            now.checks(&folder);
            let Now { checks, goes_on, told, .. } = &mut *now;
            let own = |kept: &&mut KeptCheck| kept.account == self.account;
            for kept in checks.iter_mut().flat_map(BTreeMap::values_mut).filter(own) {
                let check = &kept.check;
                let is_open = matches!(check.state, DeferredCheckState::WaitingRuntime | DeferredCheckState::Admitting);
                if !is_open || !goes_on.contains(&check.location) || told.contains(&check.id) {
                    continue;
                }
                if !is_ready {
                    waiting.insert(check.location.clone());
                    continue;
                }
                let told_of = DeferredDocumentCheck { state: DeferredCheckState::Admitting, ..check.clone() };
                if kept.becomes(&folder, told_of.clone()).is_ok() {
                    told.insert(told_of.id.clone());
                    due.push(told_of);
                }
            }
        }
        for location in waiting {
            self.need_office(&location);
            self.needs_no_more_if_gone(&location);
        }
        for check in due {
            self.tell(DocumentNotice::CheckReady(Box::new(check)));
        }
    }

    /// The engine says whether a chat of `location` goes on with a check it was told of.
    pub fn admitted(&self, location: &DocumentPlace, admission: &CheckAdmission) {
        let Ok(folder) = self.check_folder() else { return };
        let mut now = self.now();
        let Now { checks, told, .. } = &mut *now;
        let kept = checks.as_mut().and_then(|checks| checks.get_mut(admission.check_id()));
        let is_told = |KeptCheck { check, .. }: &&mut KeptCheck| {
            check.location == *location && check.state == DeferredCheckState::Admitting && told.remove(&check.id)
        };
        let Some(kept) = kept.filter(is_told) else { return };
        let check = &kept.check;
        let state = match admission {
            // The chat is gone, and with it whoever wanted to know.
            CheckAdmission::SessionMissing { .. } => DeferredCheckState::Complete,
            CheckAdmission::Admitted { notification, .. } if *notification == check.notification => {
                match own_files::missing(Path::new(&check.request.path)) {
                    Some(error) => {
                        let missing = json!({ "reason": said(error), "sourcePath": check.request.path });
                        put_json(&folder, &format!("{}.missing", check.id), &missing).ok();
                        DeferredCheckState::Complete
                    }
                    None => DeferredCheckState::Admitted,
                }
            }
            CheckAdmission::Admitted { .. } | CheckAdmission::Conflict { .. } => return,
        };
        let next = DeferredDocumentCheck { state, ..check.clone() };
        kept.becomes(&folder, next).ok();
    }

    /// Keeps what the model says it saw, once it is known that it was shown that.
    pub(super) fn record_check(&self, input: &CheckRecord, host: &Asking<'_>) -> Result<(), String> {
        let CheckRecord { caller, check_id, report } = input;
        let folder = self.workspace(caller, host)?;
        let (job, receipt) = rendered(&folder, caller, report)?;
        covers(report, receipt.pages.len())?;
        let evidence: Evidence = read(&job, "read-evidence.json")?;
        let was_shown = |number: &u64| {
            let page = receipt.pages.iter().find(|page| page.number == *number);
            let is_it = |view: &View, page: &Page| {
                view.inspected && view.page == page.number && view.path == page.path && view.sha256 == page.sha256
            };
            page.is_some_and(|page| evidence.views.iter().any(|view| is_it(view, page)))
        };
        if evidence.session != caller.session || !report.inspected_pages.iter().all(was_shown) {
            return Err(String::from("document inspection has no successful visual evidence"));
        }
        if let Some(formulas) = &report.formula_check {
            let host = PathBuf::from(self.python_environment(&caller.location)?.host);
            let jobs = host.with_file_name("jobs");
            let calculation = kept(&jobs, &format!("recalculate-{}", formulas.recalculation_id))?;
            let real = |path: &str| own_files::real(Path::new(path)).map_err(said);
            let is_it = match read(&calculation, "receipt.json")? {
                Calculation::Recalculated { path, result_sha256, errors } => {
                    real(&path)? == real(&receipt.artifact.source_path)?
                        && result_sha256 == receipt.artifact.source_sha256
                        && errors == formulas.errors
                }
                Calculation::Other => false,
            };
            if !is_it {
                return Err(String::from("formula check does not match the actual calculation receipt"));
            }
        }
        put_json(&job, "check.json", report)?;
        let folder = self.check_folder()?;
        let mut now = self.now();
        now.checks(&folder).get_mut(check_id).map_or(Ok(()), |kept| {
            let check = kept.check.clone();
            let state = if report.is_final { DeferredCheckState::Complete } else { check.state };
            kept.becomes(&folder, DeferredDocumentCheck { state, report: Some(report.clone()), ..check })
        })
    }
}
