use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};

use super::*;
use crate::resolve_data_layout;

#[derive(Default)]
struct Hardening {
    restricted: AtomicUsize,
    synced: AtomicUsize,
}

impl WriteHardening for Hardening {
    fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
        self.restricted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
        self.synced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A reversible stand-in for the operating-system key store: every byte is flipped.
struct FlipSealer;

impl CredentialSealer for FlipSealer {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        Ok(plaintext.iter().map(|byte| !byte).collect())
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        Ok(sealed.iter().map(|byte| !byte).collect())
    }
}

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store(name: &str, sealer: Arc<dyn CredentialSealer>) -> (CredentialFileStore, Arc<Hardening>, Root) {
    let root = std::env::temp_dir().join(format!("cp-credentials-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let layout =
        resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.clone()).unwrap() })
            .unwrap();
    let hardening = Arc::new(Hardening::default());
    (CredentialFileStore::new(&layout, hardening.clone(), sealer), hardening, Root(root))
}

const ACCESS: &str = "access-token-secret-value";
const REFRESH: &str = "refresh-token-secret-value";
const VERIFIER: &str = "verifier-0123456789abcdefghijklmnopqrstuvwxyz-._~";

fn table() -> CredentialTable {
    let mut tokens = BTreeMap::new();
    for scope in PlatformPurposeScope::ROUTE_BUNDLE {
        let token = AccessToken::new(
            Redacted::new(format!("{ACCESS}-{}", scope.wire())),
            UtcTimestamp::from_epoch_millis(9_000),
        )
        .unwrap();
        tokens.insert(TokenPurpose::platform(scope), token);
    }
    tokens.insert(
        TokenPurpose::ArchiveAccess,
        AccessToken::new(Redacted::new(String::from("archive-secret")), UtcTimestamp::from_epoch_millis(9_000))
            .unwrap(),
    );
    let received_at = Some(UtcTimestamp::from_epoch_millis(5_000));
    CredentialTable::from_stored(tokens, Redacted::new(String::from(REFRESH)), received_at).unwrap()
}

fn identity() -> AccountIdentity {
    AccountIdentity {
        account_id: AccountId::new("acct-1").unwrap(),
        display_name: String::from("Ada"),
        masked_phone_or_email: String::from("a***@example.com"),
    }
}

#[test]
fn a_sealed_sign_in_round_trips_and_never_holds_a_plaintext_secret() {
    let (store, hardening, root) = store("sealed", Arc::new(FlipSealer));
    let table = table();
    let identity = identity();
    store
        .store(CredentialRecord::Auth {
            epoch: AccountEpoch::new(7),
            identity: Some(&identity),
            edition: Some(Edition::Intl),
            table: &table,
        })
        .unwrap();
    let bytes = fs::read(root.0.join("credentials").join("auth.json")).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.starts_with("{\"enc\":") || text.contains("\"v\":1"), "{text}");
    for secret in [ACCESS, REFRESH, "archive-secret", "Ada"] {
        assert!(!text.contains(secret), "plaintext {secret} on disk");
    }
    assert_eq!(hardening.restricted.load(Ordering::SeqCst), 1, "owner-only before the first byte");
    assert!(hardening.synced.load(Ordering::SeqCst) >= 1, "directory synced");

    let report = store.read_restored();
    assert_eq!(report.unreadable, Vec::<LayoutKey>::new());
    let stored = report.restored.auth.unwrap();
    assert_eq!(stored.epoch, AccountEpoch::new(7));
    assert_eq!(stored.identity, identity);
    assert_eq!(stored.edition, Some(Edition::Intl));
    assert_eq!(stored.table, table);
}

