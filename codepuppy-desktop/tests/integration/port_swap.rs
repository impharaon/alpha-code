//! Integration (G4, AC-04): the same journey through the same host, first over a replay
//! registration source and an in-memory settings store, then with the composition root swapping
//! in the engine models file and the settings file of a real data root. Snapshots, rendered page
//! trees and drawn elements are identical, and the committed document bytes are the same: no
//! domain, feature or binding knows which port it was given.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken};
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};
use codepuppy_desktop::{Composition, HostEnvironment, Presented, Surface};
use codepuppy_engine::ReplayRegistrationSource;
use codepuppy_storage::{WorkspaceFileStore, WriteHardening};
use codepuppy_ui::Locale;
use codepuppy_workspace::{
    DraftKey, FileFailure, FileReplacePort, FolderDisk, FolderFilesPort, FolderGitPort, GitChange, GitChangeKind,
    GitError, GitHunk, TREE_ROWS, TreeLimits, TreeRow, TreeRowKind, WindowWork,
};
use feature_models::DRAFT_KEY;
use support::*;

const REGISTERED: [(&str, &str); 2] = [(PLATFORM, "fable"), (BYOK, "deepseek-chat")];

/// Everything one run produced that another run with other ports must reproduce.
#[derive(Debug, PartialEq)]
struct Observed {
    settings: codepuppy_settings::Snapshot,
    models: codepuppy_models::Snapshot,
    session: codepuppy_session::Snapshot,
    presented: Vec<Presented>,
    drawn: Vec<Vec<Drawn>>,
    delivered: Vec<(PromptDelivery, String)>,
}

/// The journey over `composition`'s host, with the environment `environment` builds around the
/// engine transport.
fn journey(
    composition: &Composition,
    environment: impl FnOnce(Arc<dyn codepuppy_session::Ports>) -> HostEnvironment,
) -> Observed {
    let transport = ScriptedTransport::new(vec![PromptAdmission::Admitted], Vec::new());
    let host = composition.desktop_host(config(Locale::ZhCn), environment(transport.clone()));
    let models_window = host.open_window(Surface::Models);
    let settings_window = host.open_window(Surface::Settings);
    let (models_id, settings_id) = (models_window.window(), settings_window.window());
    let mut models_rt = runtime(models_window, false);
    let mut settings_rt = runtime(settings_window, true);

    press(&mut settings_rt, "settings/followup#1");
    type_font_size(&mut settings_rt, 16);
    press(&mut settings_rt, Surface::Models.tab_key());
    press(&mut settings_rt, "models/new-chat");
    press(&mut settings_rt, "models/new-chat#2");
    refresh(&mut models_rt);
    press(&mut models_rt, "models/picker");
    press(&mut models_rt, "models/picker-option-byok");
    press(&mut models_rt, DRAFT_KEY);
    type_text(&mut models_rt, "端口替换前后行为一致");
    press(&mut models_rt, "models/send");
    refresh(&mut settings_rt);

    Observed {
        settings: host.settings_snapshot(),
        models: host.window_models(models_id),
        session: host.session_snapshot(),
        presented: vec![host.presented(models_id).unwrap(), host.presented(settings_id).unwrap()],
        drawn: vec![rendered(&models_rt), rendered(&settings_rt)],
        delivered: transport.submitted().into_iter().map(|sent| (sent.delivery, sent.text)).collect(),
    }
}

#[test]
fn swapping_replay_and_memory_ports_for_file_ports_changes_nothing_observable() {
    let memory = MemorySettings::default();
    let scratch = TempRoot::new("ports-memory", BuildChannel::Prod);
    let in_memory = journey(&scratch.compose(), |prompts| {
        let replay = ReplayRegistrationSource::new(Ok(ready(&REGISTERED)));
        memory_environment(memory.clone(), Box::new(replay), Some(prompts))
    });

    let root = TempRoot::new("ports", BuildChannel::Prod);
    let composition = root.compose();
    write_engine_models(&composition, &REGISTERED);
    let on_disk = journey(&composition, |prompts| environment(Some(prompts)));

    assert_eq!(in_memory.delivered, vec![(PromptDelivery::Steer, String::from("端口替换前后行为一致"))]);
    let ui = &in_memory.settings.ui.as_ref().unwrap().value;
    assert_eq!((ui.general.followup, ui.appearance.font_size), (PromptDelivery::Steer, 16));
    assert_eq!(ui.models.new_chat, format!("{BYOK}/deepseek-chat"));
    assert_eq!(in_memory.models.preflight, None);
    assert_eq!(in_memory, on_disk);
    let committed = fs::read(composition.layout.path(LayoutKey::Settings)).unwrap();
    assert_eq!(memory.bytes().unwrap(), committed, "both stores hold the same document bytes");
}

#[test]
fn a_missing_engine_models_file_is_loading_not_an_empty_registration() {
    let root = TempRoot::new("ports-missing", BuildChannel::Dev);
    let composition = root.compose();
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let models = host.models_snapshot();
    assert_eq!(models.engine.facts, codepuppy_contracts::models::EngineModelFacts::NotReady);
    assert_eq!(models.preflight, Some(codepuppy_contracts::models::PreflightBlockReason::NotReady));
    assert!(!root.path.exists(), "building the host reads; it writes nothing");

    // The registration source is swapped at the composition root; the host keeps working.
    write_engine_models(&composition, &REGISTERED);
    host.replace_registration(Box::new(codepuppy_engine::FileRegistrationSource::new(&composition.layout, GENERATION)))
        .unwrap();
    assert_eq!(host.models_snapshot().preflight, None);
}

// ── the files of a folder, without a window ──────────────────────────────────────────────────

/// One folder as something else than the desktop sees and changes it.
trait Folder {
    fn root(&self) -> CanonicalDirectory;
    fn put(&self, path: &str, content: &[u8]);
    fn remove(&self, path: &str);
    /// Whether anybody may write the file.
    fn allow(&self, path: &str, writes: bool);
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    /// Nobody confirms the next write.
    fn unheard(&self);
    /// The file holds `content` by the time the next write that was let through arrives; `None` when it
    /// is gone by then.
    fn meanwhile(&self, path: &str, content: Option<&str>);
}

