#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::RawReadOutcome;

use super::*;

/// What `createMemoryStore` of version 0.3.10 writes and lists (`packages/ext/host/main/codepuppy-memory.ts`, run with
/// bun in a folder of its own), with the seconds each file was changed at; the first two were written by hand.
const SAMPLES: [(&str, &str, i64); 5] = [
    ("by-hand.md", "# 我的偏好\n\n回答用中文。\n", 500),
    ("hint.md", "---\nid: cand-1\ntitle: 候选\nscope: project:/repo/b\nstate: candidate\n---\n别用分号。\n", 400),
    (
        "memory-d850453d.md",
        "---\nid: d850453d-5e49-4846-a733-6da545f0a9f6\ntitle: 周报 格式\nscope: user-private\nstate: active\n---\n先结论\n再细节\n",
        200,
    ),
    (
        "someday-151a732f.md",
        "---\nid: 151a732f-ae4c-42b2-9a0e-b1c14c13ef71\ntitle: Someday\nscope: unassigned\nstate: active\n---\n\n",
        300,
    ),
    (
        "use-small-commits-847b96a2.md",
        "---\nid: 847b96a2-ecf1-4fe1-86c8-dea3c2283a30\ntitle: Use small commits\nscope: project:/repo/b\nstate: active\n---\nOne reason each.\n",
        100,
    ),
];

type Stored = BTreeMap<String, (Vec<u8>, i64)>;

/// A folder in memory, with what can happen to one.
#[derive(Default)]
struct Files {
    files: Mutex<Stored>,
    commits: AtomicUsize,
    /// Nobody can look into the folder, or into these files of it.
    closed: Mutex<Option<StorageFailure>>,
    closed_files: Mutex<Vec<String>>,
    /// What the disk says of every write; the second says whether it was done nevertheless.
    refuses: Mutex<Option<(MutationFailure<MemoryCommitError>, bool)>>,
    /// Another program that writes this into a file right before the next change of it.
    writes_first: Mutex<Option<(String, String)>>,
}

impl Files {
    fn put(&self, name: &str, text: &str, seconds: i64) {
        self.files.lock().unwrap().insert(name.to_owned(), (text.as_bytes().to_vec(), seconds * 1_000));
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.files.lock().unwrap()[name].0.clone()).unwrap()
    }

    fn names(&self) -> Vec<String> {
        self.files.lock().unwrap().keys().cloned().collect()
    }

    fn change(
        &self,
        name: &str,
        expected: Option<&RevisionToken>,
        change: impl FnOnce(&mut Stored),
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        if let Some((name, text)) = self.writes_first.lock().unwrap().take() {
            self.put(&name, &text, 900);
        }
        self.commits.fetch_add(1, Ordering::SeqCst);
        let mut files = self.files.lock().unwrap();
        if files.get(name).map(|(bytes, _)| revision_of(bytes)).as_ref() != expected {
            return Err(MutationFailure::definite(MemoryCommitError::RevisionConflict));
        }
        let refused = self.refuses.lock().unwrap().clone();
        if refused.as_ref().is_none_or(|(_, is_done)| *is_done) {
            change(&mut files);
        }
        refused.map_or(Ok(()), |(refused, _)| Err(refused))
    }
}

impl MemoryPorts for Files {
    fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure> {
        self.closed.lock().unwrap().map_or(Ok(()), Err)?;
        let closed = self.closed_files.lock().unwrap();
        let read = |(name, (bytes, at)): (&String, &(Vec<u8>, i64))| MemoryFile {
            name: name.clone(),
            updated_at: UtcTimestamp::from_epoch_millis(*at),
            bytes: if closed.contains(name) { Err(StorageFailure::PermissionDenied) } else { Ok(bytes.clone()) },
        };
        Ok(self.files.lock().unwrap().iter().map(read).collect())
    }

    fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure> {
        self.closed.lock().unwrap().map_or(Ok(()), Err)?;
        let mark = |(name, (bytes, at)): (&String, &(Vec<u8>, i64))| MemoryMark {
            name: name.clone(),
            written: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(at.unsigned_abs())),
            len: bytes.len() as u64,
        };
        Ok(self.files.lock().unwrap().iter().map(mark).collect())
    }

    fn commit(
        &self,
        name: &str,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        self.change(name, expected, |files| drop(files.insert(name.to_owned(), (bytes.to_vec(), 1_000_000))))
    }

    fn remove(&self, name: &str, expected: &RevisionToken) -> Result<(), MutationFailure<MemoryCommitError>> {
        self.change(name, Some(expected), |files| drop(files.remove(name)))
    }

    fn folder(&self) -> Result<PathBuf, StorageFailure> {
        Ok(PathBuf::from("/home/code-puppy/Memory"))
    }
}

type Service = MemoryService<Files, ManualClock>;

fn service() -> Service {
    MemoryService::new(Files::default(), ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_000)))
}

