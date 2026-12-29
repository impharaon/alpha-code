//! Documents that are always written whole. A look at one has three answers: what it holds, that there is none, or
//! that it could not be read; and only what was read is ever written over. While something of it cannot be read, what
//! is known is written to a further file beside that. Once it can be, the next write makes one of them.
//!
//! The files are numbered, and the name of each says what is in it: `drafts.json` is the first, `drafts.2.json` has all
//! that was in those before it, and `drafts.2.without.0.json` the same but for the first, which could not be read. So
//! nothing is taken in twice, wherever the application ended while it made one of them, and the later one is right.
//! `file-commits.7.apart.json` has nothing of the others: it was written while nobody could say which there are.

use std::cmp::Reverse;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure, Unread};
use codepuppy_session::UnsentTexts;
use codepuppy_workspace::UnsavedFiles;

use crate::domain_stores::DocumentFile;
use crate::io::{WriteHardening, classify, names_in};

/// How long a document is left alone after a look or a write that went wrong.
const AGAIN_NANOS: u64 = 5_000_000_000;

/// How many names are tried for a file nobody has.
const FREE_NAMES: u32 = 64;

/// One of the files a document lies in. The one with the higher number was written later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Numbered {
    number: u32,
    /// Those before it that are not in it.
    without: Unread,
    /// Nobody could say which there were: none is in it.
    is_apart: bool,
}

impl Numbered {
    /// The file `name` of the document that has the `first` one; `None` when it is none of them.
    fn called(name: &OsStr, first: &Path) -> Option<Self> {
        let said = name.to_str()?.strip_prefix(first.file_stem()?.to_str()?)?.strip_prefix('.')?;
        let mut parts = said.strip_suffix("json")?.split_terminator('.');
        let number = parts.next().map_or(Some(0), |number| number.parse().ok())?;
        let is_apart = parts.clone().eq(["apart"]);
        let mut without = parts.skip(1).map(|number| number.parse().ok());
        let without = without.try_fold(Unread::default(), |without, number| Some(without.with(number?)))?;
        Some(Self { number, without, is_apart }).filter(|file| file.path(first).file_name() == Some(name))
    }

    /// Where it is, beside the `first` one.
    pub(crate) fn path(&self, first: &Path) -> PathBuf {
        if self.number == 0 {
            return first.to_path_buf();
        }
        let mut said = vec![self.number.to_string()];
        if !self.without.is_none() {
            said.push(String::from("without"));
        }
        if self.is_apart {
            said.push(String::from("apart"));
        }
        said.extend(self.without.numbers().map(|number| number.to_string()));
        first.with_extension(said.join(".") + ".json")
    }

    /// The next file after the `last` one, which has everything but what is `unread`.
    fn after(last: Option<&Self>, unread: &Unread) -> Result<Self, StorageFailure> {
        let last = last.map(|last| last.number).max(unread.numbers().next_back());
        let number = last.map_or(Some(0), |last| last.checked_add(1)).ok_or(StorageFailure::Other)?;
        Ok(Self { number, without: unread.clone(), is_apart: false })
    }

    /// Whether it has all that was in `earlier`.
    fn has(&self, earlier: &Self) -> bool {
        !self.is_apart && earlier.number < self.number && !self.without.has(earlier.number)
    }
}

/// The files of the document that has the `first` one, the newest first.
pub(crate) fn files_of(first: &Path) -> Result<Vec<Numbered>, StorageFailure> {
    let names = names_in(first.parent().ok_or(StorageFailure::NotAFile)?)?;
    let mut files: Vec<_> = names.iter().filter_map(|name| Numbered::called(name, first)).collect();
    files.sort_by_key(|file| Reverse(file.number));
    Ok(files)
}

