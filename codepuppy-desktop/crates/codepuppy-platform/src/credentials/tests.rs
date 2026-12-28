use std::io;
use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::json;

use super::*;

/// Deterministic, never-repeating test bytes.
#[derive(Debug, Default)]
struct CountingSource {
    next: AtomicU8,
}

impl SecretSource for CountingSource {
    fn fill(&self, out: &mut [u8]) -> io::Result<()> {
        for byte in out {
            *byte = self.next.fetch_add(1, Ordering::Relaxed).wrapping_mul(31).wrapping_add(7);
        }
        Ok(())
    }
}

struct BrokenSource;

impl SecretSource for BrokenSource {
    fn fill(&self, _out: &mut [u8]) -> io::Result<()> {
        Err(io::Error::other("no entropy"))
    }
}

fn label() -> KeyStoreLabel {
    KeyStoreLabel::new("com.tide.codepuppy.test", "master-key").unwrap()
}

fn sealer(store: Arc<dyn MasterKeyStore>) -> PlatformCredentialSealer {
    PlatformCredentialSealer::new(store, label(), Arc::new(CountingSource::default()))
}

fn auth_payload() -> Vec<u8> {
    // The shape `codepuppy-storage` seals for the auth slot.
    serde_json::to_vec(&json!({
        "epoch": 3,
        "identity": { "account_id": "acct_1", "display_name": "a@example.com", "contact": "a@example.com" },
        "edition": "intl",
        "refresh_token": "refresh-secret-1",
        "tokens": [{ "purpose": "model.invoke", "access_token": "access-secret-1", "expires_at_ms": 1_000 }],
    }))
    .unwrap()
}

fn byok_payload() -> Vec<u8> {
    serde_json::to_vec(&json!({ "keys": { "openai": "sk-byok-secret" } })).unwrap()
}

#[test]
fn auth_and_byok_records_round_trip_and_never_appear_in_the_sealed_bytes() {
    let sealer = sealer(Arc::new(InMemoryMasterKeyStore::new()));
    for (payload, secret) in [(auth_payload(), &b"refresh-secret-1"[..]), (byok_payload(), &b"sk-byok-secret"[..])] {
        let sealed = sealer.seal(&payload).unwrap();
        assert_eq!(&sealed[..4], &ENVELOPE_HEADER);
        assert_eq!(sealed.len(), 4 + NONCE_BYTES + payload.len() + TAG_BYTES);
        assert!(!sealed.windows(secret.len()).any(|window| window == secret), "the secret is encrypted");
        assert_eq!(sealer.open(&sealed).unwrap(), payload);
    }
}

#[test]
fn every_seal_uses_a_fresh_nonce() {
    let sealer = sealer(Arc::new(InMemoryMasterKeyStore::new()));
    let first = sealer.seal(b"same").unwrap();
    let second = sealer.seal(b"same").unwrap();
    assert_ne!(first, second);
    assert_eq!(sealer.open(&first).unwrap(), b"same");
    assert_eq!(sealer.open(&second).unwrap(), b"same");
    assert_eq!(sealer.open(&sealer.seal(b"").unwrap()).unwrap(), b"", "an empty record seals too");
}

#[test]
fn a_tampered_truncated_reversioned_or_foreign_envelope_fails_closed() {
    let store = Arc::new(InMemoryMasterKeyStore::new());
    let sealer = sealer(store.clone());
    let sealed = sealer.seal(&auth_payload()).unwrap();
    for index in [0, 3, 4, 4 + NONCE_BYTES, sealed.len() / 2, sealed.len() - 1] {
        let mut tampered = sealed.clone();
        tampered[index] ^= 0x01;
        assert_eq!(sealer.open(&tampered), Err(SealError::Unreadable), "byte {index} flipped");
    }
    for length in [0, 3, 4 + NONCE_BYTES + TAG_BYTES - 1, sealed.len() - 1] {
        assert_eq!(sealer.open(&sealed[..length]), Err(SealError::Unreadable), "truncated to {length}");
    }
    let mut extended = sealed.clone();
    extended.push(0);
    assert_eq!(sealer.open(&extended), Err(SealError::Unreadable));
    let mut v2 = sealed.clone();
    v2[3] = 0x02;
    assert_eq!(sealer.open(&v2), Err(SealError::Unreadable), "an unknown version is refused");

    // Another master key (the store was reset): the same bytes no longer authenticate.
    store.insert(label(), Redacted::new([0x55; MASTER_KEY_BYTES]));
    assert_eq!(sealer.open(&sealed), Err(SealError::Unreadable));
}