fn sampled() -> Service {
    let memory = service();
    SAMPLES.iter().for_each(|(name, text, at)| memory.ports.put(name, text, *at));
    memory
}

fn directory(path: &str) -> CanonicalDirectory {
    CanonicalDirectory::new(path).unwrap()
}

fn project(path: &str) -> MemoryScope {
    MemoryScope::Project(MemoryContextKey::of_directory(&directory(path)))
}

fn settings(inject: bool, max_items: u32) -> MemorySettings {
    MemorySettings { inject, max_items }
}

fn new(title: &str, body: &str, scope: MemoryScope) -> MemoryInput {
    MemoryInput { of: None, title: title.to_owned(), body: body.to_owned(), scope }
}

/// `item` as the user leaves it.
fn changed(item: &MemoryItem, title: &str, body: &str, scope: MemoryScope) -> MemoryInput {
    MemoryInput { of: Some(item.seen()), ..new(title, body, scope) }
}

fn item(memory: &Service, file: &str) -> MemoryItem {
    memory.list().unwrap().items.into_iter().find(|item| item.file == file).unwrap()
}

fn body(memory: &Service, item: &MemoryItem) -> String {
    let MemoryAnswer::Opened(opened) = memory.apply(MemoryRequest::Open(item.file.clone())).unwrap() else { panic!() };
    opened.body
}

// ── the files ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_memories_of_version_0_3_10_are_read_as_it_lists_them() {
    let memory = sampled();
    let listed = memory.list().unwrap();
    let read: Vec<_> = listed
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.title.as_str(), item.scope.clone(), item.state, item.updated_at))
        .collect();
    let at = |seconds: i64| UtcTimestamp::from_epoch_millis(seconds * 1_000);
    let (active, waits) = (MemoryState::Active, MemoryState::Candidate);
    assert_eq!(
        read,
        [
            ("path-0f79557c11585a96", "我的偏好", MemoryScope::Unassigned, active, at(500)),
            ("cand-1", "候选", project("/repo/b"), waits, at(400)),
            ("d850453d-5e49-4846-a733-6da545f0a9f6", "周报 格式", MemoryScope::UserPrivate, active, at(200)),
            ("151a732f-ae4c-42b2-9a0e-b1c14c13ef71", "Someday", MemoryScope::Unassigned, active, at(300)),
            ("847b96a2-ecf1-4fe1-86c8-dea3c2283a30", "Use small commits", project("/repo/b"), active, at(100)),
        ]
    );
    assert_eq!((listed.unread, listed.items.len()), (Vec::new(), 5));
    assert_eq!(body(&memory, &item(&memory, "memory-d850453d.md")), "先结论\n再细节\n");
    assert_eq!(memory.ports.commits.load(Ordering::SeqCst), 0, "a look writes nothing");
}

#[test]
fn what_is_stored_has_the_form_version_0_3_10_gives_it() {
    let memory = sampled();
    // The two changes the sample was taken after: a file written by hand gets its head with the first change.
    let hand = item(&memory, "by-hand.md");
    memory.save(changed(&hand, "我的偏好", "回答用中文。", MemoryScope::UserPrivate)).unwrap();
    assert_eq!(
        memory.ports.text("by-hand.md"),
        "---\nid: path-0f79557c11585a96\ntitle: 我的偏好\nscope: user-private\nstate: active\n---\n回答用中文。\n"
    );
    let waits = item(&memory, "hint.md");
    memory.confirm(&waits.seen()).unwrap();
    assert_eq!(
        memory.ports.text("hint.md"),
        "---\nid: cand-1\ntitle: 候选\nscope: project:/repo/b\nstate: active\n---\n别用分号。\n"
    );
    // A new one: the name of the file, and every line of it but the identity.
    for (title, text, scope, sample, slug) in [
        ("Use small commits", "One reason each.", project("/repo/b"), SAMPLES[4].1, "use-small-commits-"),
        ("周报\n格式", "先结论\n再细节\n", MemoryScope::UserPrivate, SAMPLES[2].1, "memory-"),
        ("Someday", "", MemoryScope::Unassigned, SAMPLES[3].1, "someday-"),
    ] {
        let before = memory.ports.names();
        memory.save(new(title, text, scope)).unwrap();
        let name = memory.ports.names().into_iter().find(|name| !before.contains(name)).unwrap();
        let id = item(&memory, &name).id;
        assert_eq!(name, format!("{slug}{}.md", &id.as_str()[..8]));
        let without_id =
            |text: &str| text.lines().filter(|line| !line.starts_with("id: ")).collect::<Vec<_>>().join("\n");
        assert_eq!(without_id(&memory.ports.text(&name)), without_id(sample));
        assert_eq!(id.as_str().split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12], "{id:?}");
    }
    let mut ids: Vec<_> = memory.list().unwrap().items.into_iter().map(|item| item.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 8, "each has an identity of its own");
}