#[test]
fn without_a_key_store_no_login_credential_is_written_and_nothing_is_restored() {
    let (store, _, root) = store("unsealed", Arc::new(UnavailableSealer));
    let table = table();
    let identity = identity();
    let refused = store.store(CredentialRecord::Auth {
        epoch: AccountEpoch::new(1),
        identity: Some(&identity),
        edition: None,
        table: &table,
    });
    assert_eq!(refused, Err(MutationFailure::definite(StorageFailure::KeyStoreUnavailable)));
    let mut keys = ByokKeyTable::default();
    keys.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-byok"))).unwrap();
    assert!(store.store(CredentialRecord::ByokKeys(&keys)).is_err(), "BYOK keys are never written in plaintext");
    assert!(!root.0.join("credentials").join("auth.json").exists());
    assert!(!root.0.join("credentials").join("byok-keys.json").exists());
    assert_eq!(store.read_restored(), CredentialReadReport::default());
}

#[test]
fn byok_keys_pkce_env_and_discovery_round_trip() {
    let (store, _, root) = store("round-trip", Arc::new(FlipSealer));
    let mut keys = ByokKeyTable::default();
    keys.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-byok"))).unwrap();
    // A service that is about to move has a key at each of its addresses.
    for (address, key) in [("https://a.test/v1", "sk-a"), ("https://b.test/v1", "sk-b")] {
        let service = ServiceAt { provider: ProviderId::new("relay").unwrap(), address: address.to_owned() };
        keys.set_service(service, Redacted::new(key.to_owned())).unwrap();
    }
    let moved = ServiceAt { provider: ProviderId::new("relay").unwrap(), address: String::from("https://c.test/v1") };
    keys.stage_service(1, moved.clone(), Sha256Digest::hash_bytes(b"moved"), Redacted::new(String::from("sk-c")))
        .unwrap();
    store.store(CredentialRecord::ByokKeys(&keys)).unwrap();
    let pending = PkceChallengeState::new(
        String::from("nonce-1"),
        Redacted::new(String::from(VERIFIER)),
        UtcTimestamp::from_epoch_millis(1_000),
        Some(600_000),
    )
    .unwrap();
    store.store(CredentialRecord::Pkce(&pending)).unwrap();
    let mut secrets = AllowedEnvSecrets::default();
    secrets.set(EnvSecretName::parse("EXA_API_KEY").unwrap(), Redacted::new(String::from("exa_123")));
    secrets.set(EnvSecretName::parse("PADDED").unwrap(), Redacted::new(String::from(" spaced ")));
    let env_path = root.0.join("credentials").join("codepuppy.env");
    fs::write(&env_path, "EXA_API_KEY=exa_123\nPADDED=\" spaced \"\n").unwrap();
    let discovery =
        DiscoveredEndpoints::new("https://w.test", "https://p.test", "https://a.test", "https://c.test", None).unwrap();
    store.store_discovery(&discovery).unwrap();

    let cached: Value =
        serde_json::from_slice(&fs::read(root.0.join("cache").join("endpoints-discovered.json")).unwrap()).unwrap();
    assert_eq!(cached["schema_version"], 1);
    assert_eq!(cached["platform"], "https://p.test");

    let restored = store.read_restored().restored;
    assert!(restored.byok.active_eq(&keys) && restored.byok.unread().is_none());
    let staged: Vec<_> = restored.byok.staged_services().map(|(_, staged)| staged.clone()).collect();
    let key = |staged: &StagedServiceKey| staged.held.key.clone().unwrap().expose_secret().clone();
    assert_eq!(
        staged.iter().map(|staged| (&staged.service, key(staged))).collect::<Vec<_>>(),
        [(&moved, "sk-c".into())]
    );
    assert_eq!(restored.pending_sign_in, Some(pending));
    assert_eq!(restored.env_secrets, secrets);
    assert_eq!(restored.discovery, Some(discovery));

    // Clearing the env slot removes a user-placed `codepuppy.env`.
    store.clear(CredentialSlot::EnvAllowlist).unwrap();
    assert!(!env_path.exists());
}

#[test]
fn the_env_file_is_read_like_the_desktop_baseline() {
    let secrets = decode_env("# comment\n\nexport A_KEY = 'quoted'\nNODE_OPTIONS=--require x\nB_KEY=plain\nbroken\n");
    assert_eq!(secrets.names().iter().map(EnvSecretName::as_str).collect::<Vec<_>>(), ["A_KEY", "B_KEY"]);
    assert_eq!(secrets.value(&EnvSecretName::parse("A_KEY").unwrap()).unwrap().expose_secret(), "quoted");
}