/// What somebody else does to a file between the decision to write it and the write.
type Meanwhile = Arc<Mutex<Option<(String, Option<String>)>>>;

fn happens(meanwhile: &Meanwhile, folder: &dyn Folder) {
    match meanwhile.lock().unwrap().take() {
        Some((path, Some(content))) => folder.put(&path, content.as_bytes()),
        Some((path, None)) => folder.remove(&path),
        None => {}
    }
}

#[derive(Clone, Default)]
struct MemoryFile {
    bytes: Vec<u8>,
    closed: bool,
}

/// A folder in memory whose version control knows what was staged.
#[derive(Clone, Default)]
struct MemoryFolder {
    files: Arc<Mutex<BTreeMap<String, MemoryFile>>>,
    staged: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    unheard: Arc<AtomicBool>,
    meanwhile: Meanwhile,
}

impl MemoryFolder {
    fn disk(&self) -> FolderDisk {
        FolderDisk { files: Arc::new(self.clone()), store: Arc::new(self.clone()), git: Arc::new(self.clone()) }
    }
}

impl Folder for MemoryFolder {
    fn root(&self) -> CanonicalDirectory {
        CanonicalDirectory::new("/in/memory").unwrap()
    }

    fn put(&self, path: &str, content: &[u8]) {
        self.files.lock().unwrap().entry(path.to_owned()).or_default().bytes = content.to_vec();
    }

    fn remove(&self, path: &str) {
        self.files.lock().unwrap().remove(path);
    }

    fn allow(&self, path: &str, writes: bool) {
        self.files.lock().unwrap().get_mut(path).unwrap().closed = !writes;
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).map(|file| file.bytes.clone())
    }

    fn unheard(&self) {
        self.unheard.store(true, Ordering::SeqCst);
    }

    fn meanwhile(&self, path: &str, content: Option<&str>) {
        *self.meanwhile.lock().unwrap() = Some((path.to_owned(), content.map(str::to_owned)));
    }
}

impl FolderFilesPort for MemoryFolder {
    fn list(
        &self,
        _: &CanonicalDirectory,
        expanded: &BTreeSet<String>,
        _: &TreeLimits,
    ) -> Result<Vec<TreeRow>, FileFailure> {
        // One level is enough here: a folder is its name, with what is in it only while it is open.
        let row = |path: &str, depth, kind| TreeRow {
            path: path.to_owned(),
            name: path.rsplit('/').next().unwrap().to_owned(),
            depth,
            kind,
        };
        let files = self.files.lock().unwrap();
        let mut rows: Vec<TreeRow> = Vec::new();
        for path in files.keys().filter(|path| path.contains('/') && !path.starts_with(".git/")) {
            let folder = path.split('/').next().unwrap();
            if rows.iter().all(|row| row.path != folder) {
                rows.push(row(folder, 0, TreeRowKind::Folder));
            }
            if expanded.contains(folder) {
                rows.push(row(path, 1, TreeRowKind::File));
            }
        }
        rows.extend(files.keys().filter(|path| !path.contains('/')).map(|path| row(path, 0, TreeRowKind::File)));
        Ok(rows)
    }

    fn place(&self, _: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
        if path.split('/').any(|name| name == "..") { Err(FileFailure::Outside) } else { Ok(path.to_owned()) }
    }

    fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
        FolderFilesPort::read(self, root, path).map(|_| Path::new(root.as_str()).join(path))
    }

    fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
        self.place(root, path)?;
        Folder::read(self, path).ok_or(FileFailure::Missing)
    }
}

impl FileReplacePort for MemoryFolder {
    fn replace(
        &self,
        _: &CanonicalDirectory,
        place: &str,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<FileFailure>> {
        happens(&self.meanwhile, self);
        if self.files.lock().unwrap().get(place).is_some_and(|file| file.closed) {
            return Err(MutationFailure::definite(FileFailure::NoPermission));
        }
        if Folder::read(self, place).as_deref() != expected {
            return Err(MutationFailure::definite(FileFailure::Changed));
        }
        self.put(place, bytes);
        if !self.unheard.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::DurabilityUnconfirmed })
    }
}

impl MemoryFolder {
    /// What is at `path`, if it is what was `seen` there.
    fn as_seen(&self, path: &str, seen: Option<&RevisionToken>) -> Result<Option<Vec<u8>>, GitError> {
        let now = Folder::read(self, path);
        let is_as_seen = now.as_deref().map(RevisionToken::of_bytes).as_ref() == seen;
        is_as_seen.then_some(now).ok_or(GitError::Changed)
    }
}

impl FolderGitPort for MemoryFolder {
    fn changes(&self, _: &CanonicalDirectory) -> Result<Vec<GitChange>, GitError> {
        let (files, staged) = (self.files.lock().unwrap(), self.staged.lock().unwrap());
        let paths: BTreeSet<&String> =
            files.keys().chain(staged.keys()).filter(|path| !path.starts_with(".git/")).collect();
        let change = |path: &String| {
            let (now, then) = (files.get(path).map(|file| &file.bytes), staged.get(path));
            let kind = match (now, then) {
                (now, then) if now == then => return None,
                (None, _) => GitChangeKind::Deleted,
                (_, None) => GitChangeKind::Added,
                _ => GitChangeKind::Modified,
            };
            let lines =
                |bytes: Option<&Vec<u8>>| bytes.map_or(0, |bytes| String::from_utf8_lossy(bytes).lines().count());
            let (additions, deletions) = (lines(now) as u32, lines(then) as u32);
            Some(GitChange {
                path: path.clone(),
                kind,
                additions: Some(additions),
                deletions,
                seen: now.map(|now| RevisionToken::of_bytes(now)),
            })
        };
        Ok(paths.into_iter().filter_map(change).collect())
    }

    fn hunks(&self, _: &CanonicalDirectory, _: &str) -> Result<Vec<GitHunk>, GitError> {
        Ok(Vec::new())
    }

