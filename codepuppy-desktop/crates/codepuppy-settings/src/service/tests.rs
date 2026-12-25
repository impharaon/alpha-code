#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::sync::{Arc, Barrier, Mutex};

use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{
    ColorScheme, DesktopSettingsSection, EndpointOverridesV1, SettingsDocumentVersion, UpdaterReadyRecord,
    UserSettingsV1,
};
use codepuppy_contracts::storage::StorageFailure;
use serde_json::Value;

use super::*;

const EXAMPLE: &str = include_str!("../../../../../scripts/native-architecture/baseline/settings.example.json");
/// Stored by the released client 0.3.10: `createSettingsAdapter(file).write` of the sources at its tag, with a
/// changed size, shortcut, delivery, memory limit and three fields only that client has. It keeps the theme
/// elsewhere, and refuses one here.
const RELEASED: &str = include_str!("../../testdata/released-0.3.10-settings.json");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    ReadFails,
    CommitDefinite,
    /// The rename landed but its durability is unconfirmed.
    CommitAmbiguous,
    /// The port reports success but the stored bytes are not the ones written.
    CommitLosesBytes,
    QuarantineFails,
}

/// In-memory settings file with a recording of every effect.
#[derive(Default)]
struct Memory {
    file: Mutex<Option<Vec<u8>>>,
    commits: Mutex<usize>,
    quarantined: Mutex<Vec<Vec<u8>>>,
    fault: Mutex<Fault>,
}

impl Memory {
    fn with(text: &str) -> Self {
        let memory = Self::default();
        *memory.file.lock().unwrap() = Some(text.as_bytes().to_vec());
        memory
    }

    fn fault(&self) -> Fault {
        *self.fault.lock().unwrap()
    }

    fn text(&self) -> Option<String> {
        self.file.lock().unwrap().clone().map(|bytes| String::from_utf8(bytes).unwrap())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.text().unwrap()).unwrap()
    }

    fn commits(&self) -> usize {
        *self.commits.lock().unwrap()
    }
}

impl Ports for Memory {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        if self.fault() == Fault::ReadFails {
            return Err(StorageFailure::PermissionDenied);
        }
        Ok(match self.file.lock().unwrap().clone() {
            None => RawReadOutcome::Missing,
            Some(bytes) => RawReadOutcome::Bytes(bytes),
        })
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        *self.commits.lock().unwrap() += 1;
        match self.fault() {
            Fault::CommitDefinite => Err(MutationFailure::definite(StorageFailure::StorageFull)),
            Fault::CommitAmbiguous => {
                *self.file.lock().unwrap() = Some(bytes.to_vec());
                Err(MutationFailure::Ambiguous {
                    correlation_id: String::from("settings"),
                    cause: AmbiguousCause::DurabilityUnconfirmed,
                })
            }
            Fault::CommitLosesBytes => Ok(()),
            _ => {
                *self.file.lock().unwrap() = Some(bytes.to_vec());
                Ok(())
            }
        }
    }

    fn quarantine_corrupt(&self, raw: &[u8]) -> Result<(), StorageFailure> {
        if self.fault() == Fault::QuarantineFails {
            return Err(StorageFailure::PermissionDenied);
        }
        self.quarantined.lock().unwrap().push(raw.to_vec());
        Ok(())
    }
}

fn service(memory: Memory) -> SettingsService<Memory> {
    SettingsService::new(memory)
}

fn with_followup(base: &CodePuppySettings, followup: PromptDelivery) -> CodePuppySettings {
    let mut next = base.clone();
    next.general.followup = followup;
    next
}

fn with_font(base: &CodePuppySettings, size: u32) -> CodePuppySettings {
    let mut next = base.clone();
    next.appearance.font_size = size;
    next
}

/// `ui` that fails validation, written with irregular spacing to prove byte-exact keeping.
const INVALID_UI: &str = r#"{ "appearance" : { "fontSize": 99 },  "general": { "followup": "steer" } }"#;

fn ui_invalid_document() -> String {
    format!(
        r#"{{"v":1,"ui":{INVALID_UI},"desktop":{{"pinchZoomEnabled":false}},"updater":{{}},"endpoints":{{"platform":"https://pinned.test"}}}}"#
    )
}

