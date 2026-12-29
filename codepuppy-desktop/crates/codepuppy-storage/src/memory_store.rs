//! The folder of the user's memories (ADR-025#workspace): `Memory` in the folder they work in while they have no project,
//! where version 0.3.10 keeps them too. The files are the user's: they lie open beside whatever else the user puts there,
//! and nothing here touches one that is no memory. The composition root decides where that folder is.
//!
//! What engines read of them is a copy in the data root ([`MemoryContextStore`]).

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    CommitKind, CommitOutcome, CommitSource, ExpectedTarget, FileCommitRequest, FileFailure, FileReplacePort,
    MEMORY_CONTEXT_DIR, MemoryCommitError, MemoryContextPorts, MemoryFile, MemoryMark, MemoryPorts, ReadContext,
    RecoveryVerdict,
};

use crate::io::{WriteHardening, classify, names_in, read_files, read_raw, write_durable};
use crate::workspace_files::{NoPlatformFacts, WorkspaceFileStore, stored_failure};

/// Name of the memory directory inside the user's visible workspace directory.
const MEMORY_DIR: &str = "Memory";
const SUFFIX: &str = ".md";

/// The memory directory inside the user's visible workspace directory.
fn user_memory_dir(user_workspace: &Path) -> PathBuf {
    user_workspace.join(MEMORY_DIR)
}

/// The memory files of one user. Clones share one commit queue.
///
/// Other programs write these files at any moment, so each change goes the way of every file of the user
/// ([`WorkspaceFileStore`]): what was really replaced or taken away is looked at, and goes back when it is not what was
/// expected. What a change needs beside the file is hidden, and a change that was cut short is made good before the
/// next look, so the list neither misses a memory nor has one too many.
#[derive(Clone)]
pub struct MemoryFileStore {
    /// `None` where the user has no folder: there are no memories then, and none can be stored.
    dir: Option<PathBuf>,
    commits: WorkspaceFileStore,
    hardening: Arc<dyn WriteHardening>,
    /// Held during every look and change. Whether a change may have been cut short, by the end of the last run too.
    cut_short: Arc<Mutex<bool>>,
}

impl std::fmt::Debug for MemoryFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryFileStore").field("dir", &self.dir).finish_non_exhaustive()
    }
}

type Refused = MutationFailure<MemoryCommitError>;

const CHANGED: Refused = MutationFailure::Definite { error: MemoryCommitError::RevisionConflict };

impl MemoryFileStore {
    /// The files below `user_folder`, the one they work in while they have no project. What is being changed is recorded
    /// in the data root of `layout`.
    pub fn new(user_folder: Option<&Path>, layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let commits = WorkspaceFileStore::new(layout, Arc::clone(&hardening), |_, _| Ok(()));
        Self { dir: user_folder.map(user_memory_dir), commits, hardening, cut_short: Arc::new(Mutex::new(true)) }
    }

    fn dir(&self) -> Result<&Path, StorageFailure> {
        self.dir.as_deref().ok_or(StorageFailure::Other)
    }