    fn stage(&self, _: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        let now = self.as_seen(path, seen)?;
        let mut staged = self.staged.lock().unwrap();
        match now {
            Some(bytes) => staged.insert(path.to_owned(), bytes),
            None => staged.remove(path),
        };
        Ok(())
    }

    fn revert(&self, _: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        self.as_seen(path, seen)?;
        let staged = self.staged.lock().unwrap().get(path).cloned();
        self.put(path, &staged.ok_or(GitError::Refused)?);
        Ok(())
    }

    fn prefix(&self, _: &CanonicalDirectory) -> Result<String, GitError> {
        Ok(String::new())
    }
}

/// A folder of this computer.
#[derive(Clone)]
struct RealFolder {
    root: PathBuf,
    unheard: Arc<AtomicBool>,
    meanwhile: Meanwhile,
}

/// The files of this computer, reached a moment after the write was let through.
struct Late {
    folder: RealFolder,
    store: WorkspaceFileStore,
}

impl FileReplacePort for Late {
    fn replace(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<FileFailure>> {
        happens(&self.folder.meanwhile, &self.folder);
        self.store.replace(root, place, expected, bytes)
    }

    fn commit_file(
        &self,
        request: &mut codepuppy_workspace::FileCommitRequest<'_>,
        files: &dyn FolderFilesPort,
    ) -> codepuppy_workspace::CommitOutcome {
        happens(&self.folder.meanwhile, &self.folder);
        self.store.commit_file(request, files)
    }

    fn recover_pending(
        &self,
        files: &dyn FolderFilesPort,
        closes: codepuppy_workspace::Closes<'_>,
    ) -> Vec<codepuppy_workspace::RecoveryVerdict> {
        self.store.recover_pending(files, closes)
    }

    fn recover_pending_for(
        &self,
        root: &CanonicalDirectory,
        files: &dyn FolderFilesPort,
        closes: codepuppy_workspace::Closes<'_>,
    ) -> Vec<codepuppy_workspace::RecoveryVerdict> {
        self.store.recover_pending_for(root, files, closes)
    }
}

/// Makes a workspace folder rename durable, unless nobody is to hear of it (does not fault data-root journal writes).
struct Syncing {
    root: PathBuf,
    unheard: Arc<AtomicBool>,
}

impl WriteHardening for Syncing {
    fn restrict_to_owner(&self, path: &Path) -> std::io::Result<()> {
        codepuppy_platform::restrict_file_to_owner(path)
    }

    fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
        if directory.starts_with(&self.root) && self.unheard.swap(false, Ordering::SeqCst) {
            return Err(std::io::Error::from(std::io::ErrorKind::Other));
        }
        codepuppy_platform::sync_directory(directory)
    }

    fn exchange(&self, one: &Path, other: &Path) -> std::io::Result<()> {
        codepuppy_platform::exchange(one, other)
    }
}

impl RealFolder {
    fn new(scratch: &TempRoot) -> Self {
        fs::create_dir_all(&scratch.path).unwrap();
        let root = fs::canonicalize(&scratch.path).unwrap();
        let folder = Self { root, unheard: Arc::default(), meanwhile: Arc::default() };
        let made =
            std::process::Command::new("/usr/bin/env").args(["git", "init", "-q"]).current_dir(&folder.root).status();
        assert!(made.unwrap().success());
        folder
    }

    fn disk(&self) -> FolderDisk {
        let hardening = Arc::new(Syncing { root: self.root.clone(), unheard: Arc::clone(&self.unheard) });
        let files: Arc<dyn FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
        let store = WorkspaceFileStore::in_record_file(
            self.root.with_extension("commits.json"),
            hardening,
            codepuppy_platform::pty::keep_permissions,
        );
        let git_store: Arc<dyn FileReplacePort> = Arc::new(store.clone());
        FolderDisk {
            files: Arc::clone(&files),
            store: Arc::new(Late { folder: self.clone(), store }),
            git: Arc::new(codepuppy_platform::PlatformFolderGit::new(git_store, files)),
        }
    }
}

impl Folder for RealFolder {
    fn root(&self) -> CanonicalDirectory {
        CanonicalDirectory::new(self.root.to_str().unwrap()).unwrap()
    }

    fn put(&self, path: &str, content: &[u8]) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.root.join(path)).unwrap();
    }

    fn allow(&self, path: &str, writes: bool) {
        let path = self.root.join(path);
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(!writes);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.root.join(path)).ok()
    }

    fn unheard(&self) {
        self.unheard.store(true, Ordering::SeqCst);
    }

    fn meanwhile(&self, path: &str, content: Option<&str>) {
        *self.meanwhile.lock().unwrap() = Some((path.to_owned(), content.map(str::to_owned)));
    }
}

/// The edits and changes of one folder as the use cases ask for them, and every answer they got.
struct Replay<'a> {
    disk: FolderDisk,
    folder: &'a dyn Folder,
    work: WindowWork,
    answers: Vec<String>,
}

impl Replay<'_> {
    fn key(&self, path: &str) -> DraftKey {
        DraftKey { directory: self.folder.root(), path: path.to_owned() }
    }

    /// The fence of the terminals and engines keeps one folder closed.
    fn closes(&self) -> impl Fn(&CanonicalDirectory) -> bool + use<> {
        let kept = format!("{}/kept", self.folder.root().as_str());
        move |place| place.as_str().starts_with(&kept)
    }

    fn answer(&mut self, asked: &str, path: &str, answer: impl std::fmt::Debug) {
        let holds = self.folder.read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        self.answers.push(format!("{asked} {path}: {answer:?}, holds {holds:?}"));
    }

    fn open(&mut self, path: &str, typed: &str) {
        let (key, closes) = (self.key(path), self.closes());
        let opened = self.disk.open(&key, &closes);
        self.answer("open", path, opened.as_ref().map(|draft| draft.line().to_owned()));
        if let Ok(mut draft) = opened {
            draft.type_line(typed);
            self.work.drafts.insert(key, draft);
        }
    }

    fn save(&mut self, path: &str, knowingly: bool) {
        let (key, closes) = (self.key(path), self.closes());
        let save = self.work.start_save(&key, knowingly).unwrap();
        let outcome = self.disk.save(&save, &closes);
        let error = self.work.settle_save(save, outcome);
        let next = error.map(|error| (error, error.recovery().as_str()));
        let versions = self.work.drafts[&key].changed_parts();
        self.answer(if knowingly { "write over" } else { "save" }, path, (next, self.work.save.state, versions));
    }

    fn changes(&mut self) {
        let found = self.disk.changes(&self.folder.root(), &BTreeSet::new()).map(|found| found.changes);
        self.answers.push(format!("changes {found:?}"));
    }
}

