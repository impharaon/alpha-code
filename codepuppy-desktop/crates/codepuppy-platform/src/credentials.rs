//! Operating-system credential protection (ADR-052): the account domain's [`CredentialSealer`].
//!
//! One random 32-byte master key per data root lives in the operating system's key store (the
//! macOS keychain through `/usr/bin/security`, a DPAPI-protected file of the current Windows
//! user). Login credentials are sealed under it into a versioned authenticated envelope:
//!
//! ```text
//! "CPS" 0x01 | nonce (16 random bytes) | ciphertext | HMAC-SHA256 tag (32 bytes)
//! ```
//!
//! The encryption and MAC keys are derived from the master key with HMAC-SHA256; the keystream is
//! HMAC-SHA256 of the nonce and a block counter, and the tag covers header, nonce and ciphertext.
//! A truncated, re-versioned, tampered or foreign envelope fails closed with
//! [`SealError::Unreadable`]; opening never creates a key. The master key reaches the key-store
//! tool only on stdin, never in its arguments, and no error carries key material.

use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_account::{CredentialSealer, SealError};
use codepuppy_contracts::primitives::Redacted;

use crate::crypto::{
    SecretSource, constant_time_eq, decode_base64, decode_hex, encode_base64, encode_hex, hmac_sha256, sha256,
};
use crate::hardening::{restrict_file_to_owner, sync_directory};
use crate::subprocess::{RunError, ToolRun, run, windows_system_tool};

/// Bytes of a master key.
pub const MASTER_KEY_BYTES: usize = 32;
/// Header of a version 1 envelope.
const ENVELOPE_HEADER: [u8; 4] = [b'C', b'P', b'S', 0x01];
/// Random bytes per envelope.
const NONCE_BYTES: usize = 16;
/// Bytes of the authentication tag.
const TAG_BYTES: usize = 32;
const ENCRYPTION_KEY_INFO: &[u8] = b"codepuppy credential seal v1 encryption";
const MAC_KEY_INFO: &[u8] = b"codepuppy credential seal v1 authentication";
/// Longest service or account name a key-store label accepts.
const MAX_LABEL_BYTES: usize = 128;
/// Deadline of one key-store tool run.
const KEY_STORE_TIMEOUT: Duration = Duration::from_secs(30);
/// Exit status of `security` when the item is not in the keychain.
const SECURITY_ITEM_NOT_FOUND: i32 = 44;

/// A master key; only the sealer and the key store ever read it.
pub type MasterKey = Redacted<[u8; MASTER_KEY_BYTES]>;

/// Why a key-store label was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LabelError {
    #[error("a key-store label part must be 1 to 128 characters of [A-Za-z0-9._-] not starting with '-'")]
    Malformed,
}

/// Where a master key is filed: the keychain service and account, or the DPAPI file name.
/// Restricted to `[A-Za-z0-9._-]` so it can never be read as an option or break quoting.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyStoreLabel {
    service: String,
    account: String,
}

impl KeyStoreLabel {
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Result<Self, LabelError> {
        let service = service.into();
        let account = account.into();
        if label_part_ok(&service) && label_part_ok(&account) {
            Ok(Self { service, account })
        } else {
            Err(LabelError::Malformed)
        }
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn account(&self) -> &str {
        &self.account
    }
}

impl fmt::Debug for KeyStoreLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyStoreLabel({}/{})", self.service, self.account)
    }
}

fn label_part_ok(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= MAX_LABEL_BYTES
        && !part.starts_with('-')
        && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The operating system's store of master keys.
pub trait MasterKeyStore: Send + Sync {
    /// The key filed under `label`; `Ok(None)` when none is. Reading creates nothing.
    fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError>;
    /// The key filed under `label`, creating it from `source` when none is. A filed key is never
    /// replaced: of several callers that create one at once, all get the key filed first.
    fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError>;
}

/// Keys held in memory only, for headless tests and runs without a key store of their own.
#[derive(Debug, Default)]
pub struct InMemoryMasterKeyStore {
    keys: Mutex<std::collections::BTreeMap<KeyStoreLabel, MasterKey>>,
}

impl InMemoryMasterKeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Files `key` under `label`, replacing any key filed there.
    pub fn insert(&self, label: KeyStoreLabel, key: MasterKey) {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).insert(label, key);
    }

    /// Forgets the key filed under `label`.
    pub fn remove(&self, label: &KeyStoreLabel) {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).remove(label);
    }
}

impl MasterKeyStore for InMemoryMasterKeyStore {
    fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
        Ok(self.keys.lock().unwrap_or_else(PoisonError::into_inner).get(label).cloned())
    }

    fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = keys.get(label) {
            return Ok(key.clone());
        }
        let key = fresh_key(source)?;
        keys.insert(label.clone(), key.clone());
        Ok(key)
    }
}

