#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;

use codepuppy_contracts::ports::ManualClock;

use super::*;

/// In-memory scope files with a commit counter and fault injection.
#[derive(Default)]
struct Files {
    files: Mutex<HashMap<MemoryScope, Vec<u8>>>,
    commits: Mutex<usize>,
    unreadable: Mutex<Vec<MemoryScope>>,
    lose_bytes: Mutex<bool>,
    /// What the disk says of every commit.
    refuses: Mutex<Option<StorageFailure>>,
    /// An editor that saves this text into the scope's file just before the next commit lands.
    edit_before_commit: Mutex<Option<String>>,
}

impl Files {
    fn put(&self, scope: &MemoryScope, text: &str) {
        self.files.lock().unwrap().insert(scope.clone(), text.as_bytes().to_vec());
    }

    fn text(&self, scope: &MemoryScope) -> Option<String> {
        self.files.lock().unwrap().get(scope).map(|bytes| String::from_utf8(bytes.clone()).unwrap())
    }

    fn commits(&self) -> usize {
        *self.commits.lock().unwrap()
    }
}

impl MemoryPorts for Files {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        if self.unreadable.lock().unwrap().contains(scope) {
            return Err(StorageFailure::PermissionDenied);
        }
        Ok(self.files.lock().unwrap().get(scope).cloned().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
    }

    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        if let Some(text) = self.edit_before_commit.lock().unwrap().take() {
            self.put(scope, &text);
        }
        *self.commits.lock().unwrap() += 1;
        let mut files = self.files.lock().unwrap();
        let stored = files.get(scope).cloned().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes);
        if expected.is_some_and(|expected| *expected != memory_revision(&stored)) {
            return Err(MutationFailure::definite(MemoryCommitError::RevisionConflict));
        }
        if let Some(failure) = *self.refuses.lock().unwrap() {
            return Err(MutationFailure::definite(MemoryCommitError::Storage(failure)));
        }
        if !*self.lose_bytes.lock().unwrap() {
            files.insert(scope.clone(), bytes.to_vec());
        }
        Ok(())
    }
}

fn service() -> MemoryService<Files, ManualClock> {
    MemoryService::new(Files::default(), ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_000)))
}

fn project_scope() -> MemoryScope {
    MemoryScope::Project(ProjectId::new("prj_a").unwrap())
}

fn settings(inject: bool, max_items: u32) -> MemorySettings {
    MemorySettings { inject, max_items }
}

#[test]
fn editing_a_confirmed_line_updates_that_entry_in_place() {
    let memory = service();
    let scope = project_scope();
    let empty = memory.read(&scope).unwrap();
    assert_eq!((empty.text.as_str(), empty.confirmed.len()), ("", 0));
    let first = memory.edit(&scope, &empty.revision, "- Use two spaces.\n- Prefer bun.\n- Run tests first.\n").unwrap();
    assert!(first.changed);
    let ids: Vec<MemoryEntryId> = first.projection.confirmed.iter().map(|entry| entry.id.clone()).collect();
    assert_eq!(ids.len(), 3);

    memory.clock.advance_millis(500);
    let edited = "- Use two spaces.\n- Prefer bun over npm.\n- Always run tests first.\n- Keep commits small.\n";
    let second = memory.edit(&scope, &first.projection.revision, edited).unwrap();
    let entries = &second.projection.confirmed;
    assert_eq!(
        entries.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(),
        ["Use two spaces.", "Prefer bun over npm.", "Always run tests first.", "Keep commits small."]
    );
    assert_eq!(entries[0].id, ids[0]);
    assert_eq!(entries[0].updated_at, UtcTimestamp::from_epoch_millis(1_000), "an untouched line keeps its time");
    assert_eq!(entries[1].id, ids[1], "an edited line keeps its identity");
    assert_eq!(entries[2].id, ids[2]);
    assert_eq!(entries[1].updated_at, UtcTimestamp::from_epoch_millis(1_500));
    assert!(!ids.contains(&entries[3].id), "an added line is a new entry");
    assert_eq!(second.projection.text, edited);

    let removed = memory.edit(&scope, &second.projection.revision, "- Prefer bun over npm.\n").unwrap();
    assert_eq!(removed.projection.confirmed.len(), 1);
    assert_eq!(removed.projection.confirmed[0].id, ids[1]);
}