/// The same business commands over `folder`, with what somebody else does between them.
fn edits(disk: FolderDisk, folder: &dyn Folder) -> Vec<String> {
    for (path, content) in [("a.txt", "one\n"), ("docs/b.txt", "b\n"), ("kept/c.txt", "c\n"), ("image.bin", "\0")] {
        folder.put(path, content.as_bytes());
    }
    let root = folder.root();
    let mut replay = Replay { disk, folder, work: WindowWork::default(), answers: Vec::new() };
    let seen = |path: &str| folder.read(path).as_deref().map(RevisionToken::of_bytes);
    let limits = TreeLimits { folders: BTreeMap::new(), rows: TREE_ROWS };
    let expanded = ["docs", "kept"].map(str::to_owned).into();
    let tree = replay.disk.tree(&root, &expanded, &limits, &replay.closes()).unwrap();
    replay.answers.push(format!("{:?}", tree.rows.iter().map(|row| (&row.path, row.kind)).collect::<Vec<_>>()));
    replay.answers.push(format!("{:?}", tree.protected));
    for path in ["a.txt", "docs/b.txt", "kept/c.txt", "image.bin"] {
        replay.disk.git.stage(&root, path, seen(path).as_ref()).unwrap();
    }

    // What is not edited here, each for its own reason.
    for path in ["kept/c.txt", ".git/nothing", "../elsewhere.txt", "image.bin", "nowhere.txt"] {
        replay.open(path, "never");
    }

    replay.open("a.txt", "mine");
    replay.save("a.txt", false);
    replay.changes();

    // Somebody else writes the file, twice; the second time after the user saw the first version.
    replay.open("a.txt", "mine again");
    folder.put("a.txt", b"theirs\n");
    replay.save("a.txt", false);
    replay.save("a.txt", false);
    folder.put("a.txt", b"theirs again\n");
    replay.save("a.txt", true);
    replay.save("a.txt", true);

    replay.open("docs/b.txt", "gone");
    folder.remove("docs/b.txt");
    replay.save("docs/b.txt", false);
    replay.changes();
    replay.save("docs/b.txt", true);

    replay.open("a.txt", "closed");
    folder.allow("a.txt", false);
    replay.save("a.txt", false);
    folder.allow("a.txt", true);
    folder.unheard();
    replay.save("a.txt", false);

    // Version control puts a file back, and not one that it does not know.
    folder.put("new.txt", b"new\n");
    replay.changes();
    for path in ["a.txt", "new.txt"] {
        let drawn = seen(path);
        let reverted = replay.disk.git.revert(&root, path, drawn.as_ref());
        replay.answer("revert", path, reverted);
    }
    // Not either one that somebody else wrote since it was seen.
    let drawn = seen("new.txt");
    folder.put("new.txt", b"theirs\n");
    let staged = replay.disk.git.stage(&root, "new.txt", drawn.as_ref());
    assert_eq!(staged, Err(GitError::Changed));
    replay.answer("stage", "new.txt", staged);
    let staged = replay.disk.git.stage(&root, "new.txt", seen("new.txt").as_ref());
    replay.answer("stage", "new.txt", staged);
    replay.changes();
    replay.answers
}

#[test]
fn the_same_edits_over_another_disk_are_decided_the_same_way_without_a_window() {
    let memory = MemoryFolder::default();
    let in_memory = edits(memory.disk(), &memory);
    let scratch = TempRoot::new("ports-files", BuildChannel::Dev);
    let real = RealFolder::new(&scratch);
    let on_disk = edits(real.disk(), &real);
    for (one, other) in in_memory.iter().zip(&on_disk) {
        assert_eq!(one, other);
    }
    assert_eq!(in_memory.len(), on_disk.len());
    for decided in [
        "Protected",
        "NotInFolder",
        "NoText",
        "Gone, \"write-anew\"",
        "ChangedOutside, \"compare-versions\"",
        "NoPermission, \"retry-keep-edit\"",
        "Err(Refused)",
    ] {
        assert!(in_memory.iter().any(|answer| answer.contains(decided)), "{decided}: {in_memory:#?}");
    }
}

/// What somebody else does to a file after its save was let through and before it is written is found
/// there too: their version stays, the edit stays, and the user takes one of them knowingly.
#[test]
fn a_change_between_the_decision_and_the_write_is_not_written_over() {
    let memory = MemoryFolder::default();
    let scratch = TempRoot::new("ports-meanwhile", BuildChannel::Dev);
    let real = RealFolder::new(&scratch);
    for (disk, folder) in [(memory.disk(), &memory as &dyn Folder), (real.disk(), &real)] {
        let holds = |path: &str| folder.read(path).map(|bytes| String::from_utf8(bytes).unwrap());
        for path in ["a.txt", "b.txt", "c.txt"] {
            folder.put(path, b"one\n");
        }
        let mut replay = Replay { disk, folder, work: WindowWork::default(), answers: Vec::new() };
        let told = |replay: &mut Replay<'_>, path: &str, knowingly| {
            replay.save(path, knowingly);
            replay.answers.pop().unwrap()
        };

        replay.open("a.txt", "mine");
        folder.meanwhile("a.txt", Some("theirs\n"));
        let answer = told(&mut replay, "a.txt", false);
        assert_eq!(holds("a.txt").as_deref(), Some("theirs\n"), "{answer}");
        assert!(answer.contains("ChangedOutside, \"compare-versions\""), "{answer}");
        assert!(answer.contains("theirs") && answer.contains("mine"), "both are there to compare: {answer}");
        // Only the version that was shown is written over, not one that came in the same moment.
        folder.meanwhile("a.txt", Some("theirs again\n"));
        let answer = told(&mut replay, "a.txt", true);
        assert_eq!(holds("a.txt").as_deref(), Some("theirs again\n"), "{answer}");
        told(&mut replay, "a.txt", true);
        assert_eq!(holds("a.txt").as_deref(), Some("mine\n"));

        replay.open("b.txt", "mine");
        folder.meanwhile("b.txt", None);
        let answer = told(&mut replay, "b.txt", false);
        assert_eq!(holds("b.txt"), None, "{answer}");
        assert!(answer.contains("Gone, \"write-anew\""), "{answer}");
        // It is there again by the time it is to be written anew.
        folder.meanwhile("b.txt", Some("back\n"));
        let answer = told(&mut replay, "b.txt", true);
        assert_eq!(holds("b.txt").as_deref(), Some("back\n"), "{answer}");
        assert!(answer.contains("ChangedOutside"), "{answer}");

        // Somebody wrote just what was to be written.
        replay.open("c.txt", "mine");
        folder.meanwhile("c.txt", Some("mine\n"));
        let answer = told(&mut replay, "c.txt", false);
        assert!(answer.contains("(None, Saved"), "{answer}");
    }
}

