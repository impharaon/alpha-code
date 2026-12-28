//! The pinned files of an engine installation: the large runtimes and models its connectors need,
//! each named by the manifest the installation ships and kept in the data root's
//! `runtimes/pinned-files/<id>/`.
//!
//! An engine is told that a file is there only after its bytes were checked against the manifest. One that is
//! not there is fetched once for all who wait for it, and given up when nobody waits any more.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::GITHUB_RELAY_HOST;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::{
    PinnedFileError, PinnedFileFailure, PinnedFileKey, PinnedFileSource, PreparationPhase,
};
use codepuppy_platform::assets::{AssetFault, CheckedFiles, ExpectedFile, Unpacking, copy_file, place_file, unpack};
use codepuppy_platform::network::http::HttpUrl;
use codepuppy_platform::{FileFetch, FileFetchFailure, FileFetchPort};
use codepuppy_storage::{ClearWriterGuard, ClearWriterKind, read_raw, relative_path};
use codepuppy_workspace::ClearLevel;
use serde::{Deserialize, Serialize};

use super::local::clear_gate_for_root;
use crate::runtime::lock;

/// The manifest's name beside the engine's entry.
pub const PINNED_FILES_MANIFEST: &str = "pinned-files.json";
/// The target of a file that is the same everywhere.
const EVERYWHERE: &str = "any";
/// How often whoever waits for a file looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(100);
/// Where the content of files is unpacked to, below the connectors' own folder.
const ENTRIES: &str = "assets";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    files: Vec<PinnedFile>,
}

/// A file the installation names.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedFile {
    pub id: PinnedFileKey,
    pub family: String,
    /// The platform it is for, as the launchers call it, or `any`.
    pub target: String,
    pub version: String,
    pub origin_url: String,
    pub sha256: Sha256Digest,
    pub bytes: u64,
    pub provenance_url: String,
}

impl PinnedFile {
    /// What its address calls it; `None` when that is not one plain name.
    pub fn name(&self) -> Option<String> {
        file_name(self.origin_url.rsplit('/').next()?)
    }

    pub fn is_for(&self, target: &str) -> bool {
        self.target == EVERYWHERE || self.target == target
    }

    const fn expected(&self) -> ExpectedFile {
        ExpectedFile { sha256: self.sha256, bytes: self.bytes }
    }
}

/// The file name `segment` of an address stands for; `None` when it is not one plain name.
fn file_name(segment: &str) -> Option<String> {
    let mut parts = segment.split('%');
    let mut name = parts.next()?.as_bytes().to_vec();
    for part in parts {
        name.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        name.extend_from_slice(part.get(2..)?.as_bytes());
    }
    let name = String::from_utf8(name).ok()?;
    let plain = !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0']);
    plain.then_some(name)
}

fn place_below_the_root(file: &PinnedFile) -> Option<PathBuf> {
    Some(Path::new(relative_path(LayoutKey::PinnedFiles)).join(file.id.as_str()).join(file.name()?))
}

/// Why a file, or its content, is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotThere {
    pub error: PinnedFileError,
    pub failure: Option<PinnedFileFailure>,
}

impl NotThere {
    pub const CANCELLED: Self = Self { error: PinnedFileError::Cancelled, failure: None };

    pub fn unknown(detail: &str) -> Self {
        let failure = PinnedFileFailure::Other { detail: detail.to_owned() };
        Self { error: PinnedFileError::UnknownFile, failure: Some(failure) }
    }

    /// Whether another source would not help either.
    fn ends_the_search(&self) -> bool {
        matches!(self.error, PinnedFileError::Disk | PinnedFileError::Cancelled)
    }
}

impl From<AssetFault> for NotThere {
    fn from(fault: AssetFault) -> Self {
        let (error, failure) = match fault {
            AssetFault::Disk(detail) => (PinnedFileError::Disk, PinnedFileFailure::Disk { detail }),
            AssetFault::Integrity(detail) => (PinnedFileError::Integrity, PinnedFileFailure::Integrity { detail }),
        };
        Self { error, failure: Some(failure) }
    }
}

