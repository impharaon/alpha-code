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
    let no_entropy =
        PlatformCredentialSealer::new(Arc::new(InMemoryMasterKeyStore::new()), label(), Arc::new(BrokenSource));
    assert_eq!(no_entropy.seal(b"x"), Err(SealError::Unavailable));
    assert!(!OsMasterKeyStore::unavailable().is_available());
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

/// Exercises the real `/usr/bin/security` against a throwaway keychain file, never the login
/// keychain. Ignored by default: run with `cargo test -p codepuppy-platform -- --ignored`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "touches the macOS keychain subsystem with an isolated keychain file"]
fn the_real_keychain_round_trips_with_an_isolated_keychain_file() {
    let dir = std::env::temp_dir().join(format!("cp-real-keychain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let keychain = dir.join("isolated.keychain-db");
    let created = std::process::Command::new("/usr/bin/security")
        .args(["create-keychain", "-p", "codepuppy-test-only"])
        .arg(&keychain)
        .status()
        .unwrap();
    assert!(created.success());
    let store = OsMasterKeyStore::macos_keychain(Some(keychain.clone()));
    assert_eq!(store.load_key(&label()).unwrap(), None);
    let sealer = PlatformCredentialSealer::new(Arc::new(store.clone()), label(), Arc::new(crate::OsSecretSource));
    let sealed = sealer.seal(&auth_payload()).unwrap();
    assert_eq!(sealer.open(&sealed).unwrap(), auth_payload());
    // A second instance that files its own key late is refused, and the first key stays.
    let filed = store.load_key(&label()).unwrap().expect("sealing filed a key");
    let late = Redacted::new([0x33; MASTER_KEY_BYTES]);
    let tool = Path::new("/usr/bin/security");
    assert_eq!(keychain_add(tool, Some(&keychain), &label(), &late), Err(SealError::Unavailable));
    assert_eq!(store.load_key(&label()).unwrap(), Some(filed));
    let _ = std::process::Command::new("/usr/bin/security").arg("delete-keychain").arg(&keychain).status();
    std::fs::remove_dir_all(&dir).unwrap();
}