/// OBS 3: real `commit_file` through `WorkspaceFileStore` + `PlatformWorkspaceFs` + APFS `exchange`
/// preserves permissions, extended attributes, and resource fork together with the new content.
#[cfg(target_os = "macos")]
#[test]
fn obs_3_real_commit_file_preserves_permissions_extended_attributes_and_resource_fork() {
    use std::os::unix::fs::PermissionsExt;

    let data = TempRoot::new("obs3-data", BuildChannel::Dev);
    let comp = data.compose();
    let work = TempRoot::new("obs3-work", BuildChannel::Dev);
    fs::create_dir_all(&work.path).unwrap();
    let root = CanonicalDirectory::new(fs::canonicalize(&work.path).unwrap().to_str().unwrap()).unwrap();
    let script = Path::new(root.as_str()).join("script.sh");
    fs::write(&script, "echo old\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(
        std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "user.codepuppy.test", "kept"])
            .arg(&script)
            .status()
            .unwrap()
            .success()
    );
    fs::write(format!("{}/..namedfork/rsrc", script.display()), b"rsrc-payload").unwrap();

    let files = codepuppy_platform::PlatformWorkspaceFs;
    let store = WorkspaceFileStore::new(
        &comp.layout,
        Arc::new(codepuppy_desktop::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    );
    let mut req = codepuppy_workspace::FileCommitRequest {
        root: &root,
        place: "script.sh",
        kind: codepuppy_workspace::CommitKind::Save,
        expected: codepuppy_workspace::ExpectedTarget::present_digest(RevisionToken::of_bytes(b"echo old\n"), None),
        source: codepuppy_workspace::CommitSource::Bytes { bytes: b"echo new\n", expected_bytes: Some(b"echo old\n") },
    };
    let outcome = store.commit_file(&mut req, &files);
    assert!(matches!(outcome, codepuppy_workspace::CommitOutcome::Saved { .. }), "{outcome:?}");
    assert_eq!(fs::read_to_string(&script).unwrap(), "echo new\n");
    assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o750, "permissions preserved");
    let xattr =
        std::process::Command::new("/usr/bin/xattr").args(["-p", "user.codepuppy.test"]).arg(&script).output().unwrap();
    assert!(xattr.status.success(), "extended attribute preserved");
    assert_eq!(String::from_utf8_lossy(&xattr.stdout).trim(), "kept");
    assert_eq!(
        fs::read(format!("{}/..namedfork/rsrc", script.display())).unwrap(),
        b"rsrc-payload",
        "resource fork preserved"
    );
    assert!(!store.record_file().exists(), "data-root commit record removed");
}

/// Finding 3: Git revert of a >64 MiB file through the ONE executor (`WorkspaceFileStore::commit_file`)
/// never confuses a metadata stamp with a content digest and restores a concurrent writer's text.
#[cfg(target_os = "macos")]
#[test]
fn finding_3_git_revert_over_64mib_through_single_executor_preserves_concurrent_writer() {
    struct WriteTheirsBeforeFirstSwap(std::sync::atomic::AtomicUsize);
    impl WriteHardening for WriteTheirsBeforeFirstSwap {
        fn restrict_to_owner(&self, path: &Path) -> std::io::Result<()> {
            codepuppy_platform::restrict_file_to_owner(path)
        }
        fn sync_directory(&self, dir: &Path) -> std::io::Result<()> {
            codepuppy_platform::sync_directory(dir)
        }
        fn exchange(&self, one: &Path, other: &Path) -> std::io::Result<()> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                let tmp = other.with_file_name(".prog-b");
                fs::write(&tmp, "theirs\n")?;
                fs::rename(&tmp, other)?;
            }
            codepuppy_platform::exchange(one, other)
        }
    }

    let data = TempRoot::new("f3-data", BuildChannel::Dev);
    let comp = data.compose();
    let repo = TempRoot::new("f3-repo", BuildChannel::Dev);
    fs::create_dir_all(&repo.path).unwrap();
    let root_path = fs::canonicalize(&repo.path).unwrap();
    let root = CanonicalDirectory::new(root_path.to_str().unwrap()).unwrap();
    let big = root_path.join("big.bin");
    fs::write(&big, vec![b'S'; 64 * 1024 * 1024 + 1]).unwrap();
    let run_git = |args: &[&str]| {
        let ok = std::process::Command::new("/usr/bin/env")
            .arg("git")
            .args(args)
            .current_dir(&root_path)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["add", "big.bin"]);
    run_git(&["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false", "commit", "-qm", "big"]);
    fs::write(&big, "mine\n").unwrap();

    let files: Arc<dyn FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn FileReplacePort> = Arc::new(WorkspaceFileStore::new(
        &comp.layout,
        Arc::new(WriteTheirsBeforeFirstSwap(std::sync::atomic::AtomicUsize::new(0))),
        codepuppy_platform::pty::keep_permissions,
    ));
    let git = codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files));
    let seen = git.changes(&root).unwrap().into_iter().find(|c| c.path == "big.bin").unwrap().seen;
    assert_eq!(git.revert(&root, "big.bin", seen.as_ref()), Err(GitError::Changed));
    let actual = fs::read(&big).unwrap();
    assert_eq!(actual.len(), 7, "theirs must be restored over >64 MiB staged file, got {} bytes", actual.len());
    assert_eq!(actual, b"theirs\n");
    let left: Vec<_> = fs::read_dir(&root_path)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
        .collect();
    assert!(left.is_empty(), "leftover temp files: {left:?}");
}