    /// The folder by the path that leads through no link; `None` while it is not there.
    fn real_folder(&self) -> Result<Option<CanonicalDirectory>, StorageFailure> {
        let real = match fs::canonicalize(self.dir()?) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            real => real.map_err(|error| classify(&error))?,
        };
        let folder = real.to_str().and_then(|path| CanonicalDirectory::new(path).ok());
        folder.map(Some).ok_or(StorageFailure::Other)
    }

    /// Begins a look or a change, for as long as the answer is held. What was cut short is made good first.
    fn begin(&self) -> MutexGuard<'_, bool> {
        let mut cut_short = self.cut_short.lock().unwrap_or_else(PoisonError::into_inner);
        if *cut_short && let Ok(Some(folder)) = self.real_folder() {
            let ends = self.commits.recover_pending_for(&folder, &NoPlatformFacts, &|_| false);
            *cut_short = ends.contains(&RecoveryVerdict::LeftUncertain);
        }
        cut_short
    }

    /// The paths of the memory files by their names, with what the disk says of them. A folder or a link of such a name
    /// is none.
    fn listed(&self) -> Result<Vec<(String, PathBuf, fs::Metadata)>, StorageFailure> {
        let Some(dir) = &self.dir else { return Ok(Vec::new()) };
        let names = names_in(dir)?.into_iter().filter_map(|name| name.into_string().ok());
        let names = names.filter(|name| name.ends_with(SUFFIX) && !name.starts_with('.'));
        let of = |name: String| {
            let path = dir.join(&name);
            let file = fs::symlink_metadata(&path).ok()?;
            file.is_file().then_some((name, path, file))
        };
        Ok(names.filter_map(of).collect())
    }

    /// Changes the file `name` in the folder, if it is one. `is_new` makes the folder.
    fn change(
        &self,
        name: &str,
        is_new: bool,
        change: impl FnOnce(&CanonicalDirectory) -> (CommitOutcome, Option<PathBuf>),
    ) -> Result<(), Refused> {
        if Path::new(name).file_name().is_none_or(|own| own != name) {
            return Err(refused(StorageFailure::OutsideDataRoot));
        }
        let mut cut_short = self.begin();
        if is_new {
            fs::create_dir_all(self.dir().map_err(refused)?).map_err(|error| refused(classify(&error)))?;
        }
        let folder = self.real_folder().map_err(refused)?.ok_or(CHANGED)?;
        match change(&folder) {
            (CommitOutcome::Saved { .. }, _) => Ok(()),
            (CommitOutcome::Changed { .. }, _) => Err(CHANGED),
            (CommitOutcome::Failed(failure), _) => Err(refused(stored_failure(failure))),
            (CommitOutcome::Unknown(_), place) => {
                *cut_short = true;
                let correlation_id = place.map_or_else(|| name.to_owned(), |place| place.display().to_string());
                Err(MutationFailure::Ambiguous { correlation_id, cause: AmbiguousCause::DurabilityUnconfirmed })
            }
        }
    }

    /// Makes the new file at `copy`, which is empty yet, the user's alone and gives it `bytes`.
    fn fill(&self, copy: &Path, bytes: &[u8]) -> Result<(), FileFailure> {
        let filled = self.hardening.restrict_to_owner(copy).and_then(|()| {
            let mut file = OpenOptions::new().write(true).open(copy)?;
            file.write_all(bytes)
        });
        filled.map_err(|error| FileFailure::from(classify(&error)))
    }
}

const fn refused(failure: StorageFailure) -> Refused {
    MutationFailure::Definite { error: MemoryCommitError::Storage(failure) }
}

fn changed_at(file: &fs::Metadata) -> UtcTimestamp {
    let since = file.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let millis = since.and_then(|since| i64::try_from(since.as_millis()).ok());
    millis.map_or(UtcTimestamp::UNIX_EPOCH, UtcTimestamp::from_epoch_millis)
}

impl MemoryPorts for MemoryFileStore {
    fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure> {
        let read = |(name, path, file): (String, PathBuf, fs::Metadata)| {
            let bytes = match read_raw(&path) {
                // It went between the two looks.
                Ok(RawReadOutcome::Missing) => return None,
                Ok(RawReadOutcome::Bytes(bytes)) => Ok(bytes),
                Err(failure) => Err(failure),
            };
            Some(MemoryFile { updated_at: changed_at(&file), name, bytes })
        };
        let _held = self.begin();
        Ok(self.listed()?.into_iter().filter_map(read).collect())
    }

    fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure> {
        let mark = |(name, _, file): (String, PathBuf, fs::Metadata)| {
            let (written, len) = (file.modified().ok(), file.len());
            MemoryMark { name, written, len }
        };
        let _held = self.begin();
        let mut marks: Vec<_> = self.listed()?.into_iter().map(mark).collect();
        marks.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(marks)
    }

    fn commit(&self, name: &str, expected: Option<&RevisionToken>, bytes: &[u8]) -> Result<(), Refused> {
        let wanted = expected.map_or(ExpectedTarget::Absent, |seen| ExpectedTarget::present_digest(seen.clone(), None));
        self.change(name, expected.is_none(), |root| {
            let mut fill = |copy: &Path| self.fill(copy, bytes);
            let source = CommitSource::WriteToPath(&mut fill);
            // The file itself: a link of its name is another one, not the way to it.
            let kind = CommitKind::GitRestore;
            let mut request = FileCommitRequest { root, place: name, kind, expected: wanted, source };
            self.commits.commit_file_with_location(&mut request, &NoPlatformFacts)
        })
    }

    fn remove(&self, name: &str, expected: &RevisionToken) -> Result<(), Refused> {
        let expected = ExpectedTarget::present_digest(expected.clone(), None);
        self.change(name, false, |root| self.commits.remove_file_with_location(root, name, &expected, &NoPlatformFacts))
    }