#[test]
fn reading_an_empty_root_returns_the_defaults_and_writes_nothing() {
    let settings = service(Memory::default());
    assert_eq!(settings.snapshot(), Snapshot::unread());
    let authority = settings.read_ui().unwrap();
    assert_eq!(authority.value, CodePuppySettings::default());
    assert_eq!(authority.revision, ui_revision(&CodePuppySettings::default()));
    assert_eq!(settings.snapshot().state, DocumentState::Missing);
    assert_eq!(settings.ports.commits(), 0);
    assert_eq!(settings.ports.text(), None);
}

#[test]
fn the_first_commit_on_an_empty_root_writes_the_example_layout() {
    let settings = service(Memory::default());
    let seen = settings.read_ui().unwrap();
    let saved = settings.submit_ui(Some(&seen.value), &seen.revision, with_font(&seen.value, 16)).unwrap();
    assert!(saved.changed);
    let mut expected: Value = serde_json::from_str(EXAMPLE).unwrap();
    expected["ui"]["appearance"]["fontSize"] = Value::from(16);
    assert_eq!(settings.ports.json(), expected);
    assert_eq!(saved.authority.revision, ui_revision(&with_font(&CodePuppySettings::default(), 16)));
}

#[test]
fn two_windows_editing_different_fields_both_land() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.read_ui().unwrap();
    let first =
        settings.submit_ui(Some(&seen.value), &seen.revision, with_followup(&seen.value, PromptDelivery::Steer));
    assert!(first.unwrap().changed);
    // The second window still holds the original revision: it rebases instead of failing.
    let second = settings.submit_ui(Some(&seen.value), &seen.revision, with_font(&seen.value, 16)).unwrap();
    assert!(second.changed);
    assert_eq!(second.authority.value.general.followup, PromptDelivery::Steer);
    assert_eq!(second.authority.value.appearance.font_size, 16);
    let stored = settings.read_ui().unwrap();
    assert_eq!(stored, second.authority);
    assert_eq!(settings.ports.commits(), 2);
}

#[test]
fn two_windows_racing_through_the_queue_never_lose_a_field() {
    let settings = Arc::new(service(Memory::with(EXAMPLE)));
    let seen = settings.read_ui().unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let edits = [with_followup(&seen.value, PromptDelivery::Steer), with_font(&seen.value, 16)];
    let handles: Vec<_> = edits
        .into_iter()
        .map(|candidate| {
            let (settings, barrier, seen) = (Arc::clone(&settings), Arc::clone(&barrier), seen.clone());
            std::thread::spawn(move || {
                barrier.wait();
                settings.submit_ui(Some(&seen.value), &seen.revision, candidate)
            })
        })
        .collect();
    for handle in handles {
        assert!(handle.join().unwrap().unwrap().changed);
    }
    let stored = settings.read_ui().unwrap().value;
    assert_eq!((stored.general.followup, stored.appearance.font_size), (PromptDelivery::Steer, 16));
}

#[test]
fn the_same_field_edited_by_two_windows_is_a_conflict_and_nothing_is_overwritten() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.read_ui().unwrap();
    settings.submit_ui(Some(&seen.value), &seen.revision, with_font(&seen.value, 18)).unwrap();
    let after_first = settings.ports.text();
    let rejection = settings.submit_ui(Some(&seen.value), &seen.revision, with_font(&seen.value, 16)).unwrap_err();
    assert_eq!(rejection.code, SettingsWriteError::RevisionConflict);
    let authoritative = rejection.authoritative.unwrap();
    assert_eq!(authoritative.value.appearance.font_size, 18);
    assert_eq!(rejection.revision, Some(authoritative.revision));
    assert_eq!(settings.ports.text(), after_first);
    assert_eq!(settings.ports.commits(), 1);
}

#[test]
fn a_stale_submission_without_a_trustworthy_base_conflicts() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.read_ui().unwrap();
    settings.submit_ui(None, &seen.revision, with_font(&seen.value, 18)).unwrap();
    let no_base = settings.submit_ui(None, &seen.revision, with_followup(&seen.value, PromptDelivery::Steer));
    assert_eq!(no_base.unwrap_err().code, SettingsWriteError::RevisionConflict);
    // A base that is not the value behind the expected revision is not used for a rebase.
    let wrong_base = with_followup(&seen.value, PromptDelivery::Steer);
    let mut candidate = wrong_base.clone();
    candidate.general.show_custom_agents = true;
    let forged = settings.submit_ui(Some(&wrong_base), &seen.revision, candidate);
    assert_eq!(forged.unwrap_err().code, SettingsWriteError::RevisionConflict);
    assert_eq!(settings.ports.commits(), 1);
}