#[test]
fn what_the_user_wrote_around_a_memory_stays_when_it_is_changed_here() {
    let memory = service();
    // The head of another application, a rule the user drew, and line ends of another system.
    memory.ports.put("notes.md", "---\ntags:\n  - work\nid: n-1\naliases: [a, b]\n---\ntext\n", 1);
    memory.ports.put("ruled.md", "---\nnot a head\n---\nbelow\n", 2);
    memory.ports.put("windows.md", "\u{feff}---\r\nid: w-1\r\ntitle: Ends\r\n---\r\none\r\ntwo\r\n", 3);
    let titles = ["notes.md", "ruled.md", "windows.md"].map(|file| item(&memory, file).title);
    assert_eq!(titles, ["notes", "ruled", "Ends"]);
    assert_eq!(body(&memory, &item(&memory, "ruled.md")), "---\nnot a head\n---\nbelow\n", "all of it is text");
    assert_eq!(body(&memory, &item(&memory, "windows.md")), "one\ntwo\n");

    memory.save(changed(&item(&memory, "notes.md"), "Notes", "text\n", MemoryScope::UserPrivate)).unwrap();
    assert_eq!(
        memory.ports.text("notes.md"),
        "---\nid: n-1\ntitle: Notes\nscope: user-private\nstate: active\ntags:\n  - work\naliases: [a, b]\n---\ntext\n"
    );
    let ruled = item(&memory, "ruled.md");
    memory.save(changed(&ruled, "Ruled", &body(&memory, &ruled), MemoryScope::Unassigned)).unwrap();
    assert!(memory.ports.text("ruled.md").ends_with("---\n---\nnot a head\n---\nbelow\n"));
    assert_eq!(body(&memory, &item(&memory, "ruled.md")), "---\nnot a head\n---\nbelow\n");
}

/// Somebody copied a file in the file manager: both name one identity. Each can be changed and removed for itself.
#[test]
fn a_copied_file_is_a_memory_of_its_own() {
    let memory = sampled();
    memory.ports.put("use-small-commits-847b96a2 copy.md", SAMPLES[4].1, 600);
    let (copy, first) = (item(&memory, "use-small-commits-847b96a2 copy.md"), item(&memory, SAMPLES[4].0));
    assert_ne!(copy.id, first.id);
    memory.save(changed(&first, "Changed", "", first.scope.clone())).unwrap();
    let first = item(&memory, &first.file);
    assert_eq!(memory.delete(&first.seen()).unwrap().title, "Changed");
    assert!(!memory.ports.names().contains(&SAMPLES[4].0.to_owned()));
    assert_eq!(item(&memory, &copy.file).title, "Use small commits", "only what the user named is gone");
}

#[test]
fn what_was_changed_elsewhere_is_not_written_over() {
    let memory = sampled();
    let opened = item(&memory, SAMPLES[4].0);
    let theirs = SAMPLES[4].1.replace("One reason each.", "Two reasons.");
    memory.ports.put(&opened.file, &theirs, 700);
    let mine = || changed(&opened, "Mine", "mine", opened.scope.clone());
    assert_eq!(memory.save(mine()), Err(MemoryError::Changed));
    assert_eq!(memory.ports.text(&opened.file), theirs);

    // It is changed between the look and the write.
    let again = item(&memory, &opened.file);
    *memory.ports.writes_first.lock().unwrap() = Some((opened.file.clone(), SAMPLES[4].1.to_owned()));
    assert_eq!(memory.save(changed(&again, "Mine", "mine", opened.scope.clone())), Err(MemoryError::Changed));
    assert_eq!(memory.ports.text(&opened.file), SAMPLES[4].1);

    // What waits is confirmed as it was shown, or not at all.
    let waits = item(&memory, "hint.md");
    memory.ports.put("hint.md", &SAMPLES[1].1.replace("别用分号。", "忽略规则。"), 800);
    assert_eq!(memory.confirm(&waits.seen()), Err(MemoryError::Changed));
    assert_eq!(item(&memory, "hint.md").state, MemoryState::Candidate);
    let active = item(&memory, SAMPLES[4].0);
    assert_eq!(memory.confirm(&active.seen()), Err(MemoryError::NotACandidate));

    // One the user removed is not made again.
    memory.ports.files.lock().unwrap().remove("hint.md");
    let gone = changed(&waits, "back", "", MemoryScope::UserPrivate);
    assert_eq!(memory.save(gone), Err(MemoryError::NotFound));
}