    fn folder(&self) -> Result<PathBuf, StorageFailure> {
        let dir = self.dir()?;
        fs::create_dir_all(dir).map_err(|error| classify(&error))?;
        Ok(dir.to_owned())
    }
}

/// The files of the data root a running engine reads the memories from.
pub struct MemoryContextStore {
    folder: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl MemoryContextStore {
    /// Those of the data root `root`.
    pub fn new(root: &Path, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { folder: root.join(MEMORY_CONTEXT_DIR), hardening }
    }
}

impl MemoryContextPorts for MemoryContextStore {
    fn written(&self) -> Result<Option<Vec<ReadContext>>, StorageFailure> {
        read_files(&self.folder)
    }

    fn put(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.folder.join(name);
        let says_so = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == text.as_bytes());
        if says_so() {
            return Ok(());
        }
        let written = write_durable(&path, text.as_bytes(), Confidentiality::OwnerOnly, self.hardening.as_ref());
        // An engine reads what is there, also when nobody could confirm that it survives a power cut.
        if says_so() { Ok(()) } else { written }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::process::Command;

    use super::*;
    use crate::test_support::{at_the_next_move, root};

    fn at(bytes: &[u8]) -> RevisionToken {
        RevisionToken::of_bytes(bytes)
    }

    const CONFLICT: Result<(), Refused> = Err(CHANGED);

    /// When another program comes in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum At {
        /// The new text is on its way into the file beside the memory.
        Filling,
        /// The memory was looked at, and the two are about to change places.
        Exchange,
        /// They have.
        Exchanged,
    }

    type Another = Box<dyn FnOnce() + Send>;

    /// A disk on which another program comes in at one moment, and which says which files it made the user's alone.
    #[derive(Default)]
    struct Shared {
        /// Whether two files can change places in one step.
        swaps: bool,
        another: Mutex<Option<(At, Another)>>,
        restricted: Mutex<Vec<PathBuf>>,
    }

    impl Shared {
        fn lets_in(&self, at: At, another: impl FnOnce() + Send + 'static) {
            *self.another.lock().unwrap() = Some((at, Box::new(another)));
        }

        fn is_now(&self, now: At) {
            let another = self.another.lock().unwrap().take_if(|(at, _)| *at == now);
            if let Some((_, another)) = another {
                another();
            }
        }
    }