#[test]
fn an_exact_replay_is_idempotent_even_with_the_original_revision() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.read_ui().unwrap();
    let next = with_followup(&seen.value, PromptDelivery::Steer);
    assert!(settings.submit_ui(None, &seen.revision, next.clone()).unwrap().changed);
    let replay = settings.submit_ui(None, &seen.revision, next).unwrap();
    assert!(!replay.changed);
    assert_eq!(settings.ports.commits(), 1);
}

#[test]
fn invalid_input_is_refused_before_anything_is_read_or_written() {
    let memory = Memory::with(EXAMPLE);
    *memory.fault.lock().unwrap() = Fault::ReadFails;
    let settings = service(memory);
    let revision = ui_revision(&CodePuppySettings::default());
    let rejection = settings.submit_ui(None, &revision, with_font(&CodePuppySettings::default(), 99)).unwrap_err();
    let (code, authoritative, revision, failure) = (SettingsWriteError::InvalidInput, None, None, None);
    assert_eq!(rejection, SettingsWriteRejection { code, authoritative, revision, failure });
    assert_eq!(settings.ports.commits(), 0);
}

/// Every object of `value` with its members, by the path to it.
fn members(value: &Value, path: &str, out: &mut Vec<String>) {
    for (key, child) in value.as_object().into_iter().flatten() {
        out.push(format!("{path}/{key}"));
        members(child, &format!("{path}/{key}"), out);
    }
}

#[test]
fn the_file_of_the_released_client_is_read_and_a_save_leaves_what_nobody_knows_out() {
    let settings = service(Memory::with(&RELEASED.replacen("\"v\": 1,", "\"v\": 1, \"someday\": [1],", 1)));
    let seen = settings.read_ui().unwrap();
    assert_eq!(settings.snapshot().state, DocumentState::Valid);
    let mut expected = CodePuppySettings::default();
    expected.appearance.font_size = 18;
    expected.general.followup = PromptDelivery::Steer;
    expected.memory.max_items = 8;
    expected.keybinds.insert(String::from("session.new"), String::from("mod+shift+n"));
    assert_eq!(seen.value, expected);
    assert_eq!(settings.ports.commits(), 0, "reading writes nothing");

    let mut next = seen.value.clone();
    next.appearance.color_scheme = ColorScheme::Dark;
    settings.submit_ui(None, &seen.revision, next.clone()).unwrap();
    let (mut stored, mut known) = (Vec::new(), Vec::new());
    members(&settings.ports.json(), "", &mut stored);
    members(&serde_json::from_str(EXAMPLE).unwrap(), "", &mut known);
    stored.retain(|path| path != "/ui/keybinds/session.new");
    (stored.sort(), known.sort());
    assert_eq!(stored, known);
    let reopened = service(Memory::with(&settings.ports.text().unwrap()));
    assert_eq!(reopened.read_ui().unwrap().value, next);
}

#[test]
fn a_submission_never_overwrites_an_invalid_or_corrupt_authority() {
    for text in [ui_invalid_document(), String::from("{not json")] {
        let settings = service(Memory::with(&text));
        let defaults = CodePuppySettings::default();
        let SettingsReadError::AuthorityInvalid { revision } = settings.read_ui().unwrap_err() else {
            panic!("expected an invalid authority")
        };
        let rejection = settings.submit_ui(None, &revision, with_font(&defaults, 16)).unwrap_err();
        assert_eq!(rejection.code, SettingsWriteError::ReadFailed);
        assert_eq!(rejection.revision, Some(revision));
        for refused in [rejection, settings.edit_ui(None, |_| true).unwrap_err()] {
            assert_eq!(DomainError::from(refused), DomainError::DocumentCorrupt, "{text}");
        }
        assert_eq!(settings.ports.text().as_deref(), Some(text.as_str()));
        assert_eq!(settings.ports.commits(), 0);
    }
}