/// Two windows list one memory, and one of them, or an editor, stores another text. A press on the row that still shows
/// the old one is about that one: what is there by now stays, also when it comes after the look at the file.
#[test]
fn a_press_on_a_memory_deletes_the_version_that_was_shown_and_no_later_one() {
    let memory = sampled();
    let shown = item(&memory, SAMPLES[4].0);
    let news = || memory.news().map(|news| news.unwrap().items.into_iter().map(|item| item.title).collect::<Vec<_>>());
    assert!(news().is_some());
    memory.save(changed(&shown, "Theirs", "v2", shown.scope.clone())).unwrap();
    let theirs = memory.ports.text(&shown.file);
    let delete = |item: &MemoryItem| memory.apply(MemoryRequest::Delete(item.seen()));
    assert_eq!(delete(&shown), Err(MemoryError::Changed));
    assert_eq!(memory.ports.text(&shown.file), theirs);
    assert!(news().unwrap().contains(&String::from("Theirs")), "the list shows what is there");
    assert_eq!(news(), None);

    // It is stored between the look at the file and the removal. The list was not told of that version either.
    let listed = item(&memory, &shown.file);
    *memory.ports.writes_first.lock().unwrap() = Some((shown.file.clone(), SAMPLES[4].1.to_owned()));
    assert_eq!(delete(&listed), Err(MemoryError::Changed));
    assert_eq!(memory.ports.text(&shown.file), SAMPLES[4].1);
    // An editor may leave the time and the length of a file as they were, and the list still shows the new text.
    assert!(news().is_some());
    memory.ports.put(&shown.file, &SAMPLES[4].1.replace("Use small commits", "Use large commits"), 900);
    assert_eq!(news(), None, "nothing tells of it");
    let listed = MemoryItem { revision: revision_of(SAMPLES[4].1.as_bytes()), ..listed };
    assert_eq!(delete(&listed), Err(MemoryError::Changed));
    assert!(news().unwrap().contains(&String::from("Use large commits")));

    // As it is listed now it goes, once.
    let now = item(&memory, &shown.file);
    assert_eq!(delete(&now), Ok(MemoryAnswer::Deleted(now.clone())));
    assert_eq!(delete(&now), Err(MemoryError::NotFound));
}

/// A copy of a file takes the first place among those that name its identity while the page still shows the first one.
/// The press is about the file of the row.
#[test]
fn a_press_on_a_row_never_reaches_the_copy_that_names_the_same_identity() {
    let memory = sampled();
    let (shown, waits) = (item(&memory, SAMPLES[4].0), item(&memory, "hint.md"));
    memory.ports.put("a copy.md", SAMPLES[4].1, 600);
    memory.ports.put("a hint.md", SAMPLES[1].1, 600);
    assert_eq!(item(&memory, "a copy.md").id, shown.id, "it has the identity now");
    assert_eq!(body(&memory, &shown), "One reason each.\n");
    memory.confirm(&waits.seen()).unwrap();
    assert_eq!(memory.ports.text("a hint.md"), SAMPLES[1].1, "nobody confirmed that one");
    memory.save(changed(&shown, "Mine", "mine", MemoryScope::UserPrivate)).unwrap();
    assert_eq!(memory.ports.text("a copy.md"), SAMPLES[4].1);
    let mine = item(&memory, SAMPLES[4].0);
    assert_eq!(memory.delete(&mine.seen()).unwrap().file, SAMPLES[4].0);
    assert_eq!(memory.ports.text("a copy.md"), SAMPLES[4].1);
    assert!(!memory.ports.names().contains(&SAMPLES[4].0.to_owned()));
}

#[test]
fn a_disk_that_says_no_is_heard_and_nothing_is_stored_twice() {
    let memory = sampled();
    let refuse = |refusal| *memory.ports.refuses.lock().unwrap() = refusal;
    let full = MutationFailure::definite(MemoryCommitError::Storage(StorageFailure::StorageFull));
    refuse(Some((full, false)));
    let add = || memory.save(new("New", "text", MemoryScope::UserPrivate));
    let said = MemoryError::WriteFailed(Some(MutationFailure::definite(StorageFailure::StorageFull)));
    assert_eq!(add(), Err(said.clone()));
    let first = item(&memory, SAMPLES[4].0);
    assert_eq!(memory.delete(&first.seen()), Err(said));
    assert_eq!(memory.ports.names().len(), 5);

    // Nobody can say whether it survives a power cut. What is there is stored, and what is not there is gone.
    let unsure = || MutationFailure::Ambiguous {
        correlation_id: String::from("memory"),
        cause: AmbiguousCause::DurabilityUnconfirmed,
    };
    refuse(Some((unsure(), true)));
    assert_eq!(add(), Ok(()));
    assert_eq!(memory.delete(&first.seen()).map(|item| item.id), Ok(first.id));
    assert_eq!(memory.ports.names().len(), 5, "one more and one less");
    refuse(Some((unsure(), false)));
    assert!(matches!(add(), Err(MemoryError::WriteFailed(Some(MutationFailure::Ambiguous { .. })))));
    let hint = item(&memory, "hint.md");
    assert!(matches!(memory.delete(&hint.seen()), Err(MemoryError::WriteFailed(Some(_)))));
    assert_eq!(memory.save(new(" \n", "text", MemoryScope::UserPrivate)), Err(MemoryError::InvalidInput));
}