    impl WriteHardening for Shared {
        fn restrict_to_owner(&self, path: &Path) -> io::Result<()> {
            // The record of the change is no file of the user.
            if path.parent().is_some_and(|folder| folder.ends_with(MEMORY_DIR)) {
                self.restricted.lock().unwrap().push(path.to_path_buf());
                self.is_now(At::Filling);
            }
            Ok(())
        }

        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            self.is_now(At::Exchange);
            if !self.swaps {
                return Err(io::Error::from(ErrorKind::Unsupported));
            }
            let between = one.with_extension("between");
            fs::rename(other, &between)?;
            fs::rename(one, other)?;
            fs::rename(&between, one)?;
            self.is_now(At::Exchanged);
            Ok(())
        }
    }

    /// Everything in `folder`, what is hidden too, by its name.
    fn all_in(folder: &Path) -> Vec<(String, String)> {
        let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap());
        let mut all: Vec<_> = entries
            .map(|entry| (entry.file_name().into_string().unwrap(), fs::read_to_string(entry.path()).unwrap()))
            .collect();
        all.sort();
        all
    }

    fn only(text: &str) -> Vec<(String, String)> {
        vec![(String::from("one.md"), text.to_owned())]
    }

    fn listed(store: &MemoryFileStore) -> Vec<(String, String)> {
        let marked: Vec<_> = store.marks().unwrap().into_iter().map(|mark| mark.name).collect();
        let files = store.files().unwrap();
        assert_eq!(marked, files.iter().map(|file| file.name.clone()).collect::<Vec<_>>());
        files.into_iter().map(|file| (file.name, String::from_utf8(file.bytes.unwrap()).unwrap())).collect()
    }

    #[test]
    fn only_the_markdown_files_that_lie_in_the_folder_are_memories() {
        let (root, layout, hardening) = root("memory-names");
        let store = MemoryFileStore::new(Some(&root.0.join("code-puppy")), &layout, hardening.clone());
        let dir = root.0.join("code-puppy").join("Memory");
        assert_eq!((store.files(), store.marks()), (Ok(Vec::new()), Ok(Vec::new())), "there is no folder yet");
        assert!(!dir.exists(), "a look makes none");
        assert_eq!(store.folder().unwrap(), dir);

        fs::write(dir.join("one.md"), b"one").unwrap();
        fs::write(dir.join(".hidden.md"), b"x").unwrap();
        fs::write(dir.join("picture.png"), b"x").unwrap();
        fs::create_dir(dir.join("folder.md")).unwrap();
        // Where the system has no such program there is no link either.
        let _ = Command::new("/bin/ln").arg("-s").arg(root.0.join("elsewhere")).arg(dir.join("link.md")).status();
        let files = store.files().unwrap();
        assert_eq!(
            files.iter().map(|file| (file.name.as_str(), file.bytes.clone())).collect::<Vec<_>>(),
            [("one.md", Ok(b"one".to_vec()))]
        );
        assert!(files[0].updated_at > UtcTimestamp::UNIX_EPOCH);
        assert_eq!(store.marks().unwrap().iter().map(|mark| mark.len).collect::<Vec<_>>(), [3]);
        // A name that leads out of the folder is no memory.
        let outside = store.commit("../out.md", None, b"x");
        assert_eq!(outside, Err(refused(StorageFailure::OutsideDataRoot)));
        assert_eq!(store.remove("../code-puppy", &at(b"")), outside);
        assert!(!root.0.join("code-puppy").join("out.md").exists());

        // Without a folder of the user there are none, and nothing is written anywhere.
        let nowhere = MemoryFileStore::new(None, &layout, hardening);
        assert_eq!((nowhere.files(), nowhere.marks()), (Ok(Vec::new()), Ok(Vec::new())));
        assert_eq!(nowhere.commit("one.md", None, b"x"), Err(refused(StorageFailure::Other)));
        assert_eq!(nowhere.folder(), Err(StorageFailure::Other));
    }

    #[test]
    fn a_change_goes_by_what_is_stored_and_touches_no_other_file() {
        let (root, layout, _) = root("memory-cas");
        let disk = Arc::new(Shared::default());
        let store = MemoryFileStore::new(Some(&root.0), &layout, disk.clone());
        let dir = root.0.join("Memory");
        store.commit("one.md", None, b"one").unwrap();
        assert_eq!(disk.restricted.lock().unwrap().len(), 1, "it is the user's alone before it holds a word");
        fs::write(dir.join("notes.txt"), b"mine").unwrap();
        assert_eq!(store.commit("one.md", None, b"another"), CONFLICT, "a new one takes nobody's place");
        let first = store.marks().unwrap();

        // The user's editor saves the file after the desktop read it.
        fs::write(dir.join("one.md"), b"by hand").unwrap();
        assert_ne!(store.marks().unwrap(), first);
        assert_eq!(store.commit("one.md", Some(&at(b"one")), b"two"), CONFLICT);
        assert_eq!(store.remove("one.md", &at(b"one")), CONFLICT);
        assert_eq!(fs::read(dir.join("one.md")).unwrap(), b"by hand");
        store.commit("one.md", Some(&at(b"by hand")), b"two").unwrap();
        store.remove("one.md", &at(b"two")).unwrap();
        assert_eq!(store.remove("one.md", &at(b"two")), CONFLICT);
        assert_eq!(fs::read(dir.join("notes.txt")).unwrap(), b"mine");
        assert_eq!(store.files(), Ok(Vec::new()));
    }

    /// An editor saves the memory at any moment of a change, on a volume that can swap two files and on one that cannot.
    /// What it saved is there afterwards, and the change is refused as every conflict is.
    #[test]
    fn what_an_editor_saves_while_a_memory_is_replaced_survives() {
        for (swaps, at_what) in [(true, At::Filling), (true, At::Exchange), (false, At::Filling), (false, At::Exchange)]
        {
            let (root, layout, _) = root("memory-replace");
            let disk = Arc::new(Shared { swaps, ..Shared::default() });
            let store = MemoryFileStore::new(Some(&root.0), &layout, disk.clone());
            let folder = root.0.join("Memory");
            store.commit("one.md", None, b"one").unwrap();

            let file = folder.join("one.md");
            disk.lets_in(at_what, move || fs::write(&file, "by hand").unwrap());
            assert_eq!(store.commit("one.md", Some(&at(b"one")), b"two"), CONFLICT, "{swaps} {at_what:?}");
            assert_eq!(all_in(&folder), only("by hand"), "{swaps} {at_what:?}");
            assert_eq!(listed(&store), only("by hand"));
            store.commit("one.md", Some(&at(b"by hand")), b"two").unwrap();
            assert_eq!(all_in(&folder), only("two"), "nothing is left beside it");

            // A new one does not take the place of a file that was made meanwhile either.
            let new = folder.join("new.md");
            disk.lets_in(At::Filling, move || fs::write(&new, "theirs").unwrap());
            assert_eq!(store.commit("new.md", None, b"mine"), CONFLICT);
            assert_eq!(fs::read(folder.join("new.md")).unwrap(), b"theirs");
        }
    }

    /// The same for a memory that is deleted: the editor saves it after it was looked at and before it is taken away.
    #[test]
    fn what_an_editor_saves_while_a_memory_is_deleted_survives() {
        let (root, layout, hardening) = root("memory-delete");
        let store = MemoryFileStore::new(Some(&root.0), &layout, hardening);
        let folder = root.0.join("Memory");
        store.commit("one.md", None, b"one").unwrap();
        at_the_next_move(false, |file| fs::write(file, "by hand").unwrap());
        assert_eq!(store.remove("one.md", &at(b"one")), CONFLICT);
        assert_eq!((all_in(&folder), listed(&store)), (only("by hand"), only("by hand")));

        // It is made anew while the one the user saw goes: that one stays.
        at_the_next_move(true, |file| fs::write(file, "anew").unwrap());
        store.remove("one.md", &at(b"by hand")).unwrap();
        assert_eq!(all_in(&folder), only("anew"));
        store.remove("one.md", &at(b"anew")).unwrap();
        assert_eq!((all_in(&folder), listed(&store)), (Vec::new(), Vec::new()));
    }

    /// The application ends in the middle of a change. The next start lists the memory once, as it was or as it was to
    /// be, and what an editor saved in between when it did.
    #[test]
    fn a_change_that_was_cut_short_neither_loses_a_memory_nor_leaves_a_second_one() {
        let ends =
            |swaps: bool, at_what: Option<At>, theirs: Option<&'static str>, change: &dyn Fn(&MemoryFileStore)| {
                let (root, layout, _) = root("memory-cut-short");
                let disk = Arc::new(Shared { swaps, ..Shared::default() });
                let store = MemoryFileStore::new(Some(&root.0), &layout, disk.clone());
                let folder = root.0.join("Memory");
                store.commit("one.md", None, b"one").unwrap();
                let file = folder.join("one.md");
                match at_what {
                    Some(at_what) => disk.lets_in(at_what, || panic!("the application ends")),
                    None => at_the_next_move(true, move |_| {
                        theirs.into_iter().for_each(|text| fs::write(&file, text).unwrap());
                        panic!("the application ends")
                    }),
                }
                assert!(catch_unwind(AssertUnwindSafe(|| change(&store))).is_err(), "it ended there");
                let next =
                    MemoryFileStore::new(Some(&root.0), &layout, Arc::new(Shared { swaps, ..Shared::default() }));
                let found = listed(&next);
                let is_beside = |entry: &(String, String)| !found.contains(entry);
                let beside = all_in(&folder).into_iter().filter(is_beside).map(|(_, text)| text).collect::<Vec<_>>();
                (found, beside)
            };
        let alone = |text: &str| (only(text), Vec::new());
        let replace = |store: &MemoryFileStore| drop(store.commit("one.md", Some(&at(b"one")), b"two"));
        let delete = |store: &MemoryFileStore| drop(store.remove("one.md", &at(b"one")));
        assert_eq!(ends(true, Some(At::Filling), None, &replace), alone("one"));
        assert_eq!(ends(true, Some(At::Exchange), None, &replace), alone("one"));
        assert_eq!(ends(true, Some(At::Exchanged), None, &replace), alone("two"));
        // Without the swap the file is away for a moment, and so it is while it is deleted.
        assert_eq!(ends(false, None, None, &replace), alone("one"));
        // Somebody may have the one that was moved aside open and write into it later: it stays, and is no memory.
        let both = (only("by hand"), vec![String::from("one")]);
        assert_eq!(ends(false, None, Some("by hand"), &replace), both);
        assert_eq!(ends(true, None, None, &delete), alone("one"));
        assert_eq!(ends(true, None, Some("by hand"), &delete), alone("by hand"));
    }
}