#[test]
fn opening_without_a_key_creates_none_and_reports_unreadable() {
    let store = Arc::new(InMemoryMasterKeyStore::new());
    let sealed = sealer(Arc::new(InMemoryMasterKeyStore::new())).seal(b"elsewhere").unwrap();
    let reader = sealer(store.clone());
    assert_eq!(reader.open(&sealed), Err(SealError::Unreadable));
    assert_eq!(store.load_key(&label()).unwrap(), None, "the read path never creates a key");
}

#[test]
fn without_a_key_store_or_entropy_nothing_is_sealed() {
    let unavailable = sealer(Arc::new(OsMasterKeyStore::unavailable()));
    assert_eq!(unavailable.seal(b"x"), Err(SealError::Unavailable));
    assert_eq!(unavailable.open(b"x"), Err(SealError::Unavailable));
    // What asks it cannot be started: nobody was asked, and another try may do better.
    let tool = std::env::temp_dir().join("cp-no-such-key-store");
    let unasked = sealer(Arc::new(OsMasterKeyStore { backend: OsKeyBackend::MacKeychain { tool, keychain: None } }));
    assert_eq!((unasked.seal(b"x"), unasked.open(b"x")), (Err(SealError::NotAsked), Err(SealError::NotAsked)));
    let no_entropy =
        PlatformCredentialSealer::new(Arc::new(InMemoryMasterKeyStore::new()), label(), Arc::new(BrokenSource));
    assert_eq!(no_entropy.seal(b"x"), Err(SealError::Unavailable));
    assert!(!OsMasterKeyStore::unavailable().is_available());
}

#[test]
fn purposes_derive_distinct_keys_and_separate_labels_outlive_each_other() {
    let store = Arc::new(InMemoryMasterKeyStore::new());
    // Same master key, different purposes: neither opens the other's ciphertext.
    let account_same_key = sealer(store.clone());
    let package_same_key = sealer(store.clone()).with_purpose("package-secrets");
    let wallet_same_key = sealer(store.clone()).with_purpose("wallet-session");

    let account_sealed = account_same_key.seal(&auth_payload()).unwrap();
    let package_sealed = package_same_key.seal(b"FAKE-plugin-secret").unwrap();
    let wallet_sealed = wallet_same_key.seal(b"FAKE-wallet-cookie").unwrap();

    assert_eq!(account_same_key.open(&account_sealed).unwrap(), auth_payload());
    assert_eq!(package_same_key.open(&package_sealed).unwrap(), b"FAKE-plugin-secret");
    assert_eq!(wallet_same_key.open(&wallet_sealed).unwrap(), b"FAKE-wallet-cookie");

    assert_eq!(package_same_key.open(&account_sealed), Err(SealError::Unreadable));
    assert_eq!(account_same_key.open(&package_sealed), Err(SealError::Unreadable));
    assert_eq!(wallet_same_key.open(&package_sealed), Err(SealError::Unreadable));
    assert_eq!(package_same_key.open(&wallet_sealed), Err(SealError::Unreadable));

    // Separate KeyStoreLabels (production layout): revoking the account's master key does not
    // touch the package sealer's key or its sealed values.
    let pkg_label = KeyStoreLabel::new(label().service(), "master-key.packages").unwrap();
    let pkg_sealer =
        PlatformCredentialSealer::new(store.clone(), pkg_label.clone(), Arc::new(CountingSource::default()))
            .with_purpose("package-secrets");
    let pkg_value = pkg_sealer.seal(b"FAKE-plugin-independent").unwrap();
    store.remove(&label());
    assert_eq!(account_same_key.open(&account_sealed), Err(SealError::Unreadable), "account key is gone");
    assert_eq!(
        pkg_sealer.open(&pkg_value).unwrap(),
        b"FAKE-plugin-independent",
        "package key survives account master-key loss"
    );
    assert!(store.load_key(&pkg_label).unwrap().is_some());
}