/// One owner-only document that is always written whole, in the file it has and in those beside it.
#[derive(Clone)]
pub(crate) struct WholeDocument {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl WholeDocument {
    pub(crate) fn new(path: PathBuf, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path, hardening }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Reads those `of` its files, or without that all there are. `open` makes a document of the bytes of one;
    /// [`StorageFailure::Unreadable`] from it says that they are none, now or later.
    ///
    /// What was written before a file that is closed for now waits for that one, which may say something else by now.
    pub(crate) fn look<D>(&self, of: Option<&Unread>, open: impl Fn(&[u8]) -> Result<D, StorageFailure>) -> Found<D> {
        let files = match files_of(&self.path) {
            Ok(files) => files,
            Err(failure) => return Found { documents: Vec::new(), unread: None, closed: Some(failure) },
        };
        let (mut documents, mut unread, mut closed) = (Vec::new(), Unread::default(), None);
        let mut known: Vec<Numbered> = Vec::new();
        for file in files {
            if known.iter().any(|later| later.has(&file)) {
                continue;
            }
            if of.is_some_and(|of| !of.has(file.number)) {
                known.push(file);
                continue;
            }
            if closed.is_some() {
                unread = unread.with(file.number);
                continue;
            }
            let read = DocumentFile::new(&file.path(&self.path), Arc::clone(&self.hardening)).read();
            let opened = read.and_then(|read| match read {
                RawReadOutcome::Missing => Ok(None),
                RawReadOutcome::Bytes(bytes) => open(&bytes).map(Some),
            });
            match opened {
                Ok(None) => {}
                Ok(Some(document)) => {
                    documents.push((file.number, document));
                    known.push(file);
                }
                Err(failure) => {
                    unread = unread.with(file.number);
                    closed = (failure != StorageFailure::Unreadable).then_some(failure);
                }
            }
        }
        Found { documents, unread: Some(unread), closed }
    }

    /// Writes the whole document, which has all that was read of it: never over what is `unread`, and in the place of
    /// everything else.
    pub(crate) fn commit(&self, unread: &Unread, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        let files = files_of(&self.path).map_err(MutationFailure::definite)?;
        let last = files.first();
        let goes_on = last.filter(|last| !unread.has(last.number) && !last.is_apart && last.without == *unread);
        let next = goes_on.cloned().map_or_else(|| Numbered::after(last, unread), Ok);
        let next = next.map_err(MutationFailure::definite)?;
        DocumentFile::new(&next.path(&self.path), Arc::clone(&self.hardening)).commit(bytes)?;
        // One that stays is out of date, and the next write tries again.
        let _ = self.remove(files.iter().filter(|file| **file != next && !unread.has(file.number)));
        Ok(())
    }

    /// Reads `file` alone, while nobody can say which others there are.
    pub(crate) fn read_apart(&self, file: &Numbered) -> Result<RawReadOutcome, StorageFailure> {
        DocumentFile::new(&file.path(&self.path), Arc::clone(&self.hardening)).read()
    }

    /// Writes `bytes`, which have nothing of the files there may be, while nobody can say which those are: over the one
    /// it wrote `before`, or else over nothing. Returns the one it wrote.
    pub(crate) fn commit_apart(
        &self,
        before: Option<Numbered>,
        bytes: &[u8],
    ) -> Result<Numbered, MutationFailure<StorageFailure>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let first = u32::try_from(now).unwrap_or(u32::MAX / 2).max(1);
        let apart = |number| Numbered { number, without: Unread::default(), is_apart: true };
        let is_free = |file: &Numbered| {
            let there = fs::symlink_metadata(file.path(&self.path));
            there.is_err_and(|error| error.kind() == ErrorKind::NotFound)
        };
        let file = before.or_else(|| (first..first.saturating_add(FREE_NAMES)).map(apart).find(is_free));
        let file = file.ok_or(MutationFailure::definite(StorageFailure::Other))?;
        DocumentFile::new(&file.path(&self.path), Arc::clone(&self.hardening)).commit(bytes)?;
        Ok(file)
    }

    /// Removes `file` alone.
    pub(crate) fn remove_apart(&self, file: &Numbered) -> Result<(), MutationFailure<StorageFailure>> {
        self.remove([file].into_iter())
    }

    /// Removes what was read of the document. What is `unread` stays.
    pub(crate) fn remove_read(&self, unread: &Unread) -> Result<(), MutationFailure<StorageFailure>> {
        let files = files_of(&self.path).map_err(MutationFailure::definite)?;
        // One at a time, the oldest first: as long as one is there, so is the later one that has all it says.
        files.iter().rev().filter(|file| !unread.has(file.number)).try_for_each(|file| self.remove([file].into_iter()))
    }