impl From<FileFetchFailure> for NotThere {
    fn from(failure: FileFetchFailure) -> Self {
        let detail = failure.to_string();
        let (error, failure) = match failure {
            FileFetchFailure::Unreachable | FileFetchFailure::Broken => {
                (PinnedFileError::Network, PinnedFileFailure::Connect { detail })
            }
            FileFetchFailure::TimedOut => (PinnedFileError::Network, PinnedFileFailure::Timeout { detail }),
            FileFetchFailure::Status(status) => (PinnedFileError::Network, PinnedFileFailure::Http { status, detail }),
            FileFetchFailure::OtherFile => (PinnedFileError::Integrity, PinnedFileFailure::Integrity { detail }),
            FileFetchFailure::Disk => (PinnedFileError::Disk, PinnedFileFailure::Disk { detail }),
            FileFetchFailure::Cancelled => return Self::CANCELLED,
        };
        Self { error, failure: Some(failure) }
    }
}

/// What is known of a file while somebody waits for it.
#[derive(Default)]
struct State {
    received: u64,
    waiting: usize,
    ended: Option<Result<(PathBuf, PinnedFileSource), NotThere>>,
}

/// A file on its way.
#[derive(Default)]
struct OnItsWay {
    state: Mutex<State>,
    moved: Condvar,
}

impl OnItsWay {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

/// How a declaration of the installation has a file prepared for a connector (`PinnedEntryRecipe`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EntryRecipe {
    pub id: PinnedFileKey,
    pub archive: String,
    pub entry: String,
    pub required: Vec<String>,
}

/// What an unpacked folder was made from. The published desktop writes the same words.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MadeFrom<'a> {
    schema: u32,
    ready: bool,
    id: &'a PinnedFileKey,
    sha256: String,
    recipe_sha256: &'a str,
    platform: &'a str,
}

/// How a file becomes ready, and how much of it is here while it is fetched.
pub type OnPhase<'a> = dyn FnMut(PreparationPhase, Option<(u64, u64)>) + 'a;

/// The pinned files of one data root.
pub struct PinnedFiles {
    manifest: PathBuf,
    root: PathBuf,
    /// Fetches them; `None` where only what is there already counts.
    fetcher: Option<Arc<dyn FileFetchPort>>,
    on_their_way: Mutex<HashMap<PinnedFileKey, Arc<OnItsWay>>>,
    /// Held while a file is put to a place of the connectors, one for each file.
    placing: Mutex<HashMap<PinnedFileKey, Arc<Mutex<()>>>>,
    checked: CheckedFiles,
}

impl PinnedFiles {
    /// `manifest` names the files of the data root of `layout`. Reads nothing yet.
    pub fn new(manifest: PathBuf, layout: &ResolvedDataLayout, fetcher: Option<Arc<dyn FileFetchPort>>) -> Self {
        Self {
            manifest,
            root: layout.root().to_path_buf(),
            fetcher,
            on_their_way: Mutex::default(),
            placing: Mutex::default(),
            checked: CheckedFiles::default(),
        }
    }

    /// The files the installation names; `None` for one without a list. Fails when nobody can tell.
    pub fn read_list(&self) -> Result<Option<Vec<PinnedFile>>, AssetFault> {
        let unread = || AssetFault::Disk(String::from("the pinned file manifest cannot be read"));
        let RawReadOutcome::Bytes(bytes) = read_raw(&self.manifest).map_err(|_| unread())? else { return Ok(None) };
        let list = serde_json::from_slice::<Manifest>(&bytes).ok().filter(|list| list.schema_version == 1);
        list.map(|list| Some(list.files)).ok_or_else(unread)
    }

    /// The files the installation names. `None` when it names none that can be read.
    pub fn listed(&self) -> Option<Vec<PinnedFile>> {
        self.read_list().ok()?
    }

    pub fn named(&self, key: &PinnedFileKey) -> Option<PinnedFile> {
        self.listed()?.into_iter().find(|file| file.id == *key)
    }

    /// Where `file` lies, or would once it is there. `None` when its address names no file.
    pub fn place_of(&self, file: &PinnedFile) -> Option<PathBuf> {
        Some(self.root.join(place_below_the_root(file)?))
    }

    /// Whether `file` lies at its place, byte for byte. Fails when nobody can tell.
    pub fn is_whole(&self, file: &PinnedFile) -> Result<bool, AssetFault> {
        self.place_of(file).map_or(Ok(false), |place| self.checked.is_whole(&place, &file.expected()))
    }