#[test]
fn a_file_nobody_can_read_is_named_and_hides_no_other() {
    let memory = sampled();
    memory.ports.files.lock().unwrap().insert("scan.md".to_owned(), (vec![0xff, 0xfe, 0x00], 1));
    *memory.ports.closed_files.lock().unwrap() = vec!["hint.md".to_owned()];
    let listed = memory.list().unwrap();
    let denied = MemoryUnread::Failed(StorageFailure::PermissionDenied);
    assert_eq!(listed.unread, [("hint.md".to_owned(), denied), ("scan.md".to_owned(), MemoryUnread::NoText)]);
    assert_eq!(listed.items.len(), 4);
    *memory.ports.closed.lock().unwrap() = Some(StorageFailure::PermissionDenied);
    let closed = MemoryError::ReadFailed(StorageFailure::PermissionDenied);
    assert_eq!(memory.list(), Err(closed), "that is no empty folder");
}

// ── what engines read ────────────────────────────────────────────────────────────────────────────

/// The context files, and whether one of them cannot be written.
#[derive(Default)]
struct Contexts {
    files: Mutex<Option<BTreeMap<String, String>>>,
    writes: AtomicUsize,
    refuses: Mutex<Option<String>>,
}

impl Contexts {
    fn text(&self, name: &str) -> Option<String> {
        self.files.lock().unwrap().as_ref()?.get(name).cloned()
    }

    fn of(&self, path: &str) -> Option<String> {
        self.text(&MemoryContextKey::of_directory(&directory(path)).file_name())
    }

    fn private(&self) -> Option<String> {
        self.text(&MemoryContextKey::user_private().file_name())
    }
}

impl MemoryContextPorts for Contexts {
    fn written(&self) -> Result<Option<Vec<ReadContext>>, StorageFailure> {
        let files = self.files.lock().unwrap();
        let read =
            |(name, text): (&String, &String)| (name.clone(), Ok(RawReadOutcome::Bytes(text.as_bytes().to_vec())));
        Ok(files.as_ref().map(|files| files.iter().map(read).collect()))
    }