/// Real exFAT Git revert (single cat-file pass + tight 8 MB / 3 MB revert) and APFS rollback race
/// executed through the single `WorkspaceFileStore` + `PlatformFolderGit` path.
#[cfg(target_os = "macos")]
#[test]
fn git_revert_real_exfat_and_rollback_race_through_single_executor() {
    struct Exfat {
        dir: TempRoot,
        dmg: PathBuf,
        mount: PathBuf,
    }
    impl Exfat {
        fn new(tag: &str) -> Self {
            let dir = TempRoot::new(tag, BuildChannel::Dev);
            let mount = dir.path.join("mnt");
            let dmg = dir.path.join("disk.dmg");
            fs::create_dir_all(&mount).unwrap();
            assert!(
                std::process::Command::new("/usr/bin/hdiutil")
                    .args(["create", "-quiet", "-size", "8m", "-fs", "ExFAT", "-volname", "CPPS", "-ov"])
                    .arg(&dmg)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                std::process::Command::new("/usr/bin/hdiutil")
                    .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
                    .arg(&mount)
                    .arg(&dmg)
                    .status()
                    .unwrap()
                    .success()
            );
            Self { dir, dmg, mount }
        }
    }
    impl Drop for Exfat {
        fn drop(&mut self) {
            for force in [false, true] {
                let mut cmd = std::process::Command::new("/usr/bin/hdiutil");
                cmd.args(["detach", "-quiet"]);
                if force {
                    cmd.arg("-force");
                }
                if cmd.arg(&self.mount).status().is_ok_and(|s| s.success()) {
                    break;
                }
            }
            let _ = fs::remove_file(&self.dmg);
            let _ = &self.dir;
        }
    }

    let data = TempRoot::new("exfat-git-data", BuildChannel::Dev);
    let comp = data.compose();
    let vol = Exfat::new("port-swap-exfat");
    let repo_dir = vol.mount.join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let repo_dir = fs::canonicalize(&repo_dir).unwrap();
    fs::write(repo_dir.join("a.txt"), "staged\n").unwrap();
    fs::write(repo_dir.join(".gitattributes"), "*.txt filter=slow\n").unwrap();
    let run_git = |args: &[&str]| {
        assert!(
            std::process::Command::new("/usr/bin/env")
                .arg("git")
                .args(args)
                .current_dir(&repo_dir)
                .status()
                .unwrap()
                .success(),
            "{args:?}"
        );
    };
    run_git(&["init", "-q"]);
    run_git(&["add", "-A"]);
    run_git(&["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false", "commit", "-qm", "first"]);
    fs::write(repo_dir.join("a.txt"), "mine\n").unwrap();

    let root = CanonicalDirectory::new(repo_dir.to_str().unwrap()).unwrap();
    let files: Arc<dyn FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn FileReplacePort> = Arc::new(WorkspaceFileStore::new(
        &comp.layout,
        Arc::new(codepuppy_desktop::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    ));
    let git = codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files));
    let seen = git.changes(&root).unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    let count = vol.dir.path.join("filter-count");
    let filter = format!(
        "printf x >> '{c}'; if [ \"$(wc -c < '{c}')\" -ge 2 ]; then printf 'theirs-lost\\n' > a.txt; fi; cat",
        c = count.display()
    );
    run_git(&["config", "filter.slow.smudge", &filter]);
    git.revert(&root, "a.txt", seen.as_ref()).unwrap();
    assert_eq!(fs::read_to_string(&count).unwrap().len(), 1, "zero git checkout fallback on exFAT");
    assert_eq!(fs::read_to_string(repo_dir.join("a.txt")).unwrap(), "staged\n");

    // Concurrent writer during single cat-file pass on exFAT is preserved.
    fs::write(repo_dir.join("a.txt"), "mine2\n").unwrap();
    let seen2 = git.changes(&root).unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    run_git(&["config", "filter.slow.smudge", "printf 'theirs-exfat\\n' > a.txt; cat"]);
    assert_eq!(git.revert(&root, "a.txt", seen2.as_ref()), Err(GitError::Changed));
    assert_eq!(fs::read_to_string(repo_dir.join("a.txt")).unwrap(), "theirs-exfat\n");

    // Startup recovery uses ONLY `<data root>/state/file-commits.json` and ignores forged folder files.
    let staged_name = String::from(".codepuppy-stage-f00d");
    let aside_name = String::from(".codepuppy-aside-f00d");
    fs::write(repo_dir.join("recover.txt"), "").unwrap(); // empty placeholder!
    fs::write(repo_dir.join(&staged_name), "mine").unwrap();
    fs::write(repo_dir.join(&aside_name), "theirs-whole").unwrap();
    fs::write(repo_dir.join(".codepuppy-commit-0-99"), r#"{"v":1,"target_name":"../../escape"}"#).unwrap();
    let record_file = comp.layout.path(LayoutKey::State).join("file-commits.json");
    fs::create_dir_all(record_file.parent().unwrap()).unwrap();
    let journal = codepuppy_workspace::CommitJournal::new(vec![codepuppy_workspace::CommitRecord {
        id: String::from("f00d"),
        root: root.clone(),
        path: String::from("recover.txt"),
        kind: codepuppy_workspace::CommitKind::Save,
        staged_name,
        aside_name,
        expected: codepuppy_workspace::ExpectedTarget::present_digest(RevisionToken::of_bytes(b"one"), None),
        desired: Some(RevisionToken::of_bytes(b"mine")),
        was_mountpoint: false,
        is_over: false,
    }]);
    fs::write(&record_file, journal.encode()).unwrap();

    // Opening a fresh host runs startup recovery once from `<data root>/state/file-commits.json`.
    let _host = file_host(&comp, None, config(Locale::ZhCn));
    assert_eq!(fs::read_to_string(repo_dir.join("recover.txt")).unwrap(), "theirs-whole");
    assert!(!record_file.exists(), "data-root record cleaned up at startup");
    assert!(repo_dir.join(".codepuppy-commit-0-99").exists(), "forged folder file untouched");
    assert!(!vol.dir.path.join("escape").exists(), "nothing touched outside project");

    // Item 1 end-to-end: kill mid-save on real exFAT, detach volume, fresh DesktopHost startup keeps the
    // record without blocking, re-attach volume, opening the folder (`disk.tree`) restores original whole.
    let d_staged = String::from(".codepuppy-stage-d00d");
    let d_aside = String::from(".codepuppy-aside-d00d");
    fs::write(repo_dir.join("pulled.txt"), "").unwrap();
    fs::write(repo_dir.join(&d_staged), "mine-pulled").unwrap();
    fs::write(repo_dir.join(&d_aside), "original-pulled").unwrap();
    fs::write(
        &record_file,
        codepuppy_workspace::CommitJournal::new(vec![codepuppy_workspace::CommitRecord {
            id: String::from("d00d"),
            root: root.clone(),
            path: String::from("pulled.txt"),
            kind: codepuppy_workspace::CommitKind::Save,
            staged_name: d_staged,
            aside_name: d_aside,
            expected: codepuppy_workspace::ExpectedTarget::present_digest(
                RevisionToken::of_bytes(b"original-pulled"),
                None,
            ),
            desired: Some(RevisionToken::of_bytes(b"mine-pulled")),
            was_mountpoint: false,
            is_over: false,
        }])
        .encode(),
    )
    .unwrap();
    assert!(
        std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&vol.mount)
            .status()
            .unwrap()
            .success()
    );
    let _host_while_detached = file_host(&comp, None, config(Locale::ZhCn));
    assert!(record_file.exists(), "record stays in data root when exFAT drive is detached at startup");
    assert!(
        std::process::Command::new("/usr/bin/hdiutil")
            .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
            .arg(&vol.mount)
            .arg(&vol.dmg)
            .status()
            .unwrap()
            .success()
    );
    let open_disk = FolderDisk {
        files: Arc::clone(&files),
        store: Arc::clone(&store),
        git: Arc::new(codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files))),
    };
    let limits = TreeLimits { folders: BTreeMap::new(), rows: TREE_ROWS };
    let tree = open_disk.tree(&root, &BTreeSet::new(), &limits, &|_| false).unwrap();
    assert!(tree.rows.iter().any(|r| r.path == "pulled.txt"), "restored file appears in opened folder tree");
    assert_eq!(fs::read_to_string(repo_dir.join("pulled.txt")).unwrap(), "original-pulled");
    assert!(!record_file.exists(), "record removed after folder-open recovery completes");
    assert!(
        !fs::read_dir(&repo_dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .any(|n| n.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX) && n != ".codepuppy-commit-0-99")
    );

    // Same with the direct exFAT mountpoint root (`was_mountpoint: true`) using real `PlatformWorkspaceFs::object_facts`.
    let mount_real = fs::canonicalize(&vol.mount).unwrap();
    let mount_root = CanonicalDirectory::new(mount_real.to_str().unwrap()).unwrap();
    fs::write(mount_real.join("at-root.txt"), "").unwrap();
    fs::write(mount_real.join(".codepuppy-stage-d00e"), "mine-root").unwrap();
    fs::write(mount_real.join(".codepuppy-aside-d00e"), "orig-at-root").unwrap();
    fs::write(
        &record_file,
        codepuppy_workspace::CommitJournal::new(vec![codepuppy_workspace::CommitRecord {
            id: String::from("d00e"),
            root: mount_root.clone(),
            path: String::from("at-root.txt"),
            kind: codepuppy_workspace::CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-d00e"),
            aside_name: String::from(".codepuppy-aside-d00e"),
            expected: codepuppy_workspace::ExpectedTarget::present_digest(
                RevisionToken::of_bytes(b"orig-at-root"),
                None,
            ),
            desired: Some(RevisionToken::of_bytes(b"mine-root")),
            was_mountpoint: true,
            is_over: false,
        }])
        .encode(),
    )
    .unwrap();
    assert!(
        std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&vol.mount)
            .status()
            .unwrap()
            .success()
    );
    let _host_detached_root = file_host(&comp, None, config(Locale::ZhCn));
    assert!(record_file.exists(), "mountpoint root record stays when real exFAT drive is detached");
    assert!(
        std::process::Command::new("/usr/bin/hdiutil")
            .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
            .arg(&vol.mount)
            .arg(&vol.dmg)
            .status()
            .unwrap()
            .success()
    );
    open_disk.tree(&mount_root, &BTreeSet::new(), &limits, &|_| false).unwrap();
    assert_eq!(fs::read_to_string(mount_real.join("at-root.txt")).unwrap(), "orig-at-root");
    assert!(!record_file.exists(), "mountpoint root record removed once volume returns and folder opens");
}