    /// The pinned file `key`, checked byte for byte now, and where it came from. It is fetched when it is not
    /// there, for as long as `is_wanted`; `received` hears how much of it is here, and of how much.
    pub fn ensure(
        self: &Arc<Self>,
        key: &PinnedFileKey,
        is_wanted: &dyn Fn() -> bool,
        received: &mut dyn FnMut(u64, u64),
    ) -> Result<(PathBuf, PinnedFileSource), NotThere> {
        let file = self.named(key).ok_or_else(|| NotThere::unknown("the installation pins no such file"))?;
        let on_its_way = loop {
            if !is_wanted() {
                return Err(NotThere::CANCELLED);
            }
            match self.join(&file)? {
                Some(on_its_way) => break on_its_way,
                // Those who waited for it are gone, and it is being given up.
                None => thread::sleep(LOOK),
            }
        };
        let (mut state, mut told) = (on_its_way.state(), None);
        let ended = loop {
            if let Some(ended) = &state.ended {
                break ended.clone();
            }
            if told != Some(state.received) {
                let now = state.received;
                told = Some(now);
                drop(state);
                received(now, file.bytes);
                state = on_its_way.state();
                continue;
            }
            if !is_wanted() {
                break Err(NotThere::CANCELLED);
            }
            state = on_its_way.moved.wait_timeout(state, LOOK).unwrap_or_else(PoisonError::into_inner).0;
        };
        state.waiting -= 1;
        drop(state);
        if ended.is_ok() && told != Some(file.bytes) {
            received(file.bytes, file.bytes);
        }
        ended
    }

    /// Waits for `file` with whoever does already, or has it brought. `None` while it is being given up.
    fn join(self: &Arc<Self>, file: &PinnedFile) -> Result<Option<Arc<OnItsWay>>, NotThere> {
        let mut table = lock(&self.on_their_way);
        if let Some(known) = table.get(&file.id) {
            let mut state = known.state();
            if state.waiting == 0 {
                return Ok(None);
            }
            state.waiting += 1;
            drop(state);
            return Ok(Some(Arc::clone(known)));
        }
        let writer = clear_gate_for_root(&self.root).enter(ClearWriterKind::Download).ok_or(NotThere::CANCELLED)?;
        let on_its_way = Arc::new(OnItsWay::default());
        on_its_way.state().waiting = 1;
        let (files, brought, file, id) = (Arc::clone(self), Arc::clone(&on_its_way), file.clone(), file.id.clone());
        let bring = move || {
            let ended = files.bring(&file, &writer, &mut |received| {
                let mut state = brought.state();
                state.received = received;
                brought.moved.notify_all();
                state.waiting > 0 && writer.is_current()
            });
            lock(&files.on_their_way).remove(&file.id);
            brought.state().ended = Some(ended);
            brought.moved.notify_all();
            drop(writer);
        };
        let busy = |_| NotThere::from(AssetFault::Disk(String::from("no thread is free for the download")));
        thread::Builder::new().name(String::from("pinned-file")).spawn(bring).map_err(busy)?;
        table.insert(id, Arc::clone(&on_its_way));
        Ok(Some(on_its_way))
    }

    /// Cancels all in-flight downloads for this data root and waits until `deadline` for their threads to exit.
    pub fn stop_and_wait(&self, deadline: Instant) -> bool {
        let gate = clear_gate_for_root(&self.root);
        gate.cancel_scope(ClearLevel::Data);
        !gate.wait_for_scope(ClearLevel::Data, deadline).contains(&ClearWriterKind::Download)
    }