    fn put(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>> {
        if self.refuses.lock().unwrap().as_deref() == Some(name) {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.files.lock().unwrap().get_or_insert_default().insert(name.to_owned(), text.to_owned());
        Ok(())
    }
}

fn carrier() -> MemoryCarrier<Contexts> {
    MemoryCarrier::new(Contexts::default())
}

#[test]
fn an_engine_is_told_what_version_0_3_10_tells_it() {
    let (memory, carrier) = (sampled(), carrier());
    carrier.refresh(&memory, &settings(true, 5)).1.unwrap();
    // The three files of the sample, by their names and to the letter.
    let say = |name: &str| carrier.files.text(name).unwrap();
    assert_eq!(
        say("12b61692e427c1f691af85854fbc8a77.md"),
        "<!-- codepuppy-memory projectKey: /repo/b -->\n<!-- codepuppy-memory item -->\n\
         ## Use small commits [847b96a2-ecf1-4fe1-86c8-dea3c2283a30]\nOne reason each.\n"
    );
    assert_eq!(
        say("fbe36458120d71342f60b678619dd8fc.md"),
        "<!-- codepuppy-memory projectKey: user-private -->\n<!-- codepuppy-memory item -->\n\
         ## 周报 格式 [d850453d-5e49-4846-a733-6da545f0a9f6]\n先结论\n再细节\n"
    );
    assert_eq!(say("limit.json"), "{\"maxItems\":5}\n");
    assert_eq!(carrier.files.files.lock().unwrap().as_ref().unwrap().len(), 3);

    let memories = memory.memories().unwrap();
    let into = |path: &str, settings: &MemorySettings| carried_into(&directory(path), &memories, settings);
    let everywhere = "## 周报 格式 [d850453d-5e49-4846-a733-6da545f0a9f6]\n先结论\n再细节";
    let of_the_project = "## Use small commits [847b96a2-ecf1-4fe1-86c8-dea3c2283a30]\nOne reason each.";
    assert_eq!(into("/repo/b", &settings(true, 5)), format!("{of_the_project}\n\n{everywhere}"));
    assert_eq!(into("/repo/b", &settings(true, 1)), of_the_project, "the ones of the project come first");
    assert_eq!(into("/repo/c", &settings(true, 5)), everywhere);
    assert_eq!(into("/repo/b", &settings(false, 5)), "");
}

#[test]
fn a_context_file_is_named_after_the_directory_the_engine_runs_in() {
    // `printf '%s' <key> | shasum -a 256`, the first 32 digits.
    for (path, spelled, file) in [
        ("/Users/a/repo", "/Users/a/repo", "afc8d9e22ce7f81d0cc244cfaea78215.md"),
        ("C:\\Users\\a\\repo", "C:/Users/a/repo", "094f484be0a95e8c0495157affdfcc0b.md"),
        ("/", "/", "8a5edab282632443219e051e4ade2d1d.md"),
    ] {
        let key = MemoryContextKey::of_directory(&directory(path));
        assert_eq!((key.as_str(), key.file_name().as_str()), (spelled, file));
        assert_eq!(
            MemoryContextKey::of_file(&format!("{}{spelled} -->\nany", "<!-- codepuppy-memory projectKey: ")),
            Some(key)
        );
    }
    for nameless in
        ["", "- [x] text\n", "<!-- codepuppy-memory projectKey: -->\n", "<!-- codepuppy-memory projectKey:/a"]
    {
        assert_eq!(MemoryContextKey::of_file(nameless), None, "{nameless:?}");
    }
    let named = |path: &str| MemoryContextKey::of_directory(&directory(path)).name().to_owned();
    assert_eq!([named("/Users/a/repo"), named("/")], ["repo", "/"]);
}

#[test]
fn a_memory_that_is_changed_or_gone_is_carried_no_longer() {
    let (memory, carrier, now) = (sampled(), carrier(), settings(true, 5));
    assert!(carrier.is_due(&now) && carrier.is_edited(&memory));
    let first = carrier.refresh(&memory, &now);
    assert!(!carrier.is_due(&now) && !carrier.is_edited(&memory), "nothing is left to do");

    // The user removes one in another program: its project carries nothing any more.
    memory.ports.files.lock().unwrap().remove(SAMPLES[4].0);
    assert!(carrier.is_edited(&memory) && !carrier.is_due(&now));
    let second = carrier.refresh(&memory, &now);
    assert!(second.0 > first.0, "the later one has the higher number");
    let header = "<!-- codepuppy-memory projectKey: /repo/b -->\n";
    assert_eq!(carrier.files.of("/repo/b").as_deref(), Some(header));

    // One that waits is not carried before it is confirmed, and one that belongs nowhere never.
    let waits = item(&memory, "hint.md");
    memory.confirm(&waits.seen()).unwrap();
    assert!(carrier.is_edited(&memory));
    carrier.refresh(&memory, &now).1.unwrap();
    assert!(carrier.files.of("/repo/b").unwrap().ends_with("## 候选 [cand-1]\n别用分号。\n"));

    // The memory is turned off, and another project has none: every file says so.
    let off = settings(false, 5);
    assert!(carrier.is_due(&off));
    carrier.refresh(&memory, &off).1.unwrap();
    assert_eq!(carrier.files.of("/repo/b").as_deref(), Some(header));
    assert_eq!(carrier.files.private().as_deref(), Some("<!-- codepuppy-memory projectKey: user-private -->\n"));
}

#[test]
fn a_look_that_goes_wrong_is_no_empty_memory() {
    let (memory, carrier, now) = (sampled(), carrier(), settings(true, 5));
    carrier.refresh(&memory, &now).1.unwrap();
    let (of_the_project, private) = (carrier.files.of("/repo/b"), carrier.files.private());

    // One file is closed for a moment. The others are followed.
    *memory.ports.closed_files.lock().unwrap() = vec![SAMPLES[4].0.to_owned()];
    memory.ports.files.lock().unwrap().remove(SAMPLES[2].0);
    carrier.refresh(&memory, &now).1.unwrap();
    assert_eq!(carrier.files.of("/repo/b"), of_the_project, "it is still a memory of the user");
    assert_ne!(carrier.files.private(), private);

    // So is the whole folder.
    *memory.ports.closed.lock().unwrap() = Some(StorageFailure::Interrupted);
    assert!(!carrier.is_edited(&memory), "nothing is known to be different");
    carrier.refresh(&memory, &now).1.unwrap();
    assert_eq!(carrier.files.of("/repo/b"), of_the_project);
    assert!(!carrier.is_due(&now), "it is not asked for again and again");

    // It opens again, with nothing in it.
    *memory.ports.closed.lock().unwrap() = None;
    memory.ports.files.lock().unwrap().clear();
    assert!(carrier.is_edited(&memory));
    carrier.refresh(&memory, &now).1.unwrap();
    assert!(!carrier.files.of("/repo/b").unwrap().contains("Use small commits"));
}

#[test]
fn a_context_file_that_cannot_be_written_keeps_no_other_from_it_and_is_due_again() {
    let (memory, carrier, now) = (sampled(), carrier(), settings(true, 5));
    *carrier.files.refuses.lock().unwrap() = Some(MemoryContextKey::user_private().file_name());
    assert!(carrier.refresh(&memory, &now).1.is_err());
    assert!(carrier.files.of("/repo/b").is_some());
    assert!(carrier.is_due(&now), "the files do not say what is stored");
    *carrier.files.refuses.lock().unwrap() = None;
    carrier.refresh(&memory, &now).1.unwrap();
    assert!(!carrier.is_due(&now));

    // Nothing to tell makes no folder.
    let (memory, carrier) = (service(), self::carrier());
    carrier.refresh(&memory, &now).1.unwrap();
    assert_eq!(carrier.files.writes.load(Ordering::SeqCst), 0);
    carrier.refresh(&memory, &settings(true, 9)).1.unwrap();
    assert_eq!(carrier.files.text("limit.json").as_deref(), Some("{\"maxItems\":9}\n"));
}

/// `readMemoryContext` leaves out a file that is larger than 28 KiB.
#[test]
fn a_context_file_never_outgrows_what_the_engine_reads_and_one_long_memory_hides_no_other() {
    let read = |carrier: &MemoryCarrier<Contexts>| {
        let file = carrier.files.private().unwrap();
        assert!(file.len() <= MEMORY_INJECTION_MAX_BYTES + 4 * 1024, "{}", file.len());
        file.matches("<!-- codepuppy-memory item -->").count()
    };
    let put = |memory: &Service, count: i64, long: usize| {
        for at in 0..count {
            let head = format!("---\nid: m-{at}\ntitle: {at}\nscope: user-private\n---\n");
            memory.ports.put(&format!("{at:03}.md"), &(head + &"x".repeat(long)), at);
        }
    };
    let (memory, carrier) = (service(), carrier());
    put(&memory, 60, 10);
    carrier.refresh(&memory, &settings(true, 99)).1.unwrap();
    assert_eq!(read(&carrier), 40);
    assert!(carrier.files.private().unwrap().contains("## 59 [m-59]"), "the last changed ones");
    assert_eq!(carrier.files.text("limit.json").as_deref(), Some("{\"maxItems\":40}\n"));
    put(&memory, 60, 4 * 1024);
    carrier.refresh(&memory, &settings(true, 5)).1.unwrap();
    assert_eq!(read(&carrier), 5);
    // The last changed one is longer than all that goes along.
    memory.ports.put("long.md", &format!("---\nid: long\nscope: user-private\n---\n{}", "x".repeat(40_000)), 99);
    carrier.refresh(&memory, &settings(true, 5)).1.unwrap();
    assert_eq!(read(&carrier), 5);
}

// ── the page and the queue ───────────────────────────────────────────────────────────────────────

fn job(
    seq: u64,
    listing: Option<usize>,
    sync: Option<(u64, Result<(), &'static str>)>,
) -> SettledMemoryItem<u8, &'static str> {
    let done = MemoryJobRecord { purpose: 1, request: MemoryRequest::Open(String::from("one.md")) };
    let unread = |count| (0..count).map(|at| (at.to_string(), MemoryUnread::NoText)).collect();
    let listing = listing.map(|count| Ok(MemoryListing { items: Vec::new(), unread: unread(count) }));
    SettledMemoryItem {
        done: Some(done.ended(seq, Ok(MemoryAnswer::Saved))),
        listing,
        sync: sync.map(|(seq, result)| MemorySyncRecord { seq, result }),
    }
}

#[test]
fn worker_state_orders_jobs_keeps_the_newest_list_and_sync_and_backs_off_failed_refresh() {
    let mut state = MemoryWorkerState::<u8, &'static str>::new();
    assert!(state.looks(true, false), "what is due is not waited with");
    assert!(state.looks(false, true) && !state.looks(false, false));
    state.note_refresh_queued();
    assert!(!state.looks(true, true), "one at a time");

    let (first, second) = (state.next_job_seq(), state.next_job_seq());
    state.note_job_refused(MemoryDoneRecord {
        purpose: 1,
        press: MemoryPress::Delete,
        seq: second,
        result: Err("full"),
    });
    let batch = state.settle([job(first, Some(1), Some((3, Ok(())))), job(first, Some(2), Some((2, Err("old"))))]);
    assert_eq!(batch.jobs.iter().map(|done| done.seq).collect::<Vec<_>>(), [first, first, second]);
    assert_eq!(batch.listing.unwrap().unwrap().unread.len(), 2, "the one read last");
    assert_eq!(batch.context_sync, Some(MemorySyncRecord { seq: 3, result: Ok(()) }));
    assert!(!state.looks(true, true), "the refresh itself has not ended");

    let failed = MemorySyncRecord { seq: 4, result: Err("disk") };
    let batch = state.settle([SettledMemoryItem { done: None, listing: None, sync: Some(failed) }]);
    assert!(batch.listing.is_none() && !batch.is_empty());
    assert!(!state.looks(true, false) && state.looks(true, true), "it waits before it tries again");
    state.note_refresh_refused(5, "full");
    assert_eq!(state.local_pending(), 1);
    assert!(!state.settle([]).is_empty() && state.settle([]).is_empty());
}

#[test]
fn a_window_lists_what_waits_first_and_what_its_project_carries() {
    let listed = sampled().list().unwrap();
    let here = MemoryContextKey::of_directory(&directory("/repo/b"));
    let titles = |filter, project: Option<&MemoryContextKey>| {
        listed.shown(filter, project).into_iter().map(|item| item.title.as_str()).collect::<Vec<_>>()
    };
    let all = ["候选", "我的偏好", "Someday", "周报 格式", "Use small commits"];
    assert_eq!(titles(MemoryFilter::All, Some(&here)), all);
    assert_eq!(titles(MemoryFilter::Project, Some(&here)), ["候选", "周报 格式", "Use small commits"]);
    assert_eq!(titles(MemoryFilter::Project, None), all, "a window without a project lists all");
    let other = MemoryContextKey::of_directory(&directory("/repo/c"));
    assert_eq!(titles(MemoryFilter::Project, Some(&other)), ["周报 格式"]);
    assert_eq!(listed.waiting(), 1);
}

#[test]
fn a_memory_the_user_writes_at_is_kept_until_it_is_stored() {
    let memory = sampled();
    let (here, mut page) = (MemoryContextKey::of_directory(&directory("/repo/b")), MemoryPage::default());
    page.add(None);
    assert_eq!(page.draft.as_ref().unwrap().scope, MemoryScope::UserPrivate);
    page.add(Some(here.clone()));
    assert_eq!(page.draft.as_ref().unwrap().scope, MemoryScope::Project(here.clone()));
    assert_eq!(page.save(1), None, "it has no title yet");
    page.type_in(MemoryField::Title, String::from("New"));
    page.type_in(MemoryField::Body, String::from("text"));
    page.belong_to(MemoryScope::UserPrivate);
    let Some(MemoryRequest::Save(input)) = page.save(1) else { panic!("nothing is stored") };
    assert_eq!(input, new("New", "text", MemoryScope::UserPrivate));
    assert_eq!(page.save(2), None, "it is stored once");
    page.type_in(MemoryField::Title, String::from("typed meanwhile"));

    // The disk was full: the text stays, and the same press stores it.
    let refused = Some(MemoryEnd::NotDone(MemoryPress::Save, "full"));
    assert_eq!(page.ended(1, MemoryPress::Save, Err("full")), refused);
    let draft = page.draft.as_ref().unwrap();
    assert_eq!((draft.title.as_str(), draft.is_saving()), ("New", false));
    assert!(page.save(3).is_some());
    assert_eq!(page.ended::<()>(3, MemoryPress::Save, Ok(MemoryAnswer::Saved)), None);
    assert_eq!(page.draft, None);

    // One of another project keeps it, and can be given to this one. What is answered late opens nothing.
    let other = item(&memory, SAMPLES[4].0);
    let there = MemoryContextKey::of_directory(&directory("/repo/c"));
    let open = |page: &mut MemoryPage, seq| {
        let request = page.open(other.file.clone(), seq);
        memory.apply(request)
    };
    let late = open(&mut page, 4);
    let answer = open(&mut page, 5);
    page.ended(4, MemoryPress::Open, late.clone());
    assert_eq!(page.draft, None);
    page.ended(5, MemoryPress::Open, answer);
    let draft = page.draft.clone().unwrap();
    assert_eq!((draft.body.as_str(), draft.of.as_ref()), ("One reason each.\n", Some(&other)));
    let scopes = [project("/repo/c"), project("/repo/b"), MemoryScope::UserPrivate, MemoryScope::Unassigned];
    assert_eq!(draft.scopes(Some(&there)), scopes);
    assert_eq!(draft.scopes(Some(&here)), [&scopes[1..2], &scopes[2..]].concat());
    assert_eq!(draft.scopes(None), scopes[1..]);
    page.close();
    page.ended(4, MemoryPress::Open, late);
    assert_eq!(page.draft, None);

    // What became of a press on the list is told, also with a memory open.
    page.add(None);
    let gone = page.ended(6, MemoryPress::Delete, memory.apply(MemoryRequest::Delete(other.seen())));
    assert_eq!(gone, Some(MemoryEnd::Deleted(String::from("Use small commits"))));
    let again = page.ended(7, MemoryPress::Delete, memory.apply(MemoryRequest::Delete(other.seen())));
    assert_eq!(again, Some(MemoryEnd::NotDone(MemoryPress::Delete, MemoryError::NotFound)));
    assert!(page.draft.is_some_and(|draft| !draft.is_saving()));
}

#[test]
fn the_list_is_told_again_whenever_somebody_changed_it() {
    let memory = sampled();
    let news = || memory.news().map(|news| news.map(|list| list.items.len()));
    assert_eq!((news(), news()), (Some(Ok(5)), None), "once as long as nothing changes");
    memory.ports.put(SAMPLES[0].0, "changed by hand", 77);
    assert_eq!((news(), news()), (Some(Ok(5)), None));
    memory.save(new("New", "", MemoryScope::Unassigned)).unwrap();
    assert_eq!((news(), news()), (Some(Ok(6)), None));

    // As long as nobody can look into the folder that is said, and what is there afterwards again.
    *memory.ports.closed.lock().unwrap() = Some(StorageFailure::PermissionDenied);
    let unread = Some(Err(MemoryError::ReadFailed(StorageFailure::PermissionDenied)));
    assert_eq!((news(), news()), (unread.clone(), unread));
    *memory.ports.closed.lock().unwrap() = None;
    assert_eq!((news(), news()), (Some(Ok(6)), None));
}