    /// Whether it has a file, also while nobody can say which files there are.
    pub(crate) fn is_there(&self) -> bool {
        files_of(&self.path).map_or(true, |files| !files.is_empty())
    }

    /// Removes the document, what could not be read of it too.
    pub(crate) fn remove_all(&self) -> Result<(), MutationFailure<StorageFailure>> {
        self.remove(files_of(&self.path).map_err(MutationFailure::definite)?.iter())
    }

    fn remove<'a>(&self, files: impl Iterator<Item = &'a Numbered>) -> Result<(), MutationFailure<StorageFailure>> {
        let (mut is_changed, mut stayed) = (false, None);
        for file in files {
            match fs::remove_file(file.path(&self.path)) {
                Ok(()) => is_changed = true,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => stayed = Some(classify(&error)),
            }
        }
        let folder = self.path.parent().filter(|_| is_changed);
        let synced = folder.map_or(Ok(()), |folder| self.hardening.sync_directory(folder));
        stayed.map_or(Ok(()), |failure| Err(MutationFailure::definite(failure)))?;
        synced.map_err(|_| MutationFailure::Ambiguous {
            correlation_id: self.path.display().to_string(),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        })
    }
}

impl std::fmt::Debug for WholeDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WholeDocument").field("path", &self.path).finish_non_exhaustive()
    }
}

/// What a look at a document found.
#[derive(Debug)]
pub struct Found<D> {
    /// What could be read, each with the number of its file, the newest first.
    pub(crate) documents: Vec<(u32, D)>,
    /// What could not; `None` when nobody can say which files there are.
    pub(crate) unread: Option<Unread>,
    /// Why something could not be read that another look may read.
    pub(crate) closed: Option<StorageFailure>,
}

/// Where the documents of one kind are kept.
#[derive(Clone, Debug)]
pub struct WholeStore<D> {
    document: WholeDocument,
    encode: fn(&D) -> Vec<u8>,
    decode: fn(&[u8]) -> Option<D>,
}

/// The texts that were typed in the chats and not sent. A data clear takes them with the rest.
pub type UnsentTextsFileStore = WholeStore<UnsentTexts>;

/// What was typed in files and is not in them. A data clear takes it with the rest.
pub type UnsavedFilesStore = WholeStore<UnsavedFiles>;

impl WholeStore<UnsentTexts> {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let document = WholeDocument::new(layout.path(LayoutKey::State).join("drafts.json"), hardening);
        Self { document, encode: UnsentTexts::encode, decode: UnsentTexts::decode }
    }
}

impl WholeStore<UnsavedFiles> {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let document = WholeDocument::new(layout.path(LayoutKey::State).join("unsaved-files.json"), hardening);
        Self { document, encode: UnsavedFiles::encode, decode: UnsavedFiles::decode }
    }
}

impl<D> WholeStore<D> {
    /// The file it has.
    pub fn path(&self) -> &Path {
        self.document.path()
    }
}

/// A look that is to be made. It reads files, so a worker [runs](Self::run) it.
pub struct Look<D> {
    store: WholeStore<D>,
    of: Option<Unread>,
}

impl<D> Look<D> {
    pub fn run(self) -> Found<D> {
        let open = |bytes: &[u8]| (self.store.decode)(bytes).ok_or(StorageFailure::Unreadable);
        self.store.document.look(self.of.as_ref(), open)
    }
}

/// A write that is to be made, on the base of what was read by then.
pub struct Write<D> {
    store: WholeStore<D>,
    document: D,
    unread: Unread,
}

impl<D> Write<D> {
    /// Whether the disk has it now.
    pub fn run(&self) -> bool {
        self.store.document.commit(&self.unread, &(self.store.encode)(&self.document)).is_ok()
    }
}

/// When what changes in memory is written: one write at a time, and after one that went wrong none for a while.
#[derive(Debug, Default)]
pub struct WritePace {
    /// How many writes are on their way.
    writes: usize,
    /// When the write that went wrong last was asked for.
    failed: Option<MonotonicInstant>,
}