#[test]
fn clearing_removes_the_slot_and_an_absent_slot_clears_fine() {
    let (store, hardening, root) = store("clear", Arc::new(FlipSealer));
    let pending = PkceChallengeState::new(
        String::from("n"),
        Redacted::new(String::from(VERIFIER)),
        UtcTimestamp::UNIX_EPOCH,
        None,
    )
    .unwrap();
    store.store(CredentialRecord::Pkce(&pending)).unwrap();
    let synced = hardening.synced.load(Ordering::SeqCst);
    store.clear(CredentialSlot::Pkce).unwrap();
    assert!(!root.0.join("credentials").join("pkce.json").exists());
    assert_eq!(hardening.synced.load(Ordering::SeqCst), synced + 1, "the removal is made durable");
    store.clear(CredentialSlot::Pkce).unwrap();
}

#[test]
fn unreadable_files_are_reported_and_left_exactly_as_they_are() {
    let (store, _, root) = store("unreadable", Arc::new(FlipSealer));
    let credentials = root.0.join("credentials");
    fs::create_dir_all(&credentials).unwrap();
    fs::create_dir_all(root.0.join("cache")).unwrap();
    fs::write(credentials.join("auth.json"), b"{\"v\":1,\"enc\":\"!!\"}").unwrap();
    fs::write(credentials.join("pkce.json"), b"not json").unwrap();
    fs::write(root.0.join("cache").join("endpoints-discovered.json"), b"{\"schema_version\":2}").unwrap();
    let report = store.read_restored();
    assert_eq!(report.restored, RestoredAccount::default());
    assert_eq!(report.unreadable, [LayoutKey::Auth, LayoutKey::Pkce, LayoutKey::DiscoveredEndpoints]);
    assert_eq!(fs::read(credentials.join("pkce.json")).unwrap(), b"not json");
    assert_eq!(fs::read(root.0.join("cache").join("endpoints-discovered.json")).unwrap(), b"{\"schema_version\":2}");
}

/// A key store that counts how often it is asked, and says no first as often as it is told.
#[derive(Default)]
struct AskedSealer {
    asked: AtomicUsize,
    refuses: std::sync::Mutex<Vec<SealError>>,
}

impl CredentialSealer for AskedSealer {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        FlipSealer.seal(plaintext)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.refuses.lock().unwrap().pop().map_or_else(|| FlipSealer.open(sealed), Err)
    }
}

const fn at_second(second: u64) -> MonotonicInstant {
    MonotonicInstant::from_nanos(second * 1_000_000_000)
}