fn fresh_key(source: &dyn SecretSource) -> Result<MasterKey, SealError> {
    let mut key = [0u8; MASTER_KEY_BYTES];
    source.fill(&mut key).map_err(|_| SealError::Unavailable)?;
    Ok(Redacted::new(key))
}

fn key_from_hex(text: &str) -> Option<MasterKey> {
    let bytes: [u8; MASTER_KEY_BYTES] = decode_hex(text.trim())?.try_into().ok()?;
    Some(Redacted::new(bytes))
}

/// How [`OsMasterKeyStore`] reaches the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OsKeyBackend {
    /// `/usr/bin/security` against `keychain`, or the user's default keychain when `None`.
    MacKeychain {
        tool: PathBuf,
        keychain: Option<PathBuf>,
    },
    /// DPAPI (current user) through Windows PowerShell; the protected blob is an owner-only file
    /// in `directory`.
    WindowsDpapi {
        tool: PathBuf,
        directory: PathBuf,
    },
    Unavailable,
}

/// The operating system's key store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsMasterKeyStore {
    backend: OsKeyBackend,
}

impl OsMasterKeyStore {
    /// The key store of this build's operating system. `keychain` selects an explicit keychain
    /// file on macOS (an isolated keychain never raises the login keychain's prompts);
    /// `dpapi_directory` is the owner-only directory of the DPAPI blob on Windows, supplied by the
    /// caller from the data-root layout. Other systems have no key store.
    pub fn for_host(keychain: Option<PathBuf>, dpapi_directory: Option<PathBuf>) -> Self {
        if cfg!(target_os = "macos") {
            Self::macos_keychain(keychain)
        } else if cfg!(target_os = "windows") {
            dpapi_directory.map_or_else(Self::unavailable, Self::windows_dpapi)
        } else {
            Self::unavailable()
        }
    }

    pub fn macos_keychain(keychain: Option<PathBuf>) -> Self {
        Self { backend: OsKeyBackend::MacKeychain { tool: PathBuf::from("/usr/bin/security"), keychain } }
    }

    pub fn windows_dpapi(directory: PathBuf) -> Self {
        let tool = windows_system_tool("WindowsPowerShell\\v1.0\\powershell.exe");
        Self { backend: OsKeyBackend::WindowsDpapi { tool, directory } }
    }

    pub const fn unavailable() -> Self {
        Self { backend: OsKeyBackend::Unavailable }
    }

    /// True when this store has an operating-system backend.
    pub const fn is_available(&self) -> bool {
        !matches!(self.backend, OsKeyBackend::Unavailable)
    }
}

impl MasterKeyStore for OsMasterKeyStore {
    fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
        match &self.backend {
            OsKeyBackend::MacKeychain { tool, keychain } => keychain_find(tool, keychain.as_deref(), label),
            OsKeyBackend::WindowsDpapi { tool, directory } => dpapi_load(tool, directory, label),
            OsKeyBackend::Unavailable => Err(SealError::Unavailable),
        }
    }

    fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
        if let Some(key) = self.load_key(label)? {
            return Ok(key);
        }
        let key = fresh_key(source)?;
        let filed = match &self.backend {
            OsKeyBackend::MacKeychain { tool, keychain } => keychain_add(tool, keychain.as_deref(), label, &key),
            OsKeyBackend::WindowsDpapi { tool, directory } => dpapi_store(tool, directory, label, &key),
            OsKeyBackend::Unavailable => Err(SealError::Unavailable),
        };
        // Whatever filing reported, the key to seal under is the one the store holds now: ours, or
        // that of another instance that filed first. None means nothing can be found again.
        match self.load_key(label)? {
            Some(stored) => Ok(stored),
            None => Err(filed.err().unwrap_or(SealError::Unavailable)),
        }
    }
}

/// What a key store is that gave no answer: where its tool did not start, nobody was asked.
fn unanswered(error: RunError) -> SealError {
    match error {
        RunError::Spawn(_) => SealError::NotAsked,
        RunError::TimedOut | RunError::Wait(_) => SealError::Unavailable,
    }
}

fn keychain_find(tool: &Path, keychain: Option<&Path>, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
    let mut args = vec![
        OsString::from("find-generic-password"),
        OsString::from("-s"),
        OsString::from(label.service()),
        OsString::from("-a"),
        OsString::from(label.account()),
        OsString::from("-w"),
    ];
    if let Some(keychain) = keychain {
        args.push(keychain.as_os_str().to_os_string());
    }
    let output = run(ToolRun { program: tool, args, stdin: Vec::new(), timeout: KEY_STORE_TIMEOUT, stdout_cap: 4096 })
        .map_err(unanswered)?;
    if output.status.code() == Some(SECURITY_ITEM_NOT_FOUND) {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(SealError::Unavailable);
    }
    let text = String::from_utf8(output.stdout).map_err(|_| SealError::Unreadable)?;
    key_from_hex(&text).map(Some).ok_or(SealError::Unreadable)
}