impl WritePace {
    /// Whether a write may begin at `now`.
    pub fn is_free(&self, now: MonotonicInstant) -> bool {
        self.writes == 0 && !rests(self.failed, now)
    }

    /// The next write waits for nothing.
    pub const fn is_due(&mut self) {
        self.failed = None;
    }

    /// A write is on its way.
    pub const fn begins(&mut self) {
        self.writes += 1;
    }

    /// The write that was asked for at `begun` ended.
    pub fn ended(&mut self, begun: MonotonicInstant, is_written: bool) {
        self.not_begun();
        self.failed = (!is_written).then_some(begun);
    }

    /// The write never began.
    pub const fn not_begun(&mut self) {
        self.writes = self.writes.saturating_sub(1);
    }
}

/// How a document stands on the disk that goes on changing in memory. What it is changed into is written whole, once
/// it is known what is there.
#[derive(Debug)]
pub struct Kept<D> {
    store: WholeStore<D>,
    /// What lies there for certain, in one piece; `None` while nobody knows, or while it lies there in more of them.
    stored: Option<D>,
    /// What of it could not be read. `None` while nobody knows which files there are, and until then nothing is written.
    unread: Option<Unread>,
    /// Another look may read some of that.
    is_closed: bool,
    /// Whether a look was taken in.
    is_begun: bool,
    /// When the last look was handed over, and whether it is on its way.
    looked: Option<MonotonicInstant>,
    is_looking: bool,
    pace: WritePace,
}

/// Whether what went wrong at `since` is left alone still.
pub(crate) fn rests(since: Option<MonotonicInstant>, now: MonotonicInstant) -> bool {
    since.is_some_and(|since| now.saturating_elapsed_since(since) < AGAIN_NANOS)
}

impl<D: Clone + Default + PartialEq> Kept<D> {
    pub const fn new(store: WholeStore<D>) -> Self {
        let (stored, unread, is_closed, is_begun) = (None, None, false, false);
        let pace = WritePace { writes: 0, failed: None };
        Self { store, stored, unread, is_closed, is_begun, looked: None, is_looking: false, pace }
    }

    /// The first look, or one at what could not be read so far; `None` while one is on its way.
    pub fn look(&self) -> Option<Look<D>> {
        (!self.is_looking).then(|| Look { store: self.store.clone(), of: self.unread.clone() })
    }

    /// A look was handed over at `now`.
    pub const fn looks(&mut self, now: MonotonicInstant) {
        (self.looked, self.is_looking) = (Some(now), true);
    }

    /// Whether to look again at `now`: something may be readable by now, or the first look was lost.
    pub fn is_to_look(&self, now: MonotonicInstant) -> bool {
        let is_due = self.is_closed || !self.is_begun && self.looked.is_some();
        is_due && !self.is_looking && self.pace.writes == 0 && !rests(self.looked, now)
    }

    /// Takes in what a look found. Returns what goes beneath what is in memory, the newest first: what no earlier look
    /// read. The first one has always something, be it that nothing is kept.
    pub fn found(&mut self, found: Found<D>) -> Vec<D> {
        let mut documents: Vec<D> = found.documents.into_iter().map(|(_, document)| document).collect();
        (self.is_closed, self.is_looking) = (found.closed.is_some(), false);
        self.stored = match (&self.unread, &found.unread, &documents[..]) {
            (None, Some(_), []) => Some(D::default()),
            (None, Some(_), [all]) => Some(all.clone()),
            (Some(_), _, []) => self.stored.take(),
            _ => None,
        };
        if found.unread.is_some() {
            self.unread = found.unread;
        }
        if !std::mem::replace(&mut self.is_begun, true) && documents.is_empty() {
            documents.push(D::default());
        }
        documents
    }

    /// Whether nothing lies there that could not be read.
    pub fn has_read_all(&self) -> bool {
        self.unread.as_ref().is_some_and(Unread::is_none)
    }

    /// Whether the disk takes nothing for now: the last look could not say which files there are.
    pub const fn takes_nothing(&self) -> bool {
        self.is_begun && self.unread.is_none()
    }