    /// Has `file` at its place, from here or from one of its two sources.
    fn bring(
        &self,
        file: &PinnedFile,
        writer: &ClearWriterGuard,
        goes_on: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(PathBuf, PinnedFileSource), NotThere> {
        let invalid = || NotThere::unknown("the pinned file manifest is not valid");
        let place = place_below_the_root(file).ok_or_else(invalid)?;
        let path = file.origin_url.strip_prefix("https://").and_then(|rest| rest.split_once('/'));
        let relayed = format!("https://{GITHUB_RELAY_HOST}/{}", path.ok_or_else(invalid)?.1);
        let mut ended = Err(NotThere::CANCELLED);
        for source in [relayed.as_str(), &file.origin_url] {
            if !writer.is_current() {
                return Err(NotThere::CANCELLED);
            }
            let mut via = PinnedFileSource::Cache;
            let placed = place_file(&self.root, &place, &file.expected(), |into| {
                if !writer.is_current() {
                    return Err(NotThere::CANCELLED);
                }
                let Some(fetcher) = &self.fetcher else {
                    return Err(NotThere::from(FileFetchFailure::Unreachable));
                };
                let url = HttpUrl::parse(source).map_err(|_| invalid())?;
                let from = fetcher.fetch_file(FileFetch { url: &url, into, bytes: file.bytes }, goes_on)?;
                if !writer.is_current() {
                    return Err(NotThere::CANCELLED);
                }
                via = if from == GITHUB_RELAY_HOST { PinnedFileSource::Relay } else { PinnedFileSource::Origin };
                Ok(())
            });
            if !writer.is_current() {
                return Err(NotThere::CANCELLED);
            }
            ended = placed.map(|(path, _)| (path, via));
            if ended.as_ref().map_or_else(NotThere::ends_the_search, |_| true) {
                break;
            }
        }
        ended
    }

    fn turn(&self, key: &PinnedFileKey) -> Arc<Mutex<()>> {
        Arc::clone(lock(&self.placing).entry(key.clone()).or_default())
    }

    /// Copies the delivered `file` to `place`, a path below the data root.
    pub fn copy_to(&self, file: &PinnedFile, delivered: &Path, place: &Path) -> Result<PathBuf, NotThere> {
        let writer = clear_gate_for_root(&self.root).enter(ClearWriterKind::Download).ok_or(NotThere::CANCELLED)?;
        let turn = self.turn(&file.id);
        let _one = lock(&turn);
        writer
            .run_if_current(|| copy_file(&self.root, place, &file.expected(), delivered))
            .ok_or(NotThere::CANCELLED)?
            .map_err(NotThere::from)
    }

    /// The content of a pinned file as `recipe` has it unpacked, and where the file came from. `phase` hears how
    /// it goes; it is not told of the end that failed.
    pub fn prepare(
        self: &Arc<Self>,
        recipe: &EntryRecipe,
        recipe_sha256: &str,
        platform: &str,
        is_wanted: &dyn Fn() -> bool,
        phase: &mut OnPhase<'_>,
    ) -> Result<(PathBuf, PinnedFileSource), NotThere> {
        let file = self.named(&recipe.id).ok_or_else(|| NotThere::unknown("the installation pins no such file"))?;
        phase(PreparationPhase::Download, Some((0, file.bytes)));
        let mut received = |received, total| phase(PreparationPhase::Download, Some((received, total)));
        let (archive, via) = self.ensure(&recipe.id, is_wanted, &mut received)?;
        phase(PreparationPhase::Unpack, None);
        let made_from =
            MadeFrom { schema: 1, ready: true, id: &file.id, sha256: file.sha256.to_hex(), recipe_sha256, platform };
        let made_from = serde_json::to_string(&made_from).map_err(|error| AssetFault::Disk(error.to_string()))?;
        let entries = Path::new(relative_path(LayoutKey::ConnectorRuntime)).join(ENTRIES);
        let what = Unpacking {
            archive: &archive,
            is_plain: recipe.archive == "file",
            entry: &recipe.entry,
            required: &recipe.required,
            made_from: &made_from,
        };
        let entry = {
            let writer = clear_gate_for_root(&self.root).enter(ClearWriterKind::Download).ok_or(NotThere::CANCELLED)?;
            let turn = self.turn(&file.id);
            let _one = lock(&turn);
            let beside = archive.parent().unwrap_or(&self.root);
            writer
                .run_if_current(|| {
                    unpack(&self.root, &entries.join(file.id.as_str()).join(recipe_sha256), beside, &what)
                })
                .ok_or(NotThere::CANCELLED)??
        };
        if !is_wanted() {
            return Err(NotThere::CANCELLED);
        }
        phase(PreparationPhase::Verify, None);
        phase(PreparationPhase::Ready, None);
        Ok((entry, via))
    }
}