#[test]
fn reading_a_corrupt_document_has_no_side_effects() {
    let settings = service(Memory::with("{not json"));
    let error = settings.read_ui().unwrap_err();
    assert_eq!(error, SettingsReadError::AuthorityInvalid { revision: crate::sha256::revision_of(b"{not json") });
    assert_eq!(settings.snapshot(), Snapshot { state: DocumentState::Corrupt, ui: None, endpoints: None });
    assert_eq!(settings.reload().unwrap().state, DocumentState::Corrupt);
    assert_eq!(settings.patch_updater(UpdaterPersistentStateV1::default()), Err(DomainError::DocumentCorrupt));
    assert_eq!(
        settings.patch_desktop_window(Some(true)),
        Err(DomainError::DocumentCorrupt),
        "a background requester cannot rebuild a corrupt document"
    );
    assert_eq!(settings.ports.text().as_deref(), Some("{not json"));
    assert_eq!(settings.ports.commits(), 0);
    assert!(settings.ports.quarantined.lock().unwrap().is_empty());
}

#[test]
fn background_patches_keep_an_invalid_ui_byte_exact() {
    let settings = service(Memory::with(&ui_invalid_document()));
    let SettingsReadError::AuthorityInvalid { revision } = settings.read_ui().unwrap_err() else {
        panic!("expected ui-invalid")
    };
    let ready = UpdaterPersistentStateV1 { ready: Some(UpdaterReadyRecord { version: String::from("0.4.0") }) };
    assert_eq!(settings.patch_updater(ready.clone()).unwrap().state, DocumentState::UiInvalid);
    settings.patch_desktop_window(Some(true)).unwrap();
    settings.patch_desktop_server(Some(String::from("http://127.0.0.1:4096"))).unwrap();
    settings.patch_desktop_wsl(Some(vec![WslServerConfigV1 { id: "w".into(), distro: "Ubuntu".into() }])).unwrap();

    let text = settings.ports.text().unwrap();
    assert!(text.contains(INVALID_UI), "the invalid ui text must survive untouched:\n{text}");
    let stored = settings.ports.json();
    assert_eq!(stored["endpoints"]["platform"], "https://pinned.test");
    assert_eq!(stored["updater"]["ready"]["version"], "0.4.0");
    assert_eq!(stored["desktop"]["pinchZoomEnabled"], true);
    assert_eq!(stored["desktop"]["defaultServerUrl"], "http://127.0.0.1:4096");
    assert_eq!(stored["desktop"]["wslServers"][0]["distro"], "Ubuntu");
    assert_eq!(settings.read_ui(), Err(SettingsReadError::AuthorityInvalid { revision }));
    assert_eq!(settings.ports.commits(), 4);
}

#[test]
fn background_patches_never_touch_the_ui_or_pinned_endpoints() {
    let mut document: UserSettingsV1 = serde_json::from_str(EXAMPLE).unwrap();
    document.ui.appearance.font_size = 20;
    document.endpoints =
        EndpointOverridesV1 { web: Some("https://pinned.test".into()), ..EndpointOverridesV1::default() };
    let settings = service(Memory::with(&serde_json::to_string(&document).unwrap()));
    let before = settings.read_ui().unwrap();
    settings.patch_desktop_window(Some(true)).unwrap();
    let ready = UpdaterPersistentStateV1 { ready: Some(UpdaterReadyRecord { version: String::from("1.0.0") }) };
    let snapshot = settings.patch_updater(ready).unwrap();
    assert_eq!(snapshot.ui.as_ref(), Some(&before), "the ui revision is unchanged by section patches");
    let stored: UserSettingsV1 = serde_json::from_value(settings.ports.json()).unwrap();
    assert_eq!(stored.v, SettingsDocumentVersion);
    assert_eq!(stored.endpoints, document.endpoints);
    assert_eq!(stored.ui, document.ui);
    assert_eq!(stored.desktop.pinch_zoom_enabled, Some(true));
    // An unchanged patch commits nothing.
    settings.patch_desktop_window(Some(true)).unwrap();
    assert_eq!(settings.ports.commits(), 2);
}

#[test]
fn a_background_patch_on_an_empty_root_writes_defaults_plus_its_field() {
    let settings = service(Memory::default());
    settings.patch_desktop_window(Some(false)).unwrap();
    let mut expected: Value = serde_json::from_str(EXAMPLE).unwrap();
    expected["desktop"]["pinchZoomEnabled"] = Value::Bool(false);
    assert_eq!(settings.ports.json(), expected);
}