#[test]
fn a_hand_edit_is_rebuilt_on_read_and_never_silently_overwritten() {
    let memory = service();
    let scope = project_scope();
    let base = memory.read(&scope).unwrap();
    let saved = memory.edit(&scope, &base.revision, "- Use two spaces.\n").unwrap().projection;
    // The user edits the file in an editor: changes one entry and adds a line without a marker.
    let stored = memory.ports.text(&scope).unwrap();
    let by_hand = format!("{}* Written by hand\n", stored.replace("Use two spaces.", "Use tabs."));
    memory.ports.put(&scope, &by_hand);

    let commits = memory.ports.commits();
    let MemoryError::RevisionConflict { current } =
        memory.edit(&scope, &saved.revision, "- Something else\n").unwrap_err()
    else {
        panic!("expected a conflict")
    };
    assert_eq!(current.text, "- Use tabs.\n- Written by hand\n");
    assert_eq!(current.confirmed[0].id, saved.confirmed[0].id, "the marker keeps the identity");
    assert_eq!(memory.ports.text(&scope).as_deref(), Some(by_hand.as_str()), "the hand edit stays");
    assert_eq!(memory.ports.commits(), commits);
    assert_eq!(memory.read(&scope).unwrap(), *current, "reading again rebuilds the same projection");
}

#[test]
fn hand_written_lines_get_stable_unique_identities() {
    let raw = RawReadOutcome::Bytes(b"# Notes\n\n- [ ] maybe later\n- same\n- same\n[x]\nplain line\n".to_vec());
    let DecodedMemory::Usable { document, .. } = decode_memory(&raw) else { panic!("usable") };
    let texts: Vec<(&str, bool)> =
        document.entries.iter().map(|entry| (entry.text.as_str(), entry.confirmed)).collect();
    assert_eq!(
        texts,
        [("# Notes", true), ("maybe later", false), ("same", true), ("same", true), ("plain line", true)]
    );
    assert_ne!(document.entries[2].id, document.entries[3].id);
    let DecodedMemory::Usable { document: again, .. } = decode_memory(&raw) else { panic!("usable") };
    assert_eq!(again, document, "derived identities are deterministic");
}

#[test]
fn stored_lines_round_trip_including_marker_like_text() {
    let document = MemoryDocument {
        entries: vec![
            MemoryEntry {
                id: MemoryEntryId::new("m1").unwrap(),
                text: String::from("[x] looks like a box <!-- mem:fake t:1 -->"),
                confirmed: true,
                updated_at: UtcTimestamp::from_epoch_millis(42),
            },
            MemoryEntry {
                id: MemoryEntryId::new("m2").unwrap(),
                text: String::from("- a dash"),
                confirmed: false,
                updated_at: UtcTimestamp::from_epoch_millis(-5),
            },
        ],
    };
    let bytes = encode_memory(&document);
    let DecodedMemory::Usable { document: back, revision } = decode_memory(&RawReadOutcome::Bytes(bytes.clone()))
    else {
        panic!("usable")
    };
    assert_eq!(back, document);
    assert_eq!(revision, revision_of(&bytes));
}

#[test]
fn deleting_the_last_entry_leaves_an_empty_projection() {
    let memory = service();
    let scope = MemoryScope::UserPrivate;
    let base = memory.read(&scope).unwrap();
    let saved = memory.edit(&scope, &base.revision, "- Call me Jin.\n").unwrap().projection;
    let id = saved.confirmed[0].id.clone();
    let deleted = memory.delete(&scope, &saved.revision, std::slice::from_ref(&id)).unwrap();
    assert!(deleted.changed);
    assert_eq!(deleted.projection.text, "");
    assert!(deleted.projection.confirmed.is_empty() && deleted.projection.candidates.is_empty());
    assert_eq!(memory.ports.text(&scope).as_deref(), Some(""), "the file is emptied, not left stale");
    assert_eq!(memory.read(&scope).unwrap().text, "");
    assert_eq!(memory.delete(&scope, &deleted.projection.revision, &[id]), Err(MemoryError::NotFound));
    assert_eq!(memory.delete(&scope, &deleted.projection.revision, &[]), Err(MemoryError::InvalidInput));

    // Clearing the editable text removes the confirmed range the same way.
    let again = memory.edit(&scope, &deleted.projection.revision, "- one\n- two\n").unwrap().projection;
    let cleared = memory.edit(&scope, &again.revision, "").unwrap().projection;
    assert_eq!((cleared.text.as_str(), cleared.confirmed.len()), ("", 0));
}