    /// What lies there for certain.
    pub const fn stored(&self) -> Option<&D> {
        self.stored.as_ref()
    }

    /// The look that was handed over ended without an answer.
    pub const fn not_looked(&mut self) {
        self.is_looking = false;
    }

    /// The data root is emptied, of what could not be read too.
    pub fn is_emptied(&mut self) {
        self.stored = Some(D::default());
    }

    /// The data root may have been emptied or not: what is known is written again.
    pub fn is_uncertain(&mut self) {
        self.stored = None;
    }

    /// The next write waits for nothing.
    pub const fn is_due(&mut self) {
        self.pace.is_due();
    }

    /// Whether a write is to begin at `now`. `is_current` says of the document on the disk that nothing changed since.
    pub fn is_to_write(&self, now: MonotonicInstant, is_current: impl FnOnce(&D) -> bool) -> bool {
        let is_free = self.unread.is_some() && self.pace.is_free(now);
        is_free && !self.stored.as_ref().is_some_and(is_current)
    }

    /// Whether the disk has `current` and stays with it: no write of another state is on its way.
    pub fn has_stored(&self, current: &D) -> bool {
        self.unread.is_some() && self.pace.writes == 0 && self.stored.as_ref() == Some(current)
    }

    /// The write of `document`; `None` before it is known what is there.
    pub fn write(&self, document: D) -> Option<Write<D>> {
        self.unread.clone().map(|unread| Write { store: self.store.clone(), document, unread })
    }

    /// A write is on its way.
    pub const fn begins(&mut self) {
        self.pace.begins();
    }

    /// The write that was asked for at `begun` ended: the disk has what `written` says, or `None` when it went wrong.
    pub fn ended(&mut self, begun: MonotonicInstant, written: Option<Write<D>>) {
        self.pace.ended(begun, written.is_some());
        // Something was read since: that is not in it.
        let written = written.filter(|written| Some(&written.unread) == self.unread.as_ref());
        self.stored = written.map(|written| written.document);
    }