/// A start finds one of its files closed. What it could read counts, and what it could not is read as soon as it can
/// be. The key store is asked for what is read, each time once.
#[test]
fn what_a_start_finds_closed_is_looked_at_again_until_it_is_read_and_costs_no_question() {
    let sealer = Arc::new(AskedSealer::default());
    let (store, _, root) = store("read-later", sealer.clone());
    let (table, identity) = (table(), identity());
    let epoch = AccountEpoch::new(3);
    store.store(CredentialRecord::Auth { epoch, identity: Some(&identity), edition: None, table: &table }).unwrap();
    let mut keys = ByokKeyTable::default();
    keys.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-byok"))).unwrap();
    store.store(CredentialRecord::ByokKeys(&keys)).unwrap();
    let pending = PkceChallengeState::new(
        String::from("n"),
        Redacted::new(String::from(VERIFIER)),
        UtcTimestamp::UNIX_EPOCH,
        None,
    )
    .unwrap();
    store.store(CredentialRecord::Pkce(&pending)).unwrap();
    let credentials = root.0.join("credentials");
    fs::write(credentials.join("codepuppy.env"), "EXA_API_KEY=exa\n").unwrap();
    let discovery =
        DiscoveredEndpoints::new("https://w.test", "https://p.test", "https://a.test", "https://c.test", None).unwrap();
    store.store_discovery(&discovery).unwrap();
    // What says that a sign-in is over is about none.
    let note = root.0.join("state").join("signed-out.json");
    fs::create_dir_all(note.parent().unwrap()).unwrap();
    fs::write(&note, b"").unwrap();
    let all = store.read_restored().restored;

    let nothing = RestoredAccount::default;
    let without_note = RestoredAccount { auth: None, over_before: Some(epoch.next()), ..all.clone() };
    // The file, what counts without it, what it brings, and how often the key store is asked for the one and the other.
    let cases = [
        (credentials.join("auth.json"), LayoutKey::Auth, RestoredAccount { auth: None, ..all.clone() }, 1, 1),
        (note, LayoutKey::Auth, without_note, 1, 1),
        (
            credentials.join("byok-keys.json"),
            LayoutKey::ByokKeys,
            RestoredAccount { byok: nothing().byok, ..all.clone() },
            1,
            1,
        ),
        (
            credentials.join("pkce.json"),
            LayoutKey::Pkce,
            RestoredAccount { pending_sign_in: None, ..all.clone() },
            2,
            0,
        ),
        (
            credentials.join("codepuppy.env"),
            LayoutKey::EnvFile,
            RestoredAccount { env_secrets: nothing().env_secrets, ..all.clone() },
            2,
            0,
        ),
        (
            root.0.join("cache").join("endpoints-discovered.json"),
            LayoutKey::DiscoveredEndpoints,
            RestoredAccount { discovery: None, ..all.clone() },
            2,
            0,
        ),
    ];
    for (file, key, meanwhile, first, later) in cases {
        let aside = root.0.join("aside");
        // A folder in its place cannot be read either, on any system.
        fs::rename(&file, &aside).unwrap();
        fs::create_dir(&file).unwrap();
        sealer.asked.store(0, Ordering::SeqCst);
        let mut looks = CredentialLook::new(store.clone());
        let mut look = looks.begins(at_second(0)).unwrap();
        assert!(looks.is_under_way() && looks.begins(at_second(60)).is_none(), "one at a time");
        looks.not_begun();
        assert!(looks.is_due(at_second(0)) && look.unreadable().is_empty());
        assert_eq!(look.run(at_second(0)), Some(meanwhile), "{}", file.display());
        for begun in [0, 5, 10, 15] {
            assert_eq!(
                (look.unreadable(), sealer.asked.load(Ordering::SeqCst)),
                (&[key][..], first),
                "{}",
                file.display()
            );
            assert_eq!(look.may_sign_in_soon(), key == LayoutKey::Auth && begun < 15);
            assert!(!look.is_due(at_second(begun + 4)) && look.is_due(at_second(begun + 5)));
            assert_eq!(look.run(at_second(begun + 5)), None);
        }
        fs::remove_dir(&file).unwrap();
        fs::rename(&aside, &file).unwrap();
        let found = look.run(at_second(25)).unwrap();
        assert_eq!((look.unreadable(), look.is_due(at_second(99)), look.may_sign_in_soon()), (&[][..], false, false));
        assert_eq!(sealer.asked.load(Ordering::SeqCst), first + later, "{}", file.display());
        let of_it = |restored: &RestoredAccount| match key {
            LayoutKey::Auth => RestoredAccount { auth: restored.auth.clone(), ..nothing() },
            LayoutKey::ByokKeys => RestoredAccount { byok: restored.byok.clone(), ..nothing() },
            LayoutKey::Pkce => RestoredAccount { pending_sign_in: restored.pending_sign_in.clone(), ..nothing() },
            LayoutKey::EnvFile => RestoredAccount { env_secrets: restored.env_secrets.clone(), ..nothing() },
            _ => RestoredAccount { discovery: restored.discovery.clone(), ..nothing() },
        };
        assert_eq!(found, of_it(&all), "{}: nothing else is read twice", file.display());
    }
}