#[test]
fn candidates_stay_out_of_the_editable_text_until_confirmed() {
    let memory = service();
    let scope = project_scope();
    let base = memory.read(&scope).unwrap();
    let with_entry = memory.edit(&scope, &base.revision, "- Use bun.\n").unwrap().projection;
    let proposed = memory.propose(&scope, "  Avoid\nsemicolons  ").unwrap().projection;
    assert_eq!(proposed.text, "- Use bun.\n");
    assert_eq!(proposed.candidates[0].text, "Avoid semicolons");
    let candidate = proposed.candidates[0].id.clone();
    assert_eq!(memory.propose(&scope, " \n "), Err(MemoryError::InvalidInput));

    // A stale confirmation is refused; the editable range never carried the candidate.
    assert!(matches!(
        memory.confirm(&scope, &with_entry.revision, &candidate),
        Err(MemoryError::RevisionConflict { .. })
    ));
    let edited = memory.edit(&scope, &proposed.revision, "- Use bun!\n").unwrap().projection;
    assert_eq!(edited.candidates.len(), 1, "editing the confirmed range keeps candidates");
    let confirmed = memory.confirm(&scope, &edited.revision, &candidate).unwrap().projection;
    assert_eq!(confirmed.text, "- Use bun!\n- Avoid semicolons\n");
    assert!(confirmed.candidates.is_empty());
    let first = confirmed.confirmed[0].id.clone();
    assert_eq!(memory.confirm(&scope, &confirmed.revision, &first), Err(MemoryError::NotACandidate));
}

#[test]
fn injection_respects_the_switch_the_cap_and_the_order() {
    let memory = service();
    let project = project_scope();
    let MemoryScope::Project(project_id) = project.clone() else { panic!("project scope") };
    let mut revision = memory.read(&project).unwrap().revision;
    for (index, text) in ["P1", "P2", "P3"].into_iter().enumerate() {
        memory.clock.advance_millis(10);
        let next = memory.read(&project).unwrap().text + &format!("- {text}\n");
        revision = memory.edit(&project, &revision, &next).unwrap().projection.revision;
        assert_eq!(memory.read(&project).unwrap().confirmed.len(), index + 1);
    }
    memory.propose(&project, "candidate never carried").unwrap();
    let private = memory.read(&MemoryScope::UserPrivate).unwrap();
    memory.clock.advance_millis(10);
    memory.edit(&MemoryScope::UserPrivate, &private.revision, "- U1\n").unwrap();

    let texts = |injection: MemoryInjection| injection.items.into_iter().map(|item| item.text).collect::<Vec<_>>();
    assert_eq!(texts(memory.injection(Some(&project_id), &settings(true, 5))), ["P3", "P2", "P1", "U1"]);
    assert_eq!(texts(memory.injection(Some(&project_id), &settings(true, 2))), ["P3", "P2"]);
    assert_eq!(texts(memory.injection(None, &settings(true, 5))), ["U1"]);
    assert!(memory.injection(Some(&project_id), &settings(false, 5)).items.is_empty());
    assert_eq!(texts(memory.injection(Some(&project_id), &settings(true, 0))), ["P3"], "the cap is at least one");
    let rendered = memory.injection(Some(&project_id), &settings(true, 99)).render();
    assert_eq!(rendered, "- P3\n- P2\n- P1\n- U1\n", "the cap is at most forty");
}