#[test]
fn repair_quarantines_an_invalid_ui_and_keeps_the_other_sections() {
    let original = ui_invalid_document();
    let settings = service(Memory::with(&original));
    let replacement = with_followup(&CodePuppySettings::default(), PromptDelivery::Steer);
    let repaired = settings.repair(Some(replacement.clone())).unwrap();
    assert!(repaired.changed);
    assert_eq!(repaired.authority.value, replacement);
    assert_eq!(*settings.ports.quarantined.lock().unwrap(), [original.into_bytes()]);
    let stored: UserSettingsV1 = serde_json::from_value(settings.ports.json()).unwrap();
    assert_eq!(stored.endpoints.platform.as_deref(), Some("https://pinned.test"));
    assert_eq!(stored.desktop.pinch_zoom_enabled, Some(false));
    assert_eq!(settings.snapshot().state, DocumentState::Valid);
}

#[test]
fn repair_replaces_a_corrupt_document_with_defaults_after_quarantine() {
    let settings = service(Memory::with("{not json"));
    let repaired = settings.repair(None).unwrap();
    assert_eq!(repaired.authority.value, CodePuppySettings::default());
    assert_eq!(*settings.ports.quarantined.lock().unwrap(), [b"{not json".to_vec()]);
    assert_eq!(settings.ports.text(), Some(EXAMPLE.to_owned()));
}

#[test]
fn repair_refuses_when_the_bytes_cannot_be_kept_or_the_replacement_is_invalid() {
    let memory = Memory::with("{not json");
    *memory.fault.lock().unwrap() = Fault::QuarantineFails;
    let settings = service(memory);
    let rejection = settings.repair(None).unwrap_err();
    assert_eq!(rejection.code, SettingsWriteError::WriteFailed);
    let closed = MutationFailure::definite(StorageFailure::PermissionDenied);
    assert_eq!(DomainError::from(rejection), DomainError::Unwritten(closed));
    assert_eq!(settings.ports.text().as_deref(), Some("{not json"));
    assert_eq!(settings.ports.commits(), 0);

    let settings = service(Memory::with(&ui_invalid_document()));
    let invalid = with_font(&CodePuppySettings::default(), 7);
    assert_eq!(settings.repair(Some(invalid)).unwrap_err().code, SettingsWriteError::InvalidInput);
    assert!(settings.ports.quarantined.lock().unwrap().is_empty());
}

#[test]
fn repairing_a_healthy_document_is_a_plain_replacement_or_nothing() {
    let settings = service(Memory::with(EXAMPLE));
    assert!(!settings.repair(None).unwrap().changed);
    assert_eq!(settings.ports.commits(), 0);
    let replaced = settings.repair(Some(with_font(&CodePuppySettings::default(), 30))).unwrap();
    assert_eq!(replaced.authority.value.appearance.font_size, 30);
    assert!(settings.ports.quarantined.lock().unwrap().is_empty());
}

/// A store that never overrides the quarantine hook.
struct NoQuarantine(Memory);

impl Ports for NoQuarantine {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_document()
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.0.commit_document(bytes)
    }
}

#[test]
fn a_store_without_a_quarantine_never_loses_bytes_to_a_repair() {
    let settings = SettingsService::new(NoQuarantine(Memory::with("{not json")));
    assert_eq!(settings.repair(None).unwrap_err().code, SettingsWriteError::WriteFailed);
    assert_eq!(settings.ports.0.text().as_deref(), Some("{not json"));
}