/// What asks the key store did not start: nobody was asked, so it is tried again. What the key store refused is not, as
/// each time may be a question to the user.
#[test]
fn a_key_store_that_was_not_asked_is_asked_again_and_one_that_refused_is_not() {
    for (said, is_asked_again) in [(SealError::NotAsked, true), (SealError::Unavailable, false)] {
        let sealer = Arc::new(AskedSealer::default());
        let (store, _, _root) = store("not-asked", sealer.clone());
        let (table, identity) = (table(), identity());
        let epoch = AccountEpoch::new(3);
        store.store(CredentialRecord::Auth { epoch, identity: Some(&identity), edition: None, table: &table }).unwrap();
        sealer.refuses.lock().unwrap().push(said);
        let mut look = CredentialLook::new(store);
        assert_eq!(look.run(at_second(0)), Some(RestoredAccount::default()));
        assert_eq!((look.unreadable(), look.is_due(at_second(5))), (&[LayoutKey::Auth][..], is_asked_again));
        if is_asked_again {
            assert_eq!(look.run(at_second(5)).unwrap().auth.map(|auth| auth.identity), Some(identity));
        }
        assert_eq!(sealer.asked.load(Ordering::SeqCst), if is_asked_again { 2 } else { 1 });
    }
}

#[test]
fn base64_round_trips_every_length() {
    for length in 0..40u8 {
        let bytes: Vec<u8> = (0..length).map(|value| value.wrapping_mul(37)).collect();
        assert_eq!(decode_base64(&encode_base64(&bytes)), Some(bytes));
    }
    assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(decode_base64("Zg=="), Some(b"f".to_vec()));
    assert_eq!(decode_base64("Zg="), None);
}