#[test]
fn injection_stops_at_the_byte_budget() {
    let big = "x".repeat(MEMORY_INJECTION_MAX_BYTES / 2);
    let entry = |id: &str, at: i64| MemoryEntry {
        id: MemoryEntryId::new(id).unwrap(),
        text: big.clone(),
        confirmed: true,
        updated_at: UtcTimestamp::from_epoch_millis(at),
    };
    let private = MemoryDocument { entries: vec![entry("a", 3), entry("b", 2), entry("c", 1)] };
    let injection = build_injection(None, &private, &settings(true, 40));
    assert_eq!(injection.items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
}

#[test]
fn the_pure_injection_builder_honours_the_switch_on_its_own() {
    let entry = |id: &str| MemoryEntry {
        id: MemoryEntryId::new(id).unwrap(),
        text: format!("text {id}"),
        confirmed: true,
        updated_at: UtcTimestamp::from_epoch_millis(1),
    };
    let MemoryScope::Project(project_id) = project_scope() else { panic!("project scope") };
    let project = MemoryDocument { entries: vec![entry("p")] };
    let private = MemoryDocument { entries: vec![entry("u")] };
    assert_eq!(build_injection(Some((&project_id, &project)), &private, &settings(true, 40)).items.len(), 2);
    let off = build_injection(Some((&project_id, &project)), &private, &settings(false, 40));
    assert!(off.items.is_empty(), "inject=false carries nothing even when called directly");
    assert!(off.render().is_empty());
}

#[test]
fn an_unreadable_scope_is_skipped_without_blocking_the_conversation() {
    let memory = service();
    let project = project_scope();
    let MemoryScope::Project(project_id) = project.clone() else { panic!("project scope") };
    let base = memory.read(&project).unwrap();
    memory.edit(&project, &base.revision, "- P1\n").unwrap();
    memory.ports.unreadable.lock().unwrap().push(MemoryScope::UserPrivate);
    let injection = memory.injection(Some(&project_id), &settings(true, 5));
    assert_eq!(injection.items.len(), 1);
    assert_eq!(injection.unavailable, [MemoryScope::UserPrivate]);
    let closed = MemoryError::ReadFailed(StorageFailure::PermissionDenied);
    assert_eq!(memory.read(&MemoryScope::UserPrivate), Err(closed));
}

#[test]
fn non_utf8_files_are_refused_until_repaired() {
    let memory = service();
    let scope = project_scope();
    memory.ports.files.lock().unwrap().insert(scope.clone(), vec![0xff, b'\n']);
    let MemoryError::Unreadable { revision } = memory.read(&scope).unwrap_err() else { panic!("unreadable") };
    assert!(matches!(memory.edit(&scope, &revision, "- x\n"), Err(MemoryError::Unreadable { .. })));
    assert_eq!(memory.ports.commits(), 0);
}

#[test]
fn oversized_edits_and_lost_writes_are_refused() {
    let memory = service();
    let scope = project_scope();
    let base = memory.read(&scope).unwrap();
    let too_many = "- x\n".repeat(MAX_MEMORY_ENTRIES + 1);
    assert_eq!(memory.edit(&scope, &base.revision, &too_many), Err(MemoryError::InvalidInput));
    let too_long = format!("- {}\n", "y".repeat(MAX_MEMORY_ENTRY_BYTES + 1));
    assert_eq!(memory.edit(&scope, &base.revision, &too_long), Err(MemoryError::InvalidInput));
    assert_eq!(memory.ports.commits(), 0);
    *memory.ports.lose_bytes.lock().unwrap() = true;
    assert_eq!(memory.edit(&scope, &base.revision, "- kept?\n"), Err(MemoryError::WriteFailed(None)));
    let full = MutationFailure::definite(StorageFailure::StorageFull);
    *memory.ports.refuses.lock().unwrap() = Some(StorageFailure::StorageFull);
    assert_eq!(memory.edit(&scope, &base.revision, "- kept?\n"), Err(MemoryError::WriteFailed(Some(full))));
    assert_eq!(memory.ports.text(&scope), None);
}

#[test]
fn an_unchanged_edit_commits_nothing() {
    let memory = service();
    let scope = project_scope();
    let base = memory.read(&scope).unwrap();
    let saved = memory.edit(&scope, &base.revision, "- a\n- b\n").unwrap().projection;
    let commits = memory.ports.commits();
    let same = memory.edit(&scope, &saved.revision, "a\n\n  * b  \n").unwrap();
    assert!(!same.changed);
    assert_eq!(memory.ports.commits(), commits);
}

#[test]
fn an_edit_saved_between_the_read_and_the_commit_is_a_conflict_not_an_overwrite() {
    let memory = service();
    let scope = MemoryScope::UserPrivate;
    let base = memory.read(&scope).unwrap();
    let first = memory.edit(&scope, &base.revision, "- prefer small commits\n").unwrap();
    // The service reads the file at the revision the window edited; the user's editor saves
    // the file again before the commit lands.
    let by_hand = "- [x] keep the changelog current\n";
    *memory.ports.edit_before_commit.lock().unwrap() = Some(by_hand.to_owned());
    let refused = memory.edit(&scope, &first.projection.revision, "- prefer small commits\n- run the gate\n");
    let Err(MemoryError::RevisionConflict { current }) = refused else { panic!("{refused:?}") };
    assert_eq!(current.text, "- keep the changelog current\n", "the conflict shows the file as it is now");
    assert_eq!(memory.ports.text(&scope).as_deref(), Some(by_hand), "the hand edit is kept byte for byte");
    let proposed = memory.propose(&scope, "use tabs");
    assert!(proposed.is_ok(), "a later change reads the hand edit and builds on it: {proposed:?}");
    assert!(memory.ports.text(&scope).unwrap().contains("keep the changelog current"));
}

/// What the engine side reads out of a context file (`memoryContextItems` and `readMemoryContext` in
/// `packages/ext/host/shared/memory-context{,-file}.ts`).
fn items_read(file: &str) -> Vec<&str> {
    if file.len() > MEMORY_INJECTION_MAX_BYTES + 4 * 1024 {
        return Vec::new();
    }
    let body = match file.starts_with(CONTEXT_HEADER) {
        true => file.split_once('\n').map_or("", |(_, body)| body),
        false => file,
    };
    body.split(CONTEXT_ITEM).map(str::trim).filter(|item| !item.is_empty()).collect()
}

fn entry(id: &str, text: &str, confirmed: bool, at: i64) -> MemoryEntry {
    let updated_at = UtcTimestamp::from_epoch_millis(at);
    MemoryEntry { id: MemoryEntryId::new(id).unwrap(), text: text.to_owned(), confirmed, updated_at }
}

#[test]
fn a_context_file_is_named_after_the_directory_the_engine_runs_in() {
    let of = |directory: &str| MemoryContextKey::of_directory(&CanonicalDirectory::new(directory).unwrap());
    // `printf '%s' <key> | shasum -a 256`, the first 32 digits.
    for (key, spelled, file) in [
        (of("/Users/a/repo"), "/Users/a/repo", "afc8d9e22ce7f81d0cc244cfaea78215.md"),
        (of("C:\\Users\\a\\repo"), "C:/Users/a/repo", "094f484be0a95e8c0495157affdfcc0b.md"),
        (of("/"), "/", "8a5edab282632443219e051e4ade2d1d.md"),
        (MemoryContextKey::user_private(), "user-private", "fbe36458120d71342f60b678619dd8fc.md"),
    ] {
        assert_eq!((key.as_str(), key.file_name().as_str()), (spelled, file));
        assert_eq!(MemoryContextKey::of_file(&key.render(&[])), Some(key), "the file says whose it is");
    }
    // The header as the current desktop writes it, and files that name nobody.
    let spaced = "<!-- codepuppy-memory projectKey: /Users/a/repo -->\nany";
    assert_eq!(MemoryContextKey::of_file(spaced), Some(of("/Users/a/repo")));
    for nameless in
        ["", "- [x] text\n", "<!-- codepuppy-memory projectKey: -->\n", "<!-- codepuppy-memory projectKey:/a"]
    {
        assert_eq!(MemoryContextKey::of_file(nameless), None, "{nameless:?}");
    }
}

#[test]
fn a_context_file_carries_the_confirmed_entries_newest_first() {
    let key = MemoryContextKey::user_private();
    let entries =
        [entry("a", "older", true, 1), entry("b", "only proposed", false, 9), entry("c", "newer <!-- x -->", true, 2)];
    let file = key.render(&entries);
    assert_eq!(
        file,
        "<!-- codepuppy-memory projectKey:user-private -->\n<!-- codepuppy-memory item -->\nnewer <!-- x -->\n\
         <!-- codepuppy-memory item -->\nolder\n"
    );
    assert_eq!(items_read(&file), ["newer <!-- x -->", "older"]);
    assert_eq!(items_read(&key.render(&entries[1..2])), Vec::<&str>::new(), "a candidate is not carried");
}

#[test]
fn a_context_file_never_outgrows_what_the_engine_reads() {
    let directory = CanonicalDirectory::new(format!("/{}", "d".repeat(1_000))).unwrap();
    let key = MemoryContextKey::of_directory(&directory);
    let many: Vec<MemoryEntry> = (0..60).map(|at| entry(&format!("m{at}"), &format!("fact {at}"), true, at)).collect();
    let items = key.render(&many);
    assert_eq!(items_read(&items).len(), 40);
    assert_eq!(items_read(&items)[0], "fact 59");

    let long = "x".repeat(MAX_MEMORY_ENTRY_BYTES);
    let large: Vec<MemoryEntry> = (0..10).map(|at| entry(&format!("l{at}"), &long, true, at)).collect();
    assert_eq!(items_read(&key.render(&large)).len(), MEMORY_INJECTION_MAX_BYTES / MAX_MEMORY_ENTRY_BYTES);
}

#[test]
fn the_context_limit_stays_within_what_the_engine_accepts() {
    for (chosen, written) in [(0, 1), (1, 1), (5, 5), (40, 40), (99, 40)] {
        assert_eq!(memory_context_limit(&settings(true, chosen)), format!("{{\"maxItems\":{written}}}\n"));
    }
}

#[test]
fn worker_state_orders_jobs_keeps_newest_sync_and_backs_off_failed_refresh() {
    let mut state = MemoryWorkerState::<u8, &'static str>::new();
    assert_eq!(state.decide_refresh(true, false), Some(MemoryRefreshKind::Due));
    state.note_refresh_queued();
    assert_eq!(state.decide_refresh(true, true), None, "in-flight refresh suppresses duplicates");

    // Failed refresh clears in-flight and backs off until rested, while newer refusal seq wins over older ok seq.
    let batch = state.settle([SettledMemoryItem::RefreshFailed(MemorySyncRecord { seq: 1, result: Err("disk_full") })]);
    assert_eq!(batch.context_sync, Some(MemorySyncRecord { seq: 1, result: Err("disk_full") }));
    assert_eq!(state.decide_refresh(true, false), None, "failed refresh must wait until rested instead of spinning");
    assert_eq!(state.decide_refresh(true, true), Some(MemoryRefreshKind::Due));

    let s1 = state.next_job_seq();
    let s2 = state.next_job_seq();
    let j2 = MemoryJobRecord {
        purpose: 2,
        scope: MemoryScope::UserPrivate,
        request: MemoryRequest::Edit { expected: RevisionToken::of_bytes(b"r2"), text: String::from("- [x] two") },
    };
    // Refuse seq 2 locally BEFORE seq 1 finishes on the worker so unsorted output would be [2, 1].
    state.note_job_refused(MemoryDoneRecord::failed(s2, j2, "queue_full"));
    state.note_refresh_refused(5, "queue_full");
    let done1 = MemoryDoneRecord {
        purpose: 1,
        seq: s1,
        scope: MemoryScope::UserPrivate,
        saved_text: Some(String::from("- [x] one")),
        result: Err("conflict"),
    };
    let settled =
        state.settle([SettledMemoryItem::Job { done: done1, sync: Some(MemorySyncRecord { seq: 4, result: Ok(()) }) }]);
    assert_eq!(settled.jobs.iter().map(|j| j.seq).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(settled.jobs[1].saved_text.as_deref(), Some("- [x] two"));
    assert_eq!(
        settled.context_sync,
        Some(MemorySyncRecord { seq: 5, result: Err("queue_full") }),
        "older unread completion (seq 4) must not overwrite newer refusal (seq 5)"
    );
}

#[test]
fn apply_dispatches_read_edit_confirm_and_dismiss_under_revisions() {
    let memory = service();
    let scope = MemoryScope::UserPrivate;
    let proposed = memory.propose(&scope, "prefer domain state").unwrap().projection;
    let cid = proposed.candidates[0].id.clone();
    let (saved, confirmed) = memory.apply(&scope, MemoryRequest::Confirm { expected: proposed.revision, id: cid });
    let confirmed = confirmed.unwrap();
    assert_eq!((saved, confirmed.text.as_str()), (None, "- prefer domain state\n"));

    let (saved, edited) = memory
        .apply(&scope, MemoryRequest::Edit { expected: confirmed.revision, text: String::from("- prefer pure state") });
    assert_eq!(
        (saved.as_deref(), edited.unwrap().text.as_str()),
        (Some("- prefer pure state"), "- prefer pure state\n")
    );

    let proposed2 = memory.propose(&scope, "discard me").unwrap().projection;
    let dismiss_id = proposed2.candidates[0].id.clone();
    let (saved_dismiss, dismissed) =
        memory.apply(&scope, MemoryRequest::Dismiss { expected: proposed2.revision, id: dismiss_id });
    let dismissed = dismissed.unwrap();
    assert_eq!(
        (saved_dismiss, dismissed.candidates.len(), dismissed.text.as_str()),
        (None, 0, "- prefer pure state\n")
    );

    let (_, read_now) = memory.apply(&scope, MemoryRequest::Read);
    assert_eq!(read_now.unwrap().text, "- prefer pure state\n");
}