/// Files `key` as a new item. Without `-U` an item already filed under `label` stays as it is and
/// `security` fails with the duplicate-item status (45).
fn keychain_add(tool: &Path, keychain: Option<&Path>, label: &KeyStoreLabel, key: &MasterKey) -> Result<(), SealError> {
    // `security -i` reads its command from stdin, so the key never appears in any argument list.
    let mut line = format!(
        "add-generic-password -s \"{}\" -a \"{}\" -w \"{}\"",
        label.service(),
        label.account(),
        encode_hex(key.expose_secret())
    );
    if let Some(keychain) = keychain {
        let path = keychain.to_str().ok_or(SealError::Unavailable)?;
        if path.contains(['"', '\\', '\n', '\r']) {
            return Err(SealError::Unavailable);
        }
        line.push_str(&format!(" \"{path}\""));
    }
    line.push('\n');
    let output = run(ToolRun {
        program: tool,
        args: vec![OsString::from("-i")],
        stdin: line.into_bytes(),
        timeout: KEY_STORE_TIMEOUT,
        stdout_cap: 4096,
    })
    .map_err(unanswered)?;
    if output.status.success() { Ok(()) } else { Err(SealError::Unavailable) }
}

/// The DPAPI blob of `label`: `<service>.<account>.dpapi` in the caller's directory.
fn dpapi_blob_path(directory: &Path, label: &KeyStoreLabel) -> PathBuf {
    directory.join(format!("{}.{}.dpapi", label.service(), label.account()))
}

/// PowerShell that reads base64 from stdin, applies DPAPI for the current user and writes base64.
fn dpapi_script(protect: bool) -> String {
    let operation = if protect { "Protect" } else { "Unprotect" };
    format!(
        "$ErrorActionPreference='Stop';Add-Type -AssemblyName System.Security;\
         $in=[Convert]::FromBase64String([Console]::In.ReadToEnd().Trim());\
         $out=[System.Security.Cryptography.ProtectedData]::{operation}($in,$null,\
         [System.Security.Cryptography.DataProtectionScope]::CurrentUser);\
         [Console]::Out.Write([Convert]::ToBase64String($out))"
    )
}

fn dpapi_run(tool: &Path, protect: bool, input: &[u8]) -> Result<Vec<u8>, SealError> {
    let args = vec![
        OsString::from("-NoProfile"),
        OsString::from("-NonInteractive"),
        OsString::from("-Command"),
        OsString::from(dpapi_script(protect)),
    ];
    let output = run(ToolRun {
        program: tool,
        args,
        stdin: encode_base64(input).into_bytes(),
        timeout: KEY_STORE_TIMEOUT,
        stdout_cap: 64 * 1024,
    })
    .map_err(unanswered)?;
    if !output.status.success() {
        return Err(if protect { SealError::Unavailable } else { SealError::Unreadable });
    }
    let text = String::from_utf8(output.stdout).map_err(|_| SealError::Unreadable)?;
    decode_base64(text.trim()).ok_or(SealError::Unreadable)
}

fn dpapi_load(tool: &Path, directory: &Path, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
    let blob = match std::fs::read(dpapi_blob_path(directory, label)) {
        Ok(blob) => blob,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SealError::Unavailable),
    };
    let key: [u8; MASTER_KEY_BYTES] = dpapi_run(tool, false, &blob)?.try_into().map_err(|_| SealError::Unreadable)?;
    Ok(Some(Redacted::new(key)))
}

/// Files `key` as a new blob. The blob is written whole under a name of its own and then linked to
/// its final name, which fails when a blob is already filed there: a filed key is never replaced and
/// never seen half written. (A file system without links has no owner-only ACL either.)
fn dpapi_store(tool: &Path, directory: &Path, label: &KeyStoreLabel, key: &MasterKey) -> Result<(), SealError> {
    let blob = dpapi_run(tool, true, key.expose_secret())?;
    let target = dpapi_blob_path(directory, label);
    // Named after its content, so instances filing different keys never share a staging file.
    let staging = target.with_extension(format!("{}.tmp", sha256(&blob).to_hex()));
    let filed = write_owner_only(&staging, &blob).and_then(|()| std::fs::hard_link(&staging, &target));
    let _ = std::fs::remove_file(&staging);
    filed.and_then(|()| sync_directory(directory)).map_err(|_| SealError::Unavailable)
}

fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    restrict_file_to_owner(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// The account domain's key-store need, implemented over a [`MasterKeyStore`].
pub struct PlatformCredentialSealer {
    store: Arc<dyn MasterKeyStore>,
    label: KeyStoreLabel,
    source: Arc<dyn SecretSource>,
    purpose: Option<String>,
}

impl fmt::Debug for PlatformCredentialSealer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformCredentialSealer")
            .field("label", &self.label)
            .field("purpose", &self.purpose)
            .finish_non_exhaustive()
    }
}

impl PlatformCredentialSealer {
    pub fn new(store: Arc<dyn MasterKeyStore>, label: KeyStoreLabel, source: Arc<dyn SecretSource>) -> Self {
        Self { store, label, source, purpose: None }
    }

    /// Derives purpose-separated encryption and authentication keys from the filed master key so a
    /// value sealed for one purpose can never be opened for another, even under the same master key.
    pub fn with_purpose(mut self, purpose: impl Into<String>) -> Self {
        self.purpose = Some(purpose.into());
        self
    }
}

impl CredentialSealer for PlatformCredentialSealer {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        let key = self.store.load_or_create_key(&self.label, self.source.as_ref())?;
        let mut nonce = [0u8; NONCE_BYTES];
        self.source.fill(&mut nonce).map_err(|_| SealError::Unavailable)?;
        Ok(seal_with_key(&key, self.purpose.as_deref(), &nonce, plaintext))
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        // A missing key cannot open anything; it is never created on the read path.
        let key = self.store.load_key(&self.label)?.ok_or(SealError::Unreadable)?;
        open_with_key(&key, self.purpose.as_deref(), sealed)
    }

    fn open_many(&self, sealed: &[Vec<u8>]) -> Result<Vec<Result<Vec<u8>, SealError>>, SealError> {
        if sealed.is_empty() {
            return Ok(Vec::new());
        }
        let Some(key) = self.store.load_key(&self.label)? else {
            return Ok(vec![Err(SealError::Unreadable); sealed.len()]);
        };
        Ok(sealed.iter().map(|bytes| open_with_key(&key, self.purpose.as_deref(), bytes)).collect())
    }
}

struct DerivedKeys {
    encryption: [u8; 32],
    mac: [u8; 32],
}

fn derive(key: &MasterKey, purpose: Option<&str>) -> DerivedKeys {
    let derive_one = |info: &[u8]| match purpose {
        None => hmac_sha256(key.expose_secret(), &[info]),
        Some(purpose) => hmac_sha256(key.expose_secret(), &[info, b"\0", purpose.as_bytes()]),
    };
    DerivedKeys { encryption: derive_one(ENCRYPTION_KEY_INFO), mac: derive_one(MAC_KEY_INFO) }
}

/// XORs `data` with the keystream of `nonce`: block `i` is HMAC-SHA256(key, nonce || i_be64).
fn apply_keystream(encryption_key: &[u8; 32], nonce: &[u8], data: &mut [u8]) {
    for (counter, block) in (0u64..).zip(data.chunks_mut(32)) {
        let stream = hmac_sha256(encryption_key, &[nonce, &counter.to_be_bytes()]);
        for (byte, mask) in block.iter_mut().zip(stream) {
            *byte ^= mask;
        }
    }
}

fn seal_with_key(key: &MasterKey, purpose: Option<&str>, nonce: &[u8; NONCE_BYTES], plaintext: &[u8]) -> Vec<u8> {
    let keys = derive(key, purpose);
    let mut out = Vec::with_capacity(ENVELOPE_HEADER.len() + NONCE_BYTES + plaintext.len() + TAG_BYTES);
    out.extend_from_slice(&ENVELOPE_HEADER);
    out.extend_from_slice(nonce);
    let body_start = out.len();
    out.extend_from_slice(plaintext);
    apply_keystream(&keys.encryption, nonce, &mut out[body_start..]);
    let tag = hmac_sha256(&keys.mac, &[&out]);
    out.extend_from_slice(&tag);
    out
}

fn open_with_key(key: &MasterKey, purpose: Option<&str>, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
    let minimum = ENVELOPE_HEADER.len() + NONCE_BYTES + TAG_BYTES;
    if sealed.len() < minimum {
        return Err(SealError::Unreadable);
    }
    let (authenticated, tag) = sealed.split_at(sealed.len() - TAG_BYTES);
    let (header, rest) = authenticated.split_at(ENVELOPE_HEADER.len());
    if header != ENVELOPE_HEADER {
        return Err(SealError::Unreadable);
    }
    let keys = derive(key, purpose);
    if !constant_time_eq(&hmac_sha256(&keys.mac, &[authenticated]), tag) {
        return Err(SealError::Unreadable);
    }
    let (nonce, ciphertext) = rest.split_at(NONCE_BYTES);
    let mut plaintext = ciphertext.to_vec();
    apply_keystream(&keys.encryption, nonce, &mut plaintext);
    Ok(plaintext)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