/// The note lies elsewhere: a folder that lets nothing be removed takes no other file either.
#[test]
fn a_note_that_a_sign_in_is_over_goes_with_it_or_with_the_next_one() {
    let (store, _, root) = store("over", Arc::new(FlipSealer));
    let (table, identity) = (table(), identity());
    let sign_in = |epoch| {
        let epoch = AccountEpoch::new(epoch);
        let record = CredentialRecord::Auth { epoch, identity: Some(&identity), edition: None, table: &table };
        store.store(record).unwrap();
    };
    let noted = || store.read_restored().restored.over_before;
    sign_in(7);
    assert_eq!(noted(), None);
    store.note_sign_in_over(AccountEpoch::new(8)).unwrap();
    assert_eq!(noted(), Some(AccountEpoch::new(8)));
    let note = root.0.join("state").join("signed-out.json");
    let auth = Sha256Digest::hash_bytes(&fs::read(root.0.join("credentials").join("auth.json")).unwrap()).to_hex();
    assert_eq!(fs::read_to_string(&note).unwrap(), format!(r#"{{"auth":"{auth}","epoch":8,"v":1}}"#));
    store.clear(CredentialSlot::ByokKeys).unwrap();
    assert!(noted().is_some());
    sign_in(9);
    assert_eq!((noted(), note.exists()), (None, false));
    store.note_sign_in_over(AccountEpoch::new(10)).unwrap();
    store.clear(CredentialSlot::Auth).unwrap();
    assert_eq!((noted(), note.exists()), (None, false));
}

#[test]
fn an_unreadable_credential_noted_over_at_lower_or_equal_epoch_stays_ended_after_unlock_while_later_sign_in_restores() {
    use std::sync::atomic::AtomicBool;

    struct LockableSealer(AtomicBool);
    impl CredentialSealer for LockableSealer {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.seal(plaintext)
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.open(sealed)
        }
    }

    let sealer = Arc::new(LockableSealer(AtomicBool::new(true)));
    let (store, _, root) = store("locked-clear", sealer.clone());
    let (table, old_id) = (table(), identity());
    store
        .store(CredentialRecord::Auth {
            epoch: AccountEpoch::new(2),
            identity: Some(&old_id),
            edition: Some(Edition::Cn),
            table: &table,
        })
        .unwrap();

    // Key store locked: cold start cannot decrypt auth.json, clear notes epoch 2 over before crashing prior to unlinking auth.json.
    sealer.0.store(false, Ordering::SeqCst);
    let locked_read = store.read_restored();
    assert_eq!((locked_read.restored.auth, locked_read.unreadable), (None, vec![LayoutKey::Auth]));
    store.note_sign_in_over(AccountEpoch::new(2)).unwrap();
    assert!(root.0.join("credentials").join("auth.json").exists());

    // Key store unlocked: auth.json (epoch 2 == over_before 2) MUST be marked auth_is_over!
    sealer.0.store(true, Ordering::SeqCst);
    let unlocked_read = store.read_restored().restored;
    assert_eq!(
        (unlocked_read.auth.is_some(), unlocked_read.over_before, unlocked_read.auth_is_over),
        (true, Some(AccountEpoch::new(2)), true)
    );

    // A later active sign-in stored at epoch 2 (even if signed-out.json stayed on disk) is NOT covered by that old end.
    let old_note = fs::read(root.0.join("state").join("signed-out.json")).unwrap();
    let new_id = AccountIdentity {
        account_id: AccountId::new("acct-2").unwrap(),
        display_name: String::from("Bob"),
        masked_phone_or_email: String::from("b***@example.com"),
    };
    store
        .store(CredentialRecord::Auth {
            epoch: AccountEpoch::new(2),
            identity: Some(&new_id),
            edition: Some(Edition::Intl),
            table: &table,
        })
        .unwrap();
    fs::write(root.0.join("state").join("signed-out.json"), old_note).unwrap();
    let later_read = store.read_restored().restored;
    assert_eq!((later_read.auth.map(|a| a.identity), later_read.auth_is_over), (Some(new_id), false));
}

#[test]
fn an_unreadable_end_note_covers_only_what_lay_there_and_ended_sign_in_with_locked_keystore_is_signed_out() {
    use std::sync::atomic::AtomicBool;

    struct LockableSealer(AtomicBool);
    impl CredentialSealer for LockableSealer {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.seal(plaintext)
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.open(sealed)
        }
    }

    // 1. Item 8: Run 1 signs in A (epoch 2), signs out (epoch 3) while `auth.json` unlink fails (`note_sign_in_over(3)` runs unlocked);
    // Run 2 restarts with key store LOCKED -> `auth_is_over` is true and `unreadable` is empty ("signed out", not "unreadable").
    let sealer = Arc::new(LockableSealer(AtomicBool::new(true)));
    let (store_8, _, root_8) = store("locked-after-signout", sealer.clone());
    let (tbl, old_id) = (table(), identity());
    store_8
        .store(CredentialRecord::Auth {
            epoch: AccountEpoch::new(2),
            identity: Some(&old_id),
            edition: Some(Edition::Cn),
            table: &tbl,
        })
        .unwrap();
    store_8.note_sign_in_over(AccountEpoch::new(3)).unwrap();
    sealer.0.store(false, Ordering::SeqCst);
    let locked_report = store_8.read_restored();
    assert_eq!(
        (locked_report.restored.auth, locked_report.restored.auth_is_over, locked_report.unreadable),
        (None, true, Vec::<LayoutKey>::new()),
    );
    let _ = root_8;
}