#[test]
fn a_commit_whose_bytes_do_not_persist_is_write_failed() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.read_ui().unwrap();
    *settings.ports.fault.lock().unwrap() = Fault::CommitLosesBytes;
    let rejection = settings.submit_ui(None, &seen.revision, with_font(&seen.value, 16)).unwrap_err();
    assert_eq!(rejection.code, SettingsWriteError::WriteFailed);
    assert_eq!(rejection.authoritative, Some(seen.clone()), "the persisted revision is reported");

    *settings.ports.fault.lock().unwrap() = Fault::CommitDefinite;
    let definite = settings.submit_ui(None, &seen.revision, with_font(&seen.value, 16)).unwrap_err();
    assert_eq!(definite.code, SettingsWriteError::WriteFailed);
    assert_eq!(definite.authoritative, Some(seen.clone()));
    let full = DomainError::Unwritten(MutationFailure::definite(StorageFailure::StorageFull));
    assert_eq!(DomainError::from(definite), full);
    assert_eq!(settings.patch_desktop_window(Some(true)), Err(full));

    *settings.ports.fault.lock().unwrap() = Fault::CommitAmbiguous;
    let ambiguous = settings.submit_ui(None, &seen.revision, with_font(&seen.value, 16)).unwrap_err();
    assert_eq!(ambiguous.code, SettingsWriteError::WriteFailed, "unconfirmed durability is never success");
    assert_eq!(ambiguous.authoritative.as_ref().unwrap().value.appearance.font_size, 16);
    assert!(matches!(DomainError::from(ambiguous), DomainError::Unwritten(failure) if failure.is_ambiguous()));

    *settings.ports.fault.lock().unwrap() = Fault::CommitLosesBytes;
    assert_eq!(settings.patch_desktop_window(Some(true)), Err(DomainError::Write(SettingsWriteError::WriteFailed)));
}

#[test]
fn read_failures_surface_as_read_failed_everywhere() {
    let memory = Memory::with(EXAMPLE);
    *memory.fault.lock().unwrap() = Fault::ReadFails;
    let settings = service(memory);
    assert_eq!(settings.read_ui(), Err(SettingsReadError::ReadFailed));
    let closed = || DomainError::Unread(StorageFailure::PermissionDenied);
    assert_eq!(settings.reload(), Err(closed()));
    let revision = ui_revision(&CodePuppySettings::default());
    let refused = settings.submit_ui(None, &revision, with_font(&CodePuppySettings::default(), 16)).unwrap_err();
    assert_eq!(refused.code, SettingsWriteError::ReadFailed);
    let unread = settings.edit_ui(None, |_| true).unwrap_err();
    for refused in [refused, unread, settings.repair(None).unwrap_err()] {
        assert_eq!((refused.code, DomainError::from(refused)), (SettingsWriteError::ReadFailed, closed()));
    }
    assert_eq!(settings.patch_updater(UpdaterPersistentStateV1::default()), Err(closed()));
    assert_eq!(settings.snapshot(), Snapshot::unread());
    assert_eq!(settings.ports.commits(), 0);
}

#[test]
fn queued_ui_commands_rebase_on_the_value_behind_their_revision() {
    let settings = service(Memory::with(EXAMPLE));
    let seen = settings.handle(Command::Reload).unwrap().ui.unwrap();
    let submit =
        |value: CodePuppySettings| Command::SubmitUi { expected: seen.revision.clone(), value: Box::new(value) };
    settings.handle(submit(with_followup(&seen.value, PromptDelivery::Steer))).unwrap();
    let merged = settings.handle(submit(with_font(&seen.value, 16))).unwrap().ui.unwrap();
    assert_eq!((merged.value.general.followup, merged.value.appearance.font_size), (PromptDelivery::Steer, 16));
    let conflict = settings.handle(submit(with_font(&seen.value, 12)));
    assert_eq!(conflict, Err(DomainError::Write(SettingsWriteError::RevisionConflict)));
}

#[test]
fn queued_desktop_patches_replace_only_the_fields_they_carry() {
    let settings = service(Memory::with(EXAMPLE));
    settings.patch_desktop_server(Some(String::from("http://127.0.0.1:4096"))).unwrap();
    let patch = DesktopSettingsSection { pinch_zoom_enabled: Some(true), ..DesktopSettingsSection::default() };
    settings.handle(Command::PatchDesktop(patch)).unwrap();
    let ready = UpdaterPersistentStateV1 { ready: Some(UpdaterReadyRecord { version: String::from("2.0.0") }) };
    settings.handle(Command::PatchUpdater(ready)).unwrap();
    let stored: UserSettingsV1 = serde_json::from_value(settings.ports.json()).unwrap();
    assert_eq!(stored.desktop.default_server_url.as_deref(), Some("http://127.0.0.1:4096"));
    assert_eq!(stored.desktop.pinch_zoom_enabled, Some(true));
    assert_eq!(stored.updater.ready.map(|ready| ready.version).as_deref(), Some("2.0.0"));
}

