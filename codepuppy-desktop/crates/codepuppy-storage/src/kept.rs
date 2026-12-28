//! Documents that are always written whole. A look at one has three answers: what it holds, that there is none, or
//! that it could not be read; and only what was read is ever written over. While something of it cannot be read, what
//! is known is written to a further file beside that. Once it can be, the next write makes one of them.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure, Unread};
use codepuppy_session::UnsentTexts;
use codepuppy_workspace::UnsavedFiles;

use crate::domain_stores::DocumentFile;
use crate::io::{WriteHardening, classify};

/// How long a document is left alone after a look or a write that went wrong.
const AGAIN_NANOS: u64 = 5_000_000_000;

/// `drafts.json`, then `drafts.1.json` and so on. Of two that were written the later one is the newer.
fn place_of(path: &Path, place: u32) -> PathBuf {
    if place == 0 { path.to_path_buf() } else { path.with_extension(format!("{place}.json")) }
}

/// Every place the document at `path` may lie in, the file it has first.
pub(crate) fn places_of(path: &Path) -> impl Iterator<Item = PathBuf> {
    Unread::ALL.places().map(|place| place_of(path, place))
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

    /// The records of the file commits that did not end, beside the other documents of the state.
    pub(crate) fn file_commits(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self::new(layout.path(LayoutKey::State).join("file-commits.json"), hardening)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Reads what lies in the places `of`. `open` makes a document of its bytes; [`StorageFailure::Unreadable`] from
    /// it says that they are none, now or later.
    pub(crate) fn look<D>(&self, of: Unread, open: impl Fn(&[u8]) -> Result<D, StorageFailure>) -> Found<D> {
        let mut found = Found { documents: Vec::new(), unread: Unread::default(), closed: None };
        for place in of.places().rev() {
            let read = DocumentFile::new(&place_of(&self.path, place), Arc::clone(&self.hardening)).read();
            let opened = read.and_then(|read| match read {
                RawReadOutcome::Missing => Ok(None),
                RawReadOutcome::Bytes(bytes) => open(&bytes).map(Some),
            });
            match opened {
                Ok(document) => found.documents.extend(document),
                Err(failure) => {
                    found.unread = found.unread.with(place);
                    if failure != StorageFailure::Unreadable {
                        found.closed = Some(failure);
                    }
                }
            }
        }
        found
    }

    /// Writes the whole document, which has all that was read of it: behind what is `unread`, so that nothing of that is
    /// written over, and in the place of everything else.
    pub(crate) fn commit(&self, unread: Unread, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        let next = unread.places().next_back().map_or(0, |last| last + 1);
        if !Unread::ALL.places().any(|place| place == next) {
            return Err(MutationFailure::definite(StorageFailure::Other));
        }
        DocumentFile::new(&place_of(&self.path, next), Arc::clone(&self.hardening)).commit(bytes)?;
        // Until these are gone the document is not written: what they still have would come back.
        self.remove(|place| place != next && !unread.has(place))
    }

    /// Removes what was read of the document. What is `unread` stays.
    pub(crate) fn remove_read(&self, unread: Unread) -> Result<(), MutationFailure<StorageFailure>> {
        self.remove(|place| !unread.has(place))
    }

    /// Whether something lies in one of its places.
    pub(crate) fn is_there(&self) -> bool {
        places_of(&self.path).any(|place| place.exists())
    }

    /// Removes the document, what could not be read of it too.
    pub(crate) fn remove_all(&self) -> Result<(), MutationFailure<StorageFailure>> {
        self.remove(|_| true)
    }

    fn remove(&self, which: impl Fn(u32) -> bool) -> Result<(), MutationFailure<StorageFailure>> {
        let mut is_changed = false;
        for place in Unread::ALL.places().filter(|place| which(*place)) {
            match fs::remove_file(place_of(&self.path, place)) {
                Ok(()) => is_changed = true,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(MutationFailure::definite(classify(&error))),
            }
        }
        let folder = self.path.parent().filter(|_| is_changed);
        folder.map_or(Ok(()), |folder| self.hardening.sync_directory(folder)).map_err(|_| MutationFailure::Ambiguous {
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
    /// What could be read, the newest first.
    pub(crate) documents: Vec<D>,
    pub(crate) unread: Unread,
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
    of: Unread,
}

impl<D> Look<D> {
    pub fn run(self) -> Found<D> {
        self.store.document.look(self.of, |bytes| (self.store.decode)(bytes).ok_or(StorageFailure::Unreadable))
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
        self.store.document.commit(self.unread, &(self.store.encode)(&self.document)).is_ok()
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
    /// What of it could not be read. `None` before the first look was taken in, and until then nothing is written.
    unread: Option<Unread>,
    /// Another look may read some of that.
    is_closed: bool,
    /// When the last look was handed over, and whether it is on its way.
    looked: Option<MonotonicInstant>,
    is_looking: bool,
    pace: WritePace,
}

/// Whether what went wrong at `since` is left alone still.
fn rests(since: Option<MonotonicInstant>, now: MonotonicInstant) -> bool {
    since.is_some_and(|since| now.saturating_elapsed_since(since) < AGAIN_NANOS)
}

impl<D: Clone + Default + PartialEq> Kept<D> {
    pub const fn new(store: WholeStore<D>) -> Self {
        let (stored, unread, is_closed) = (None, None, false);
        let pace = WritePace { writes: 0, failed: None };
        Self { store, stored, unread, is_closed, looked: None, is_looking: false, pace }
    }

    /// The first look, or one at what could not be read so far; `None` while one is on its way.
    pub fn look(&self) -> Option<Look<D>> {
        let of = self.unread.unwrap_or(Unread::ALL);
        (!self.is_looking).then(|| Look { store: self.store.clone(), of })
    }

    /// A look was handed over at `now`.
    pub const fn looks(&mut self, now: MonotonicInstant) {
        (self.looked, self.is_looking) = (Some(now), true);
    }

    /// Whether to look again at `now`: something may be readable by now, or the first look was lost.
    pub fn is_to_look(&self, now: MonotonicInstant) -> bool {
        let is_due = if self.unread.is_some() { self.is_closed } else { self.looked.is_some() };
        is_due && !self.is_looking && self.pace.writes == 0 && !rests(self.looked, now)
    }

    /// Takes in what a look found. Returns what goes beneath what is in memory, the newest first: what no earlier look
    /// read. The first one has always something, be it that nothing is kept.
    pub fn found(&mut self, found: Found<D>) -> Vec<D> {
        let Found { mut documents, unread, closed } = found;
        let is_first = self.unread.is_none();
        (self.unread, self.is_closed, self.is_looking) = (Some(unread), closed.is_some(), false);
        if is_first && documents.is_empty() {
            documents.push(D::default());
        }
        if !documents.is_empty() {
            self.stored = documents.first().filter(|_| is_first && documents.len() == 1).cloned();
        }
        documents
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
        self.unread.map(|unread| Write { store: self.store.clone(), document, unread })
    }

    /// A write is on its way.
    pub const fn begins(&mut self) {
        self.pace.begins();
    }

    /// The write that was asked for at `begun` ended: the disk has what `written` says, or `None` when it went wrong.
    pub fn ended(&mut self, begun: MonotonicInstant, written: Option<Write<D>>) {
        self.pace.ended(begun, written.is_some());
        // Something was read since: that is not in it.
        self.stored = written.filter(|written| Some(written.unread) == self.unread).map(|written| written.document);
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
    use crate::test_support::root;

    /// Seconds of a clock that only goes on.
    fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    fn typed(text: &str) -> UnsentTexts {
        let draft = json!({ "revision": 1, "key": { "window": 1, "workspace": "ws_1" }, "typed": 2, "text": text });
        let document = json!({ "v": 9, "pressed": 3, "drafts": { "1": draft } });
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
            assert_eq!(names(&store), ["drafts.1.json", "drafts.json"]);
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
        assert_eq!((begins(&store).1, names(&store)), (vec![typed("all of it")], vec![String::from("drafts.json")]));
    }

    /// What no build of now can read stays as it is, and nobody waits for it.
    #[test]
    fn what_is_damaged_stays_and_the_next_document_lies_beside_it() {
        let (_root, layout, hardening) = root("kept-damaged");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        let first = store.path().to_path_buf();
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        for (at_place, name) in ["drafts.json", "drafts.1.json"].into_iter().enumerate() {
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
            fs::remove_file(first.with_file_name(format!("drafts.{}.json", at_place + 1))).unwrap();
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

    /// What an older file still has would come back with the next start, so the document is not written before it is gone.
    #[test]
    fn a_document_is_written_once_no_other_file_has_it() {
        let (root, layout, hardening) = root("kept-left-over");
        let store = UnsentTextsFileStore::new(&layout, hardening);
        assert!(write(&mut begins(&store).0, &typed("before")));
        let aside = root.0.join("aside");
        close(store.path(), &aside);
        assert!(write(&mut begins(&store).0, &typed("since")));
        open(store.path(), &aside);
        let (mut kept, found) = begins(&store);
        assert_eq!(found.len(), 2);
        let beside = store.path().with_file_name("drafts.1.json");
        close(&beside, &aside);
        assert!(!write(&mut kept, &typed("all of it")));
        assert!(!kept.is_to_write(at(4), |_| false) && kept.is_to_write(at(5), |_| false), "after a moment");
        kept.is_due();
        open(&beside, &aside);
        assert!(write(&mut kept, &typed("all of it")));
        assert_eq!(names(&store), ["drafts.json"]);
    }
}