/// The sign-in that was noted to be over is the one in the file that lay there: whether that could be read then, was
/// closed or could not even be seen, and however many sign-ins there were before it, which a start that cannot read it
/// does not know. One that is stored afterwards is none the note is about, should it stay.
#[test]
fn a_note_is_about_the_file_that_lay_there_and_never_about_a_sign_in_stored_after_it() {
    use std::process::Command;
    use std::sync::atomic::AtomicBool;

    fn chmod(mode: &str, path: &Path) {
        assert!(Command::new("/bin/chmod").arg(mode).arg(path).status().unwrap().success());
    }

    struct LockableSealer(AtomicBool);
    impl CredentialSealer for LockableSealer {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.seal(plaintext)
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            FlipSealer.open(sealed)
        }
    }

    let (tbl, old_id) = (table(), identity());
    let new_id = AccountIdentity {
        account_id: AccountId::new("acct-2").unwrap(),
        display_name: String::from("Bob"),
        masked_phone_or_email: String::from("b***@example.com"),
    };
    // How the file and its folder are as the note is written, and the epochs of what is stored, of the note and of what
    // is stored later.
    let closings = [("600", "700"), ("000", "700"), ("600", "000")];
    let epochs = [(1, 2, 3), (4, 2, 3), (4, 9, 3)];
    let orders = closings.into_iter().flat_map(|closed| epochs.map(|epochs| (closed, epochs)));
    for (at, ((file, folder), (stored, noted, later))) in orders.enumerate() {
        let sealer = Arc::new(LockableSealer(AtomicBool::new(true)));
        let (store, _, root) = store(&format!("noted-{at}"), sealer.clone());
        let auth_path = root.0.join("credentials").join("auth.json");
        let (credentials, state) = (root.0.join("credentials"), root.0.join("state"));
        let note_path = state.join("signed-out.json");
        let sign_in = |epoch, identity| {
            let epoch = AccountEpoch::new(epoch);
            let edition = Some(Edition::Cn);
            store.store(CredentialRecord::Auth { epoch, identity: Some(identity), edition, table: &tbl })
        };
        sign_in(stored, &old_id).unwrap();
        chmod(file, &auth_path);
        chmod(folder, &credentials);
        store.note_sign_in_over(AccountEpoch::new(noted)).unwrap();
        // As long as it is closed, and once it can be read again.
        let over = || {
            let report = store.read_restored();
            (report.restored.auth_is_over, report.unreadable.contains(&LayoutKey::Auth))
        };
        let while_closed = over();
        chmod("700", &credentials);
        chmod("600", &auth_path);
        let once_open = over();

        // Nothing can be removed or written in the folder of the note as somebody signs in.
        chmod("400", &note_path);
        chmod("500", &state);
        let signed_in = sign_in(later, &new_id);
        let unlocked = store.read_restored();
        sealer.0.store(false, Ordering::SeqCst);
        let locked = store.read_restored();
        // Before anything is asserted, so that the folder goes also when this fails.
        chmod("700", &state);
        chmod("600", &note_path);

        let order = format!("{file} {folder} {stored} {noted} {later}");
        assert!(signed_in.is_ok() && note_path.exists(), "{order}");
        assert_eq!([while_closed, once_open], [(true, false); 2], "{order}");
        let is_in = unlocked.restored.auth.map(|auth| auth.identity);
        assert_eq!((is_in.as_ref(), unlocked.restored.auth_is_over), (Some(&new_id), false), "{order}");
        assert_eq!(unlocked.unreadable, Vec::<LayoutKey>::new(), "{order}");
        assert_eq!((locked.restored.auth_is_over, locked.unreadable), (false, vec![LayoutKey::Auth]), "{order}");
    }
}

/// Whose keys were changed while another table could not be read stands beside the sealed keys, for whoever cannot open
/// those. It names nobody, and it is not there once there is one table again.
#[test]
fn a_table_beside_another_one_says_whose_keys_it_changed_and_names_nobody() {
    let (store, _, root) = store("changed", Arc::new(FlipSealer));
    let credentials = root.0.join("credentials");
    let relay = ServiceAt { provider: ProviderId::new("relay").unwrap(), address: String::from("https://a.test/v1") };
    let change = |keys: &mut ByokKeyTable| {
        keys.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-byok"))).unwrap();
        keys.set_service(relay.clone(), Redacted::new(String::from("sk-relay"))).unwrap();
        store.store(CredentialRecord::ByokKeys(keys)).unwrap();
    };
    let read = |name: &str| fs::read_to_string(credentials.join(name)).unwrap();
    let mut keys = ByokKeyTable::default();
    change(&mut keys);
    assert!(!read("byok-keys.json").contains("changed"));

    fs::write(credentials.join("byok-keys.json"), b"{").unwrap();
    let mut keys = store.read_keys().unwrap();
    change(&mut keys);
    let (name, bytes) = ("byok-keys.1.without.0.json", read("byok-keys.1.without.0.json"));
    let said: Value = serde_json::from_str(&bytes).unwrap();
    assert_eq!(said["changed"].as_array().map(Vec::len), Some(2), "{name}");
    assert!(["deepseek", "relay", "a.test", "sk-"].iter().all(|text| !bytes.contains(text)), "{bytes}");
    assert_eq!(decode_changed(bytes.as_bytes()), Some(keys.changed()));
}