#[test]
fn open_many_fetches_the_master_key_once_and_distinguishes_unavailable_from_unreadable() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct CountingStore {
        inner: InMemoryMasterKeyStore,
        loads: AtomicUsize,
        unavailable: AtomicBool,
    }

    impl MasterKeyStore for CountingStore {
        fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            if self.unavailable.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            self.inner.load_key(label)
        }

        fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
            self.inner.load_or_create_key(label, source)
        }
    }

    let store = Arc::new(CountingStore {
        inner: InMemoryMasterKeyStore::new(),
        loads: AtomicUsize::new(0),
        unavailable: AtomicBool::new(false),
    });
    let sealer = PlatformCredentialSealer::new(store.clone(), label(), Arc::new(CountingSource::default()))
        .with_purpose("package-secrets");
    let other_purpose = PlatformCredentialSealer::new(store.clone(), label(), Arc::new(CountingSource::default()))
        .with_purpose("other");
    let a = sealer.seal(b"alpha").unwrap();
    let b = sealer.seal(b"beta").unwrap();
    let foreign = other_purpose.seal(b"gamma").unwrap();

    // Empty batch never touches the key store.
    assert_eq!(sealer.open_many(&[]).unwrap(), Vec::<Result<Vec<u8>, SealError>>::new());
    assert_eq!(store.loads.load(Ordering::SeqCst), 0);

    // Multi-item batch loads the master key exactly once and reports per-item unreadable failures.
    let results = sealer.open_many(&[a.clone(), foreign, b.clone()]).unwrap();
    assert_eq!(store.loads.load(Ordering::SeqCst), 1);
    assert_eq!(results, vec![Ok(b"alpha".to_vec()), Err(SealError::Unreadable), Ok(b"beta".to_vec())]);

    // Key-store outage surfaces as Err(SealError::Unavailable) after one attempt.
    store.unavailable.store(true, Ordering::SeqCst);
    assert_eq!(sealer.open_many(&[a, b]), Err(SealError::Unavailable));
    assert_eq!(store.loads.load(Ordering::SeqCst), 2);
}

#[test]
fn labels_refuse_option_like_or_quoting_characters() {
    assert!(KeyStoreLabel::new("com.tide.codepuppy", "master_key-1").is_ok());
    for (service, account) in [("", "a"), ("-s", "a"), ("svc", "a b"), ("svc", "a\"b"), ("svc", "a\nb"), ("svc", "ü")]
    {
        assert_eq!(KeyStoreLabel::new(service, account), Err(LabelError::Malformed), "{service:?}/{account:?}");
    }
    assert_eq!(KeyStoreLabel::new("s".repeat(129), "a"), Err(LabelError::Malformed));
    assert_eq!(format!("{:?}", label()), "KeyStoreLabel(com.tide.codepuppy.test/master-key)");
}

#[test]
fn the_dpapi_script_reads_and_writes_only_base64_on_the_standard_streams() {
    let protect = dpapi_script(true);
    assert!(protect.contains("::Protect($in,$null,"));
    assert!(protect.contains("DataProtectionScope]::CurrentUser"));
    assert!(dpapi_script(false).contains("::Unprotect("));
    assert_eq!(
        dpapi_blob_path(Path::new("/root/keys"), &label()),
        Path::new("/root/keys/com.tide.codepuppy.test.master-key.dpapi")
    );
}