    /// The write never began.
    pub const fn not_begun(&mut self) {
        self.pace.not_begun();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_support::{next_list_breaks_off, root};

    /// Seconds of a clock that only goes on.
    fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    fn typed(text: &str) -> UnsentTexts {
        let draft = json!({ "revision": 1, "key": { "window": 1, "workspace": "ws_1" }, "typed": 2, "text": text });
        let document = json!({ "v": 10, "pressed": 3, "drafts": { "1": draft } });
        UnsentTexts::decode(document.to_string().as_bytes()).unwrap()
    }

    /// A run that begins, with what it finds.
    fn begins(store: &UnsentTextsFileStore) -> (Kept<UnsentTexts>, Vec<UnsentTexts>) {
        let mut kept = Kept::new(store.clone());
        let found = kept.look().unwrap().run();
        kept.looks(at(0));
        let texts = kept.found(found);
        (kept, texts)
    }

    /// Writes `texts` as they are now. Returns whether the disk took them.
    fn write(kept: &mut Kept<UnsentTexts>, texts: &UnsentTexts) -> bool {
        assert!(kept.is_to_write(at(0), |stored| stored == texts));
        let write = kept.write(texts.clone()).unwrap();
        kept.begins();
        let is_written = write.run();
        kept.ended(at(0), is_written.then_some(write));
        assert_eq!(kept.has_stored(texts), is_written);
        is_written
    }

    /// What nobody can read for now: another thing is in the place of the file, which lies `aside`.
    fn close(file: &Path, aside: &Path) {
        fs::rename(file, aside).unwrap();
        fs::create_dir(file).unwrap();
    }

    fn open(file: &Path, aside: &Path) {
        fs::remove_dir(file).unwrap();
        fs::rename(aside, file).unwrap();
    }

    fn names(store: &UnsentTextsFileStore) -> Vec<String> {
        let entries = fs::read_dir(store.path().parent().unwrap()).unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// The first file, and what was written while nobody could read that one.
    const TWO: [&str; 2] = ["drafts.1.without.0.json", "drafts.json"];

    /// Writes "since" while nobody can read "before", which lies in the first file.
    fn in_two_files(root: &Path, store: &UnsentTextsFileStore) {
        assert!(write(&mut begins(store).0, &typed("before")));
        let aside = root.join("aside");
        close(store.path(), &aside);
        assert!(write(&mut begins(store).0, &typed("since")));
        open(store.path(), &aside);
        assert_eq!(names(store), TWO);
    }

    #[test]
    fn a_document_is_kept_for_its_owner_and_a_look_makes_nothing() {
        let (root, layout, hardening) = root("kept-whole");
        let store = UnsentTextsFileStore::new(&layout, hardening.clone());
        let (mut kept, found) = begins(&store);
        assert_eq!((found, root.0.exists()), (vec![UnsentTexts::default()], false));
        assert!(!kept.is_to_write(at(0), |stored| *stored == UnsentTexts::default()), "nothing is what is there");
        assert!(write(&mut kept, &typed("a new idea")) && hardening.restricted() > 0);
        assert_eq!(store.path(), root.0.join("state").join("drafts.json"));
        assert_eq!((begins(&store).1, names(&store)), (vec![typed("a new idea")], vec![String::from("drafts.json")]));
        // The data root is emptied, and then it is not after all.
        kept.is_emptied();
        assert!(kept.has_stored(&UnsentTexts::default()));
        kept.is_uncertain();
        assert!(kept.is_to_write(at(0), |stored| *stored == UnsentTexts::default()));

        let store = UnsavedFilesStore::new(&layout, hardening);
        let files =
            br#"{"v":1,"files":[{"directory":"/repo","path":"a.txt","base":"one\n","text":"mine\n","line":0}]}"#;
        let files = UnsavedFiles::decode(files).unwrap();
        let mut kept = Kept::new(store.clone());
        let found = kept.look().unwrap().run();
        assert_eq!(kept.found(found), [UnsavedFiles::default()]);
        assert!(kept.write(files.clone()).unwrap().run());
        assert_eq!(store.path(), root.0.join("state").join("unsaved-files.json"));
        let mut kept = Kept::new(store);
        let found = kept.look().unwrap().run();
        assert_eq!(kept.found(found), [files]);
    }

    /// One edit while the file is locked costs nothing of what is in it, in that run and in the later ones, and once it
    /// can be read one file has it all.
    #[test]
    fn what_cannot_be_read_now_is_never_written_over_and_joins_what_was_written_since() {
        let (root, layout, hardening) = root("kept-closed");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        assert!(write(&mut begins(&store).0, &typed("before")));
        let aside = root.0.join("aside");
        close(store.path(), &aside);
        let was = fs::read(&aside).unwrap();

        let (mut kept, found) = begins(&store);
        assert_eq!(found, [UnsentTexts::default()]);
        for text in ["since", "since then"] {
            assert!(write(&mut kept, &typed(text)));
            assert_eq!(names(&store), TWO);
        }
        // It opens while this run goes on. A write that began before that is no word on what is there now.
        let begun = kept.write(typed("since then and more")).unwrap();
        kept.begins();
        assert!(begun.run() && !kept.is_to_look(at(60)), "a write is on its way");
        open(store.path(), &aside);
        let look = kept.look().unwrap();
        kept.looks(at(60));
        assert_eq!(kept.found(look.run()), [typed("before")]);
        kept.ended(at(60), Some(begun));
        assert!(!kept.has_stored(&typed("since then and more")));

        // The end of the application comes first, and the next run cannot read it either.
        close(store.path(), &aside);
        let (mut kept, found) = begins(&store);
        assert_eq!(found, [typed("since then and more")]);
        assert!(kept.has_stored(&found[0]) && !kept.is_to_look(at(4)) && kept.is_to_look(at(5)));
        assert!(write(&mut kept, &typed("the third run")));
        assert_eq!(fs::read(&aside).unwrap(), was);

        open(store.path(), &aside);
        let (mut kept, found) = begins(&store);
        assert_eq!(found, [typed("the third run"), typed("before")], "the newest first");
        assert!(kept.is_to_write(at(0), |_| true), "it lies there in two files");
        assert!(write(&mut kept, &typed("all of it")));
        assert_eq!((begins(&store).1, names(&store)), (vec![typed("all of it")], vec![String::from("drafts.2.json")]));
    }

    /// What no build of now can read stays as it is, and nobody waits for it.
    #[test]
    fn what_is_damaged_stays_and_the_next_document_lies_beside_it() {
        let (_root, layout, hardening) = root("kept-damaged");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        let first = store.path().to_path_buf();
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        let files = [("drafts.json", "drafts.1.without.0.json"), ("drafts.1.json", "drafts.2.without.0.1.json")];
        for (at_place, (name, beside)) in files.into_iter().enumerate() {
            fs::write(first.with_file_name(name), format!("{{ {at_place}")).unwrap();
            let (mut kept, found) = begins(&store);
            assert_eq!(found, [UnsentTexts::default()]);
            assert!(!kept.is_to_look(at(60)), "another look says the same");
            assert!(write(&mut kept, &typed("since")) && write(&mut kept, &typed("since then")));
            let (kept, found) = begins(&store);
            assert_eq!(found, [typed("since then")]);
            assert!(kept.has_stored(&found[0]));
            assert_eq!(fs::read_to_string(first.with_file_name(name)).unwrap(), format!("{{ {at_place}"));
            assert_eq!(names(&store).len(), at_place + 2);
            fs::remove_file(first.with_file_name(beside)).unwrap();
        }
    }

    /// Nobody knows what is there before a look said it, and one that was lost is made again.
    #[test]
    fn nothing_is_written_before_a_look() {
        let (_root, layout, hardening) = root("kept-first-look");
        let mut kept = Kept::new(UnsentTextsFileStore::new(&layout, hardening));
        assert!(kept.write(typed("too early")).is_none());
        assert!(!kept.is_to_write(at(0), |_| false) && !kept.has_stored(&UnsentTexts::default()));
        assert!(!kept.is_to_look(at(60)), "the start asks for it");
        let look = kept.look().unwrap();
        kept.looks(at(60));
        assert!(kept.look().is_none() && !kept.is_to_look(at(120)), "it is on its way");
        drop(look);
        kept.not_looked();
        assert!(!kept.is_to_look(at(64)) && kept.is_to_look(at(65)));
        let look = kept.look().unwrap();
        assert_eq!(kept.found(look.run()), [UnsentTexts::default()]);
        assert!(kept.write(typed("in time")).is_some() && !kept.is_to_look(at(120)));
    }

    /// The application ended while it made one document of several, or the disk did not let the others go. Whatever is
    /// there of them says nothing any more: no text is back twice, and none of an earlier time.
    #[test]
    fn a_document_made_of_several_counts_once_wherever_that_broke_off() {
        let (root, layout, hardening) = root("kept-broken-off");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        in_two_files(&root.0, &store);
        let two = TWO.map(|name| store.path().with_file_name(name)).map(|file| (fs::read(&file).unwrap(), file));
        let (mut kept, found) = begins(&store);
        assert_eq!(found, [typed("since"), typed("before")], "the newest first");
        assert!(write(&mut kept, &typed("all of it")));
        assert_eq!(names(&store), ["drafts.2.json"]);
        for left in [&two[..], &two[..1], &two[1..]] {
            left.iter().for_each(|(bytes, file)| fs::write(file, bytes).unwrap());
            let (mut kept, found) = begins(&store);
            assert_eq!(found, [typed("all of it")]);
            assert!(kept.has_stored(&found[0]), "it is there in one piece");
            // They go with the next write.
            assert!(write(&mut kept, &typed("and more")) && write(&mut kept, &typed("all of it")));
            assert_eq!(names(&store), ["drafts.2.json"]);
        }

        let (stays, aside) = (store.path().with_file_name("drafts.1.json"), root.0.join("aside"));
        fs::write(&stays, &two[0].0).unwrap();
        close(&stays, &aside);
        assert!(write(&mut kept, &typed("and more")), "nobody waits for what does not go");
        open(&stays, &aside);
        assert_eq!((begins(&store).1, names(&store).len()), (vec![typed("and more")], 2));
    }

    /// The later of two files says what became of the text in the earlier one. While it cannot be read, that waits too.
    #[test]
    fn what_an_earlier_file_has_waits_for_a_later_one_that_is_closed() {
        let (root, layout, hardening) = root("kept-later-closed");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        in_two_files(&root.0, &store);
        let (later, aside) = (store.path().with_file_name(TWO[0]), root.0.join("aside"));
        close(&later, &aside);
        let (mut kept, found) = begins(&store);
        assert_eq!(found, [UnsentTexts::default()]);
        assert!(write(&mut kept, &typed("the third")));
        assert_eq!(names(&store), [TWO[0], "drafts.2.without.0.1.json", TWO[1]]);
        assert!(!kept.is_to_look(at(4)) && kept.is_to_look(at(5)));
        open(&later, &aside);
        let look = kept.look().unwrap();
        kept.looks(at(5));
        assert_eq!(kept.found(look.run()), [typed("since"), typed("before")], "both, and what is in memory above them");
        assert!(write(&mut kept, &typed("all of it")));
        assert_eq!((begins(&store).1, names(&store)), (vec![typed("all of it")], vec![String::from("drafts.3.json")]));
    }

    /// A list of what is there that broke off is none, whatever it had named by then: a file it did not come to would be
    /// taken for gone, and what it has would be written over or counted twice.
    #[test]
    fn a_list_of_the_files_that_broke_off_is_none() {
        for told in 0..=TWO.len() {
            let (root, layout, hardening) = root("kept-list");
            let store = UnsentTextsFileStore::new(&layout, hardening);
            in_two_files(&root.0, &store);
            next_list_breaks_off(told);
            let (mut kept, found) = begins(&store);
            assert_eq!((found, kept.write(typed("too early")).is_none()), (vec![UnsentTexts::default()], true));
            assert!(!kept.is_to_write(at(60), |_| false) && kept.is_to_look(at(5)));
            let look = kept.look().unwrap();
            kept.looks(at(5));
            assert!(
                kept.takes_nothing() && !Kept::new(store.clone()).takes_nothing(),
                "that one was not looked at yet"
            );
            assert_eq!(kept.found(look.run()), [typed("since"), typed("before")], "{told}");
            assert!(!kept.takes_nothing());

            next_list_breaks_off(told);
            assert!(!write(&mut kept, &typed("all of it")));
            assert_eq!(names(&store), TWO, "nothing is written or removed by it");
            assert!(!kept.is_to_write(at(4), |_| false) && kept.is_to_write(at(5), |_| false), "after a moment");
            next_list_breaks_off(told);
            assert!(store.document.remove_all().is_err());
            kept.is_due();
            assert!(write(&mut kept, &typed("all of it")));
            assert_eq!(names(&store), ["drafts.2.json"]);
        }
    }

    #[test]
    fn the_name_of_a_file_says_what_is_in_it() {
        let first = Path::new("/state/drafts.json");
        let called = |name: &str| Numbered::called(OsStr::new(name), first);
        let file = |number, without: &[u32]| Numbered {
            number,
            without: without.iter().fold(Unread::default(), |all, one| all.with(*one)),
            is_apart: false,
        };
        let named = [
            ("drafts.json", file(0, &[])),
            ("drafts.1.without.0.json", file(1, &[0])),
            ("drafts.12.json", file(12, &[])),
            ("drafts.12.without.0.11.json", file(12, &[11, 0])),
            ("drafts.12.apart.json", Numbered { is_apart: true, ..file(12, &[]) }),
        ];
        for (name, file) in named {
            assert_eq!((file.path(first), called(name)), (first.with_file_name(name), Some(file)));
        }
        let others = "drafts.0.json drafts.02.json drafts.+2.json drafts.2.without.json drafts.2.without.1.0.json \
            drafts.2.with.0.json drafts.2.bak.json drafts.json.bak .drafts.json.tmp-7-0 drafts drafts. unsent.json \
            drafts.4294967296.json drafts.2.without.0.0.json drafts.02.apart.json drafts.0.apart.json drafts.2.apart.1.json";
        for name in others.split_whitespace() {
            assert_eq!(called(name), None, "{name}");
        }
        assert_eq!(Numbered::after(Some(&file(u32::MAX, &[])), &Unread::default()), Err(StorageFailure::Other));
    }
}