/// End-to-end I-45 matrix through the real `WorkspaceFileStore`, `PlatformWorkspaceFs`, `PlatformFolderGit`
/// and `WindowWork`: deleted-and-recreated, another-object-in-place, and Git revert/stage at files 256, 257
/// (untouched across real `renamex_swap` ctime bump), and 259 (same-length overwrite with restored mtime).
#[cfg(unix)]
#[test]
fn i45_matrix_deleted_recreated_object_swap_and_stamped_git_revert_through_real_store() {
    use std::io::Write;
    use std::time::Duration;

    let scratch = TempRoot::new("ports-i45-matrix", BuildChannel::Dev);
    let real = RealFolder::new(&scratch);
    for path in ["reborn-diff.txt", "reborn-same.txt", "obj.txt"] {
        real.put(path, b"one\n");
    }
    let mut replay = Replay { disk: real.disk(), folder: &real, work: WindowWork::default(), answers: Vec::new() };

    // 1) Deleted and made again with different content: disk keeps recreated bytes, editor keeps user's draft.
    replay.open("reborn-diff.txt", "mine");
    real.remove("reborn-diff.txt");
    real.put("reborn-diff.txt", b"reborn-diff\n");
    replay.save("reborn-diff.txt", false);
    let ans_diff = replay.answers.pop().unwrap();
    assert!(ans_diff.contains("ChangedOutside"), "{ans_diff}");
    assert!(ans_diff.contains("reborn-diff") && ans_diff.contains("mine"), "{ans_diff}");
    assert_eq!(fs::read_to_string(real.root.join("reborn-diff.txt")).unwrap(), "reborn-diff\n");
    assert_eq!(replay.work.drafts[&replay.key("reborn-diff.txt")].line(), "mine");

    // 2) Deleted and made again with identical content (new inode, same bytes): never a conflict.
    replay.open("reborn-same.txt", "mine");
    real.remove("reborn-same.txt");
    real.put("reborn-same.txt", b"one\n");
    replay.save("reborn-same.txt", false);
    assert_eq!(fs::read_to_string(real.root.join("reborn-same.txt")).unwrap(), "mine\n");

    // 3) Another object (directory) replaces the file under the same name: refused, child intact, draft kept.
    replay.open("obj.txt", "mine");
    real.remove("obj.txt");
    fs::create_dir_all(real.root.join("obj.txt")).unwrap();
    fs::write(real.root.join("obj.txt/child.txt"), "kept-child\n").unwrap();
    let real_root = real.root();
    let mut direct_req = codepuppy_workspace::FileCommitRequest {
        root: &real_root,
        place: "obj.txt",
        kind: codepuppy_workspace::CommitKind::Save,
        expected: codepuppy_workspace::ExpectedTarget::present_digest(RevisionToken::of_bytes(b"one\n"), None),
        source: codepuppy_workspace::CommitSource::Bytes { bytes: b"mine\n", expected_bytes: Some(b"one\n") },
    };
    let direct_store = WorkspaceFileStore::in_record_file(
        real.root.with_extension("direct-commits.json"),
        Arc::new(codepuppy_desktop::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    );
    assert!(matches!(
        direct_store.commit_file(&mut direct_req, &codepuppy_platform::PlatformWorkspaceFs),
        codepuppy_workspace::CommitOutcome::Changed {
            match_kind: codepuppy_workspace::TargetMatch::AnotherObject(codepuppy_workspace::ObjectKind::Directory),
            ..
        }
    ));
    replay.save("obj.txt", false);
    let ans_obj = replay.answers.pop().unwrap();
    assert!(ans_obj.contains("Some("), "directory swap must be refused, not saved: {ans_obj}");
    assert_eq!(fs::read_to_string(real.root.join("obj.txt/child.txt")).unwrap(), "kept-child\n");
    assert_eq!(replay.work.drafts[&replay.key("obj.txt")].line(), "mine");

    // 4) Files 256, 257 (untouched across real renamex_swap), and 259 (same-length + restored mtime) through real store.
    let git_scratch = TempRoot::new("ports-i45-git259", BuildChannel::Dev);
    fs::create_dir_all(&git_scratch.path).unwrap();
    let repo_dir = fs::canonicalize(&git_scratch.path).unwrap();
    let names: Vec<String> = (0..259usize).map(|at| format!("f{at:03}.txt")).collect();
    for name in &names {
        fs::write(repo_dir.join(name), "staged\n").unwrap();
    }
    let run_git = |args: &[&str]| {
        let out =
            std::process::Command::new("/usr/bin/env").arg("git").args(args).current_dir(&repo_dir).output().unwrap();
        assert!(out.status.success(), "git {args:?} failed");
        out.stdout
    };
    run_git(&["init", "-q"]);
    run_git(&["add", "-A"]);
    run_git(&["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false", "commit", "-qm", "init"]);
    for name in &names {
        fs::write(repo_dir.join(name), "mine01\n").unwrap();
    }
    let data = TempRoot::new("ports-i45-data", BuildChannel::Dev);
    let comp = data.compose();
    let files: Arc<dyn FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn FileReplacePort> = Arc::new(WorkspaceFileStore::new(
        &comp.layout,
        Arc::new(codepuppy_desktop::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    ));
    let git = codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files));
    let root = CanonicalDirectory::new(repo_dir.to_str().unwrap()).unwrap();
    let listed = git.changes(&root).unwrap();
    assert_eq!(listed.len(), 259);
    let (f256, f257, f259) = (&listed[255], &listed[256], &listed[258]);

    // File 256 (last inside open budget): external write rejected, staged version stays in git index.
    fs::write(repo_dir.join(&f256.path), "theirs-256\n").unwrap();
    assert_eq!(git.revert(&root, &f256.path, f256.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(git.stage(&root, &f256.path, f256.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(fs::read_to_string(repo_dir.join(&f256.path)).unwrap(), "theirs-256\n");
    assert_eq!(run_git(&["show", &format!(":{}", f256.path)]), b"staged\n");

    // File 257 (first past open budget, stamped): untouched revert through REAL WorkspaceFileStore succeeds!
    git.revert(&root, &f257.path, f257.seen.as_ref()).unwrap();
    assert_eq!(fs::read_to_string(repo_dir.join(&f257.path)).unwrap(), "staged\n");

    // File 259 (last, stamped): same-length in-place overwrite with mtime restored rejected via ctime!
    let p259 = repo_dir.join(&f259.path);
    let orig_mtime = fs::symlink_metadata(&p259).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let mut handle = fs::OpenOptions::new().write(true).open(&p259).unwrap();
    handle.write_all(b"back59\n").unwrap();
    handle.sync_all().unwrap();
    handle.set_modified(orig_mtime).unwrap();
    drop(handle);
    assert_eq!(git.revert(&root, &f259.path, f259.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(git.stage(&root, &f259.path, f259.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(fs::read_to_string(&p259).unwrap(), "back59\n");
    assert_eq!(run_git(&["show", &format!(":{}", f259.path)]), b"staged\n");
}