#[cfg(unix)]
mod fake_keychain {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in for `/usr/bin/security`: logs its arguments, keeps the key `-i` receives on stdin
    /// and prints it for `find-generic-password` (exit 44 when there is none).
    fn fake_security(dir: &Path) -> PathBuf {
        let script = dir.join("security");
        let body = format!(
            "#!/bin/sh\n\
             echo \"$@\" >> '{log}'\n\
             if [ \"$1\" = \"-i\" ]; then\n\
               read -r line\n\
               printf '%s' \"$line\" | sed -n 's/.*-w \"\\([0-9a-f]*\\)\".*/\\1/p' > '{state}'\n\
               exit 0\n\
             fi\n\
             if [ -s '{state}' ]; then cat '{state}'; echo; exit 0; fi\n\
             exit 44\n",
            log = dir.join("argv.log").display(),
            state = dir.join("state").display(),
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        script
    }

    #[test]
    fn the_master_key_reaches_the_keychain_on_stdin_only_and_is_read_back() {
        let dir = std::env::temp_dir().join(format!("cp-fake-keychain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tool = fake_security(&dir);
        let store = OsMasterKeyStore {
            backend: OsKeyBackend::MacKeychain { tool, keychain: Some(dir.join("isolated.keychain-db")) },
        };
        assert_eq!(store.load_key(&label()).unwrap(), None, "exit 44 is an absent key");
        let key = store.load_or_create_key(&label(), &CountingSource::default()).unwrap();
        let again = store.load_or_create_key(&label(), &CountingSource::default()).unwrap();
        assert_eq!(key, again, "an existing key is reused");

        let argv = std::fs::read_to_string(dir.join("argv.log")).unwrap();
        assert!(!argv.contains(&encode_hex(key.expose_secret())), "the key never appears in an argument list");
        assert!(argv.contains("find-generic-password -s com.tide.codepuppy.test -a master-key -w"));
        assert!(argv.contains("isolated.keychain-db"), "the explicit keychain is always named");

        let sealer = PlatformCredentialSealer::new(Arc::new(store), label(), Arc::new(CountingSource::default()));
        let sealed = sealer.seal(&byok_payload()).unwrap();
        assert_eq!(sealer.open(&sealed).unwrap(), byok_payload());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_keychain_that_keeps_nothing_is_not_used_for_sealing() {
        let dir = std::env::temp_dir().join(format!("cp-fake-keychain-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("security");
        // Accepts every add and never finds anything.
        std::fs::write(&script, "#!/bin/sh\ncat > /dev/null\n[ \"$1\" = \"-i\" ] && exit 0\nexit 44\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = OsMasterKeyStore { backend: OsKeyBackend::MacKeychain { tool: script, keychain: None } };
        assert_eq!(store.load_or_create_key(&label(), &CountingSource::default()), Err(SealError::Unavailable));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Two application instances that both find no key and then both file one.
#[cfg(unix)]
mod first_writer_wins {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Barrier;

    use super::*;

    /// Hands out `byte` only once both racers have asked for a new key, so both have already
    /// missed the lookup.
    struct Racer {
        both_missed: Arc<Barrier>,
        byte: u8,
    }

    impl SecretSource for Racer {
        fn fill(&self, out: &mut [u8]) -> io::Result<()> {
            self.both_missed.wait();
            out.fill(self.byte);
            Ok(())
        }
    }

    /// Races two `load_or_create_key` calls and checks both hold the one key that stayed filed. Then
    /// `file_late` files another key directly, as an instance that lost the race by far does.
    fn race(store: &OsMasterKeyStore, file_late: impl Fn(&MasterKey) -> Result<(), SealError>) {
        assert_eq!(store.load_key(&label()).unwrap(), None);
        let both_missed = Arc::new(Barrier::new(2));
        let keys: Vec<Result<MasterKey, SealError>> = std::thread::scope(|scope| {
            let racers: Vec<_> = [0x11, 0x22]
                .map(|byte| Racer { both_missed: Arc::clone(&both_missed), byte })
                .into_iter()
                .map(|racer| scope.spawn(move || store.load_or_create_key(&label(), &racer)))
                .collect();
            racers.into_iter().map(|racer| racer.join().unwrap()).collect()
        });
        let filed = store.load_key(&label()).unwrap().expect("a key is filed");
        assert_eq!(keys, [Ok(filed.clone()), Ok(filed.clone())], "both hold the key filed first");
        assert_eq!(file_late(&Redacted::new([0x33; MASTER_KEY_BYTES])), Err(SealError::Unavailable));
        assert_eq!(store.load_or_create_key(&label(), &BrokenSource).unwrap(), filed, "and it is never replaced");
    }

    fn tool(dir: &Path, body: &str) -> PathBuf {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let script = dir.join("tool");
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        script
    }

    #[test]
    fn in_the_keychain() {
        let dir = std::env::temp_dir().join(format!("cp-keychain-race-{}", std::process::id()));
        // As `security` does: `-U` replaces an existing item, without it a duplicate exits 45.
        let body = format!(
            "#!/bin/sh\n\
             state='{state}'\n\
             if [ \"$1\" = \"-i\" ]; then\n\
               read -r line\n\
               printf '%s' \"$line\" | sed -n 's/.*-w \"\\([0-9a-f]*\\)\".*/\\1/p' > \"$state.$$\"\n\
               case \"$line\" in *' -U '*) mv -f \"$state.$$\" \"$state\"; echo replaced >> \"$state.log\"; exit 0;; esac\n\
               if ln \"$state.$$\" \"$state\" 2>/dev/null; then echo filed >> \"$state.log\"; exit 0; fi\n\
               echo duplicate >> \"$state.log\"\n\
               exit 45\n\
             fi\n\
             if [ -s \"$state\" ]; then cat \"$state\"; echo; exit 0; fi\n\
             exit 44\n",
            state = dir.join("state").display(),
        );
        let tool = tool(&dir, &body);
        let store = OsMasterKeyStore { backend: OsKeyBackend::MacKeychain { tool: tool.clone(), keychain: None } };
        race(&store, |late| keychain_add(&tool, None, &label(), late));
        let mut log: Vec<String> =
            std::fs::read_to_string(dir.join("state.log")).unwrap().lines().map(str::to_owned).collect();
        log.sort();
        assert_eq!(log, ["duplicate", "duplicate", "filed"], "one item is filed, none is replaced");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn in_the_dpapi_directory() {
        let dir = std::env::temp_dir().join(format!("cp-dpapi-race-{}", std::process::id()));
        // Stands in for DPAPI: the "protected" blob is the key itself.
        let tool = tool(&dir, "#!/bin/sh\ncat\n");
        let directory = dir.join("keys");
        std::fs::create_dir(&directory).unwrap();
        let backend = OsKeyBackend::WindowsDpapi { tool: tool.clone(), directory: directory.clone() };
        race(&OsMasterKeyStore { backend }, |late| dpapi_store(&tool, &directory, &label(), late));
        let left: Vec<_> = std::fs::read_dir(&directory).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(left, [dpapi_blob_path(&directory, &label())], "no staging file is left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// The real `/usr/bin/security` on a keychain file of the test's own, never the login keychain.
#[cfg(target_os = "macos")]
mod real_keychain {
    use std::process::{Command, Output};

    use super::*;

    const SECURITY: &str = "/usr/bin/security";

    /// A keychain file with a random password, gone when dropped. It never locks by itself, so nothing
    /// asks for the password. The commands that make and delete it run in a home of their own, where
    /// `security` would record a search list or a default keychain.
    struct ThrowawayKeychain {
        folder: PathBuf,
        file: PathBuf,
    }

    impl ThrowawayKeychain {
        fn create() -> Self {
            let mut random = [0u8; 32];
            crate::OsSecretSource.fill(&mut random).unwrap();
            let (name, password) = (encode_hex(&random[..8]), encode_hex(&random[8..]));
            let folder = std::env::temp_dir().join(format!("cp-real-keychain-{name}"));
            std::fs::create_dir(&folder).unwrap();
            let keychain = Self { file: folder.join("isolated.keychain-db"), folder };
            keychain.succeed(&["create-keychain", "-p", &password]);
            keychain.succeed(&["set-keychain-settings"]);
            keychain
        }

        /// Runs `security <arguments> <this keychain>`.
        fn security(&self, arguments: &[&str]) -> Output {
            let mut command = Command::new(SECURITY);
            command.env_clear().env("HOME", &self.folder).env("CFFIXED_USER_HOME", &self.folder);
            command.args(arguments).arg(&self.file).output().unwrap()
        }

        fn succeed(&self, arguments: &[&str]) {
            let output = self.security(arguments);
            assert!(output.status.success(), "{}: {}", arguments[0], String::from_utf8_lossy(&output.stderr));
        }

        fn store(&self) -> OsMasterKeyStore {
            OsMasterKeyStore::macos_keychain(Some(self.file.clone()))
        }

        fn sealer(&self, account: &str) -> PlatformCredentialSealer {
            let label = KeyStoreLabel::new(label().service(), account).unwrap();
            PlatformCredentialSealer::new(Arc::new(self.store()), label, Arc::new(crate::OsSecretSource))
        }
    }

    impl Drop for ThrowawayKeychain {
        fn drop(&mut self) {
            let _ = self.security(&["delete-keychain"]);
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    /// AC-13: a sign-in and a key of the user's own come back from the keychain as they were sealed.
    /// Another account's key, a changed byte and a revoked key open nothing, and reading files no key.
    #[test]
    fn a_credential_opens_only_with_its_own_filed_key() {
        let keychain = ThrowawayKeychain::create();
        let store = keychain.store();
        assert_eq!(store.load_key(&label()).unwrap(), None);

        let sealer = keychain.sealer(label().account());
        let sealed = sealer.seal(&auth_payload()).unwrap();
        let filed = store.load_key(&label()).unwrap().expect("sealing filed a key");
        // As after a restart: another sealer on the same keychain.
        assert_eq!(keychain.sealer(label().account()).open(&sealed).unwrap(), auth_payload());
        assert_eq!(sealer.open(&sealer.seal(&byok_payload()).unwrap()).unwrap(), byok_payload());

        // An instance that files its own key late is refused, and the first key stays.
        let late = Redacted::new([0x33; MASTER_KEY_BYTES]);
        let filing = keychain_add(Path::new(SECURITY), Some(&keychain.file), &label(), &late);
        assert_eq!(filing, Err(SealError::Unavailable));
        assert_eq!(store.load_key(&label()).unwrap(), Some(filed));

        let other = keychain.sealer("other-account");
        assert_eq!(other.open(&sealed), Err(SealError::Unreadable), "this account has no key");
        let of_other = other.seal(&byok_payload()).unwrap();
        assert_eq!(other.open(&sealed), Err(SealError::Unreadable), "nor does its own key open it");
        assert_eq!(sealer.open(&of_other), Err(SealError::Unreadable));
        let mut tampered = sealed.clone();
        tampered[ENVELOPE_HEADER.len() + NONCE_BYTES] ^= 0x01;
        assert_eq!(sealer.open(&tampered), Err(SealError::Unreadable));

        keychain.succeed(&["delete-generic-password", "-s", label().service(), "-a", label().account()]);
        assert_eq!(sealer.open(&sealed), Err(SealError::Unreadable), "the key is revoked");
        assert_eq!(store.load_key(&label()).unwrap(), None, "reading files no key");
        assert_eq!(other.open(&of_other).unwrap(), byok_payload(), "the other account keeps its key");
        let renewed = sealer.seal(&auth_payload()).unwrap();
        assert_eq!(sealer.open(&renewed).unwrap(), auth_payload());
        assert_eq!(sealer.open(&sealed), Err(SealError::Unreadable), "a new key does not bring the old one back");

        // Independent package-secrets label and purpose in the isolated throwaway keychain:
        // losing the account master key leaves plugin keys intact, and neither opens the other.
        let pkg_account = format!("{}.packages", label().account());
        let pkg_sealer = keychain.sealer(&pkg_account).with_purpose("package-secrets");
        let pkg_sealed = pkg_sealer.seal(b"FAKE-plugin-token").unwrap();
        assert_eq!(sealer.open(&pkg_sealed), Err(SealError::Unreadable));
        assert_eq!(pkg_sealer.open(&renewed), Err(SealError::Unreadable));
        keychain.succeed(&["delete-generic-password", "-s", label().service(), "-a", label().account()]);
        assert_eq!(sealer.open(&renewed), Err(SealError::Unreadable));
        assert_eq!(pkg_sealer.open(&pkg_sealed).unwrap(), b"FAKE-plugin-token");
    }

    /// What `security <question>` says of the keychains of whoever runs the tests: it names no file on purpose
    /// and only reads. A user without a default keychain has no answer to the second; any other failure is one.
    fn asked_of_the_user(question: &str) -> Result<String, String> {
        let answer = Command::new(SECURITY).arg(question).output().unwrap();
        let complaint = String::from_utf8_lossy(&answer.stderr).into_owned();
        let nothing = question == "default-keychain" && complaint.contains("A default keychain could not be found.");
        if answer.status.success() || nothing {
            return Ok(String::from_utf8_lossy(&answer.stdout).into_owned());
        }
        Err(format!("{question}: {}: {complaint}", answer.status))
    }

    /// The user's search list and default keychain never name the file, and nothing is left of it.
    #[test]
    fn a_keychain_of_its_own_is_unknown_to_the_user_and_leaves_nothing() {
        let keychain = ThrowawayKeychain::create();
        let sealer = keychain.sealer(label().account());
        let sealed = sealer.seal(&byok_payload()).unwrap();
        for question in ["list-keychains", "default-keychain"] {
            let named = asked_of_the_user(question).unwrap();
            assert!(!named.contains("isolated.keychain-db"), "{question}: {named}");
        }
        assert!(asked_of_the_user("no-such-question").is_err(), "a failed question is not an answer");
        let folder = keychain.folder.clone();
        assert!(keychain.file.is_file());
        drop(keychain);
        assert!(!folder.exists());
        assert_eq!(sealer.open(&sealed), Err(SealError::Unreadable), "its key went with it");
        assert!(!folder.exists(), "and reading brings no keychain back");
    }
}