/// A store whose commit announces itself and then waits to be released, like a slow fsync.
struct StallingCommit {
    memory: Memory,
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Ports for StallingCommit {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.memory.read_document()
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.entered.lock().unwrap().send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
        self.memory.commit_document(bytes)
    }
}

#[test]
fn a_reader_never_waits_for_a_commit_in_progress() {
    use std::sync::mpsc;
    use std::time::Duration;

    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let settings = Arc::new(SettingsService::new(StallingCommit {
        memory: Memory::with(EXAMPLE),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    }));
    let before = settings.read_ui().unwrap();
    let writer = {
        let settings = Arc::clone(&settings);
        let base = before.clone();
        std::thread::spawn(move || settings.submit_ui(Some(&base.value), &base.revision, with_font(&base.value, 18)))
    };
    // The writer now holds the queue inside its commit.
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let (read_tx, read) = mpsc::channel();
    {
        let settings = Arc::clone(&settings);
        std::thread::spawn(move || {
            let shared = settings.shared_snapshot();
            let owned = settings.snapshot();
            read_tx.send((shared, owned)).ok();
        });
    }
    let (shared, owned) = read.recv_timeout(Duration::from_secs(2)).expect("a read waited for the commit");
    assert_eq!(shared.ui.as_ref(), Some(&before), "the reader sees the last published value");
    assert_eq!(*shared, owned);
    release.send(()).unwrap();
    let committed = writer.join().unwrap().unwrap();
    assert!(committed.changed);
    assert_eq!(settings.shared_snapshot().ui.as_ref().unwrap().value.appearance.font_size, 18);
}

/// A document with every kind of section, an invalid `ui` and an unknown member.
fn full_ui_invalid_document() -> String {
    format!(
        r#"{{"v":1,"ui":{INVALID_UI},"desktop":{{"defaultServerUrl":"http://127.0.0.1:4096","pinchZoomEnabled":true,"wslServers":[{{"id":"w","distro":"Ubuntu"}}]}},"updater":{{"ready":{{"version":"0.9.0"}}}},"endpoints":{{"web":"https://web.test","account":"https://account.test"}},"later":{{"keep":[1,2]}}}}"#
    )
}

#[test]
fn an_endpoint_patch_validates_origins_and_keeps_every_other_section_byte_exact() {
    let settings = service(Memory::with(&full_ui_invalid_document()));
    let patch = EndpointOverridesV1 {
        web: Some(String::from("  https://pinned.test/  ")),
        account: Some(String::new()),
        platform: Some(String::from("http://127.0.0.1:8787/api/")),
        ..EndpointOverridesV1::default()
    };
    let snapshot = settings.handle(Command::PatchEndpoints(patch)).unwrap();
    assert_eq!(snapshot.state, DocumentState::UiInvalid);
    let published = snapshot.endpoints.clone().unwrap();
    assert_eq!(published.web.as_deref(), Some("https://pinned.test"), "the snapshot carries the committed pins");
    assert_eq!(published.account, None);
    let text = settings.ports.text().unwrap();
    assert!(text.contains(INVALID_UI), "the invalid ui text must survive untouched:\n{text}");
    let stored = settings.ports.json();
    assert_eq!(stored["endpoints"]["web"], "https://pinned.test");
    assert_eq!(stored["endpoints"]["platform"], "http://127.0.0.1:8787/api");
    assert!(stored["endpoints"].get("account").is_none(), "a blank override clears its pin");
    assert_eq!(stored["desktop"]["defaultServerUrl"], "http://127.0.0.1:4096");
    assert_eq!(stored["desktop"]["wslServers"][0]["distro"], "Ubuntu");
    assert_eq!(stored["updater"]["ready"]["version"], "0.9.0");
    assert!(stored.get("later").is_none(), "what nobody knows is not written again");
    assert_eq!(settings.ports.commits(), 1);
}

#[test]
fn an_invalid_endpoint_is_refused_before_anything_is_read_or_written() {
    let memory = Memory::with(EXAMPLE);
    *memory.fault.lock().unwrap() = Fault::ReadFails;
    let settings = service(memory);
    for raw in [
        "ftp://files.test",
        "https://user:pw@example.test",
        "https://exa mple.test",
        "https://x.test/\u{1b}",
        // Plain http is routable only on loopback (`codepuppy-account` `EndpointUrl::parse_override`).
        "http://example.test",
        "http://192.168.1.10:4096",
        "http://localhost.example.test",
    ] {
        let patch = EndpointOverridesV1 { cloud: Some(String::from(raw)), ..EndpointOverridesV1::default() };
        assert_eq!(
            settings.handle(Command::PatchEndpoints(patch)),
            Err(DomainError::Write(SettingsWriteError::InvalidInput)),
            "{raw}"
        );
    }
    assert_eq!(settings.snapshot(), Snapshot::unread(), "nothing was read");
    assert_eq!(settings.ports.commits(), 0);
}

#[test]
fn an_endpoint_patch_never_rebuilds_a_corrupt_document() {
    let settings = service(Memory::with("{not json"));
    let patch = EndpointOverridesV1 { web: Some(String::from("https://web.test")), ..EndpointOverridesV1::default() };
    assert_eq!(settings.patch_endpoints(&patch), Err(DomainError::DocumentCorrupt));
    assert_eq!(settings.ports.text().as_deref(), Some("{not json"));
    assert_eq!(settings.ports.commits(), 0);
}

#[test]
fn a_desktop_field_patch_changes_one_field_and_never_its_siblings() {
    let settings = service(Memory::with(&full_ui_invalid_document()));
    settings.handle(Command::PatchDesktopField(DesktopFieldPatch::DefaultServerUrl(None))).unwrap();
    let stored = settings.ports.json();
    assert!(stored["desktop"].get("defaultServerUrl").is_none(), "the field itself can be cleared");
    assert_eq!(stored["desktop"]["pinchZoomEnabled"], true);
    assert_eq!(stored["desktop"]["wslServers"][0]["id"], "w");

    let debian = WslServerConfigV1 { id: String::from("d"), distro: String::from("Debian") };
    settings.handle(Command::PatchDesktopField(DesktopFieldPatch::WslServers(vec![debian]))).unwrap();
    settings.handle(Command::PatchDesktopField(DesktopFieldPatch::PinchZoomEnabled(Some(false)))).unwrap();
    let stored = settings.ports.json();
    assert_eq!(stored["desktop"]["wslServers"], serde_json::json!([{ "id": "d", "distro": "Debian" }]));
    assert_eq!(stored["desktop"]["pinchZoomEnabled"], false);
    assert_eq!(stored["endpoints"]["account"], "https://account.test");
    assert!(settings.ports.text().unwrap().contains(INVALID_UI));

    settings.handle(Command::PatchDesktopField(DesktopFieldPatch::WslServers(Vec::new()))).unwrap();
    let stored = settings.ports.json();
    assert!(stored["desktop"].get("wslServers").is_none(), "an empty list clears the field");
    assert_eq!(stored["desktop"]["pinchZoomEnabled"], false);
    // An unchanged field commits nothing.
    let commits = settings.ports.commits();
    settings.handle(Command::PatchDesktopField(DesktopFieldPatch::PinchZoomEnabled(Some(false)))).unwrap();
    assert_eq!(settings.ports.commits(), commits);
}

#[test]
fn an_edit_that_cannot_be_made_is_refused_before_the_document_is_touched() {
    let service = service(Memory::with(EXAMPLE));
    let base = service.read_ui().unwrap();
    let larger = |ui: &mut CodePuppySettings| {
        ui.appearance.font_size = 21;
        true
    };
    let code = |result: SettingsWriteResult| result.unwrap_err().code;

    assert_eq!(code(service.edit_ui(None, larger)), SettingsWriteError::ReadFailed);
    // What the edit changed before it gave up is not submitted either.
    let abandoned = |ui: &mut CodePuppySettings| !larger(ui);
    assert_eq!(code(service.edit_ui(Some(&base), abandoned)), SettingsWriteError::InvalidInput);
    assert_eq!(service.ports.commits(), 0);

    let written = service.edit_ui(Some(&base), larger).unwrap();
    assert!(written.changed);
    assert_eq!(service.read_ui().unwrap().value.appearance.font_size, 21);
    // The base still names what the window showed, so an edit of the same field conflicts.
    let conflicting = |ui: &mut CodePuppySettings| {
        ui.appearance.font_size = 9;
        true
    };
    assert_eq!(code(service.edit_ui(Some(&base), conflicting)), SettingsWriteError::RevisionConflict);
}
