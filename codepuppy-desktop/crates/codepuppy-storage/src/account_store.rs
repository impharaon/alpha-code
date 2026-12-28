//! File-backed implementation of the account domain's credential ports for one channel data root.
//!
//! - `Auth` and `ByokKeys` are login credentials: they are written only as a sealed envelope
//!   `{"v":1,"enc":"<base64>"}` produced by the operating-system key store (ADR-052). Without a
//!   key store the write is refused, so a sign-in lives in memory only for this run and a BYOK
//!   edit is refused; plaintext login credentials are never written. Beside `enc` stands what must be
//!   known where nobody can open it: the epoch of a sign-in, and whose keys a table changed that lies
//!   beside another one, each as a digest.
//! - `Pkce` is the short-lived pending browser sign-in (ADR-017): owner-only JSON, single use.
//! - `EnvFile` is the user's own hand-written `KEY=VALUE` secrets file: read-only on startup
//!   (and removed on a data clear); the app never writes plaintext `codepuppy.env`.
//! - The last login discovery is an ordinary, rebuildable cache (`{"schema_version":1,...}`).
//!
//! Every write is atomic with a file and a directory sync. Reads change nothing: an unreadable
//! file is reported, never renamed, repaired or deleted, and keys nobody can open are never written over.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
use codepuppy_account::UnavailableSealer;
use codepuppy_account::{
    AccessToken, AccountIdentity, AllowedEnvSecrets, ByokKeyTable, ChangedKeys, CredentialRecord, CredentialSealer,
    CredentialSlot, CredentialTable, DiscoveredEndpoints, Edition, EndpointKey, EnvSecretName, HeldKey, Persisted,
    PkceChallengeState, PlatformPurposeScope, Ports, RestoredAccount, SealError, ServiceAt, StagedServiceKey,
    StoredAuth, TokenPurpose,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use serde_json::{Map, Value, json};

use crate::io::{WriteHardening, classify, read_raw, write_durable};
use crate::kept::{WholeDocument, rests};
use crate::layout::relative_path;

/// Version of the sealed credential envelope.
const ENVELOPE_VERSION: u64 = 1;
/// Version of the discovery cache.
const DISCOVERY_SCHEMA: u64 = 1;
/// Version of the note about a sign-in that is over.
const OVER_SCHEMA: u64 = 1;
/// Below the state folder, so it can be written where the credentials cannot be: `{"v":1,"epoch":<epoch>}` and what
/// marks the file that held the sign-in.
const OVER_FILE: &str = "signed-out.json";
/// Purpose name of the archive credential inside a sealed auth record.
const ARCHIVE_PURPOSE: &str = "archive";

/// The file of a credential slot.
pub(crate) const fn key_of(slot: CredentialSlot) -> LayoutKey {
    match slot {
        CredentialSlot::Auth => LayoutKey::Auth,
        CredentialSlot::Pkce => LayoutKey::Pkce,
        CredentialSlot::ByokKeys => LayoutKey::ByokKeys,
        CredentialSlot::EnvAllowlist => LayoutKey::EnvFile,
    }
}

/// Where in the data root it is noted that a stored sign-in is over.
pub(crate) fn over_note() -> PathBuf {
    Path::new(relative_path(LayoutKey::State)).join(OVER_FILE)
}

/// The files a start restores the credentials from.
const RESTORED: [LayoutKey; 5] =
    [LayoutKey::Auth, LayoutKey::Pkce, LayoutKey::ByokKeys, LayoutKey::EnvFile, LayoutKey::DiscoveredEndpoints];
/// With how many looks what needs the sign-in waits for it: about a quarter of a minute.
const AWAITED_LOOKS: u32 = 4;

/// What a cold start found in the credential files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialReadReport {
    pub restored: RestoredAccount,
    /// Files that exist but could not be read or opened; their bytes are left as they are.
    pub unreadable: Vec<LayoutKey>,
    /// Those of them that another look may read, without anybody being asked to unlock the key store once more.
    closed: Vec<LayoutKey>,
}

/// The looks of a start at the credential files. What cannot be read just then, as while another program holds it, is
/// looked at again after a moment and for as long as the application runs. The key store is asked only for what can be
/// read, and never again for what it refused: each time may be a question to the user.
#[derive(Clone, Debug)]
pub struct CredentialLook {
    files: CredentialFileStore,
    unreadable: Vec<LayoutKey>,
    /// What is still to be read.
    left: Vec<LayoutKey>,
    looked: Option<MonotonicInstant>,
    looks: u32,
    /// The next one is made just now, and what comes back takes the place of this.
    is_under_way: bool,
}

impl CredentialLook {
    pub fn new(files: CredentialFileStore) -> Self {
        let (unreadable, left) = (Vec::new(), RESTORED.to_vec());
        Self { files, unreadable, left, looked: None, looks: 0, is_under_way: false }
    }

    /// Whether to look at `now`.
    pub fn is_due(&self, now: MonotonicInstant) -> bool {
        !self.is_under_way && !self.left.is_empty() && !rests(self.looked, now)
    }

    pub const fn is_under_way(&self) -> bool {
        self.is_under_way
    }

    /// The look that is due at `now`, for whoever [makes](Self::run) it away from the frame.
    pub fn begins(&mut self, now: MonotonicInstant) -> Option<Self> {
        let next = self.is_due(now).then(|| self.clone())?;
        self.is_under_way = true;
        Some(next)
    }

    /// Nobody made the look that had begun.
    pub const fn not_begun(&mut self) {
        self.is_under_way = false;
    }

    /// Whether somebody may be signed in by a look that is worth waiting for.
    pub fn may_sign_in_soon(&self) -> bool {
        self.looks < AWAITED_LOOKS && self.left.contains(&LayoutKey::Auth)
    }

    /// The files that exist but could not be read or opened so far.
    pub fn unreadable(&self) -> &[LayoutKey] {
        &self.unreadable
    }

    /// Looks at `now` at what is left. Returns what was read; `None` from a later look that found all of it as it was.
    pub fn run(&mut self, now: MonotonicInstant) -> Option<RestoredAccount> {
        let is_first = self.looked.replace(now).is_none();
        self.looks = self.looks.saturating_add(1);
        let report = self.files.read(&self.left);
        self.unreadable.retain(|key| !self.left.contains(key));
        self.unreadable.extend(report.unreadable);
        let left = std::mem::replace(&mut self.left, report.closed);
        (is_first || self.left.len() < left.len()).then_some(report.restored)
    }
}

/// The credential files of one data root.
#[derive(Clone)]
pub struct CredentialFileStore {
    auth: PathBuf,
    over: PathBuf,
    pkce: PathBuf,
    byok: WholeDocument,
    env: PathBuf,
    discovery: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    sealer: Arc<dyn CredentialSealer>,
}

impl std::fmt::Debug for CredentialFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialFileStore").field("auth", &self.auth).finish_non_exhaustive()
    }
}

impl CredentialFileStore {
    pub fn new(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
        sealer: Arc<dyn CredentialSealer>,
    ) -> Self {
        Self {
            auth: layout.path(key_of(CredentialSlot::Auth)).to_path_buf(),
            over: layout.path(LayoutKey::State).join(OVER_FILE),
            pkce: layout.path(key_of(CredentialSlot::Pkce)).to_path_buf(),
            byok: WholeDocument::new(
                layout.path(key_of(CredentialSlot::ByokKeys)).to_path_buf(),
                Arc::clone(&hardening),
            ),
            env: layout.path(key_of(CredentialSlot::EnvAllowlist)).to_path_buf(),
            discovery: layout.path(LayoutKey::DiscoveredEndpoints).to_path_buf(),
            hardening,
            sealer,
        }
    }

    fn path(&self, slot: CredentialSlot) -> &Path {
        match slot {
            CredentialSlot::Auth => &self.auth,
            CredentialSlot::Pkce => &self.pkce,
            CredentialSlot::ByokKeys => self.byok.path(),
            CredentialSlot::EnvAllowlist => &self.env,
        }
    }

    /// The sealed `plaintext`, and the field `beside` it that can be read without the key store.
    fn sealed(
        &self,
        beside: Option<(&str, Value)>,
        plaintext: &Value,
    ) -> Result<Vec<u8>, MutationFailure<StorageFailure>> {
        let bytes = serde_json::to_vec(plaintext).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        // No key store: refuse rather than write a login credential in plaintext.
        let sealed =
            self.sealer.seal(&bytes).map_err(|_| MutationFailure::definite(StorageFailure::KeyStoreUnavailable))?;
        let mut envelope = Map::from_iter(beside.map(|(field, value)| (field.to_owned(), value)));
        envelope.insert(String::from("v"), json!(ENVELOPE_VERSION));
        envelope.insert(String::from("enc"), encode_base64(&sealed).into());
        Ok(Value::Object(envelope).to_string().into_bytes())
    }

    /// What `decode` makes of the sealed `bytes`.
    fn opened<T>(&self, bytes: &[u8], decode: impl Fn(&Value) -> Option<T>) -> Result<T, StorageFailure> {
        let unreadable = StorageFailure::Unreadable;
        let envelope: Value = serde_json::from_slice(bytes).map_err(|_| unreadable)?;
        let is_ours = envelope.get("v").and_then(Value::as_u64) == Some(ENVELOPE_VERSION);
        let sealed = envelope.get("enc").filter(|_| is_ours).and_then(Value::as_str).and_then(decode_base64);
        let plaintext = self.sealer.open(&sealed.ok_or(unreadable)?).map_err(|error| match error {
            SealError::Unavailable => StorageFailure::KeyStoreUnavailable,
            SealError::NotAsked => StorageFailure::Interrupted,
            SealError::Unreadable => unreadable,
        })?;
        serde_json::from_slice(&plaintext).ok().as_ref().and_then(decode).ok_or(unreadable)
    }

    fn opened_auth(&self, bytes: &[u8]) -> Result<StoredAuth, StorageFailure> {
        let outer = envelope_epoch(bytes);
        let is_the_one = |stored: &StoredAuth| outer.is_none_or(|epoch| epoch == stored.epoch);
        self.opened(bytes, |value| decode_auth(value).filter(is_the_one))
    }

    /// The stored provider keys, for a change that writes all of them. What nobody can open holds keys all the same:
    /// the table [says so](ByokKeyTable::unread), and they stay where they are. Whose keys it changed is known, so
    /// nobody is given an older one of those. What cannot be read, or not without the key store, is waited for.
    pub fn read_keys(&self) -> Result<ByokKeyTable, StorageFailure> {
        // The key store is asked once all of them can be read.
        if let Some(failure) = self.byok.look(None, |_| Ok(())).closed {
            return Err(failure);
        }
        let found = self.byok.look(None, |bytes| match self.opened(bytes, decode_byok) {
            Err(StorageFailure::Unreadable) => Ok(Err(decode_changed(bytes))),
            opened => opened.map(Ok),
        });
        found.closed.map_or_else(|| Ok(ByokKeyTable::of_store(found.documents)), Err)
    }

    /// Reads every credential file once. Nothing is created, renamed, repaired or deleted.
    pub fn read_restored(&self) -> CredentialReadReport {
        self.read(&RESTORED)
    }

    fn read(&self, keys: &[LayoutKey]) -> CredentialReadReport {
        let mut report = CredentialReadReport::default();
        for key in keys {
            let Err(failure) = self.read_into(&mut report.restored, *key) else { continue };
            report.unreadable.push(*key);
            if !matches!(failure, StorageFailure::Unreadable | StorageFailure::KeyStoreUnavailable) {
                report.closed.push(*key);
            }
        }
        report
    }

    fn read_into(&self, restored: &mut RestoredAccount, key: LayoutKey) -> Result<(), StorageFailure> {
        match key {
            LayoutKey::Auth => return self.read_auth(restored),
            LayoutKey::Pkce => restored.pending_sign_in = read_as(&self.pkce, decode_pkce)?,
            LayoutKey::EnvFile => {
                let read = read_as(&self.env, |bytes| std::str::from_utf8(bytes).ok().map(decode_env))?;
                restored.env_secrets = read.unwrap_or_default();
            }
            LayoutKey::DiscoveredEndpoints => restored.discovery = read_as(&self.discovery, decode_discovery)?,
            _ => {
                // Without an answer nothing is known of them: whoever changes one looks again.
                restored.byok = self.read_keys()?;
                return if restored.byok.unread().is_none() { Ok(()) } else { Err(StorageFailure::Unreadable) };
            }
        }
        Ok(())
    }

    /// Reads who is signed in, and what says that this is over. The key store is asked once both can be read.
    fn read_auth(&self, restored: &mut RestoredAccount) -> Result<(), StorageFailure> {
        // In this order: a sign-in that ends meanwhile is noted to be over before it goes.
        let read = read_raw(&self.auth);
        let (note, unread) = match self.read_over() {
            Ok(note) => (note, None),
            Err(failure) => (None, Some(failure)),
        };
        restored.over_before = note.as_ref().map(|note| note.epoch);
        let bytes = match read {
            Ok(RawReadOutcome::Missing) => return Ok(()),
            Ok(RawReadOutcome::Bytes(bytes)) => Ok(bytes),
            Err(failure) => Err(failure),
        };
        let written = bytes.as_ref().ok().and_then(|bytes| envelope_epoch(bytes));
        if let (Ok(_), Some(failure)) = (&bytes, unread) {
            // Whether this sign-in is over stands where nobody can read it: it is taken up by nobody, and stays until
            // that is known.
            restored.over_before = written.map(|epoch| epoch.next());
            return Err(failure);
        }
        let digest = bytes.as_ref().ok().map(|bytes| Sha256Digest::hash_bytes(bytes));
        let opened = bytes.and_then(|bytes| self.opened_auth(&bytes));
        restored.auth_is_over = note.is_some_and(|note| note.is_about(digest, file_stamp(&self.auth)));
        match opened {
            Ok(stored) => restored.auth = Some(stored),
            Err(failure) if !restored.auth_is_over => return Err(failure),
            Err(_) => {}
        }
        Ok(())
    }

    /// What is noted about a sign-in that is over; an empty note is about none.
    fn read_over(&self) -> Result<Option<OverNote>, StorageFailure> {
        match read_raw(&self.over)? {
            RawReadOutcome::Bytes(bytes) if !bytes.is_empty() => {
                let noted = file_stamp(&self.over).map_or(u64::MAX, |(_, written)| written);
                decode_over(&bytes, noted).map(Some).ok_or(StorageFailure::Unreadable)
            }
            RawReadOutcome::Bytes(_) | RawReadOutcome::Missing => Ok(None),
        }
    }

    /// The sign-in the note was about is not there any more. A note that stays is about no later one.
    fn forget_note(&self, slot: CredentialSlot) {
        if slot == CredentialSlot::Auth && self.remove(&self.over).is_err() {
            let _ = fs::write(&self.over, b"");
        }
    }

    fn remove(&self, path: &Path) -> Persisted {
        match fs::remove_file(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(MutationFailure::definite(classify(&error))),
            Ok(()) => {}
        }
        let parent = path.parent().ok_or(MutationFailure::definite(StorageFailure::NotAFile))?;
        self.hardening.sync_directory(parent).map_err(|_| MutationFailure::Ambiguous {
            correlation_id: path.display().to_string(),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        })
    }
}

impl Ports for CredentialFileStore {
    fn store(&self, record: CredentialRecord<'_>) -> Persisted {
        let slot = record.slot();
        let bytes = match record {
            CredentialRecord::Auth { epoch, identity, edition, table } => {
                self.sealed(Some(("epoch", json!(epoch.get()))), &encode_auth(epoch, identity, edition, table))?
            }
            CredentialRecord::ByokKeys(keys) => {
                let stored = keys.as_stored();
                // Only beside others does it matter whose keys it changed.
                let changed = (!keys.unread().is_none()).then(|| ("changed", encode_changed(&stored.changed())));
                return self.byok.commit(keys.unread(), &self.sealed(changed, &encode_byok(&stored))?);
            }
            CredentialRecord::Pkce(pending) => encode_pkce(pending),
        };
        write_durable(self.path(slot), &bytes, slot.confidentiality(), self.hardening.as_ref())?;
        self.forget_note(slot);
        Ok(())
    }

    fn clear(&self, slot: CredentialSlot) -> Persisted {
        if slot == CredentialSlot::ByokKeys {
            return self.byok.remove_all();
        }
        self.remove(self.path(slot))?;
        self.forget_note(slot);
        Ok(())
    }

    fn note_sign_in_over(&self, epoch: AccountEpoch) -> Persisted {
        let mut fields = Map::new();
        fields.insert(String::from("epoch"), json!(epoch.get()));
        fields.insert(String::from("v"), json!(OVER_SCHEMA));
        match read_raw(&self.auth) {
            Ok(RawReadOutcome::Missing) => {}
            Ok(RawReadOutcome::Bytes(bytes)) => {
                fields.insert(String::from("auth"), json!(Sha256Digest::hash_bytes(&bytes).to_hex()));
            }
            Err(_) => {
                let stamp = file_stamp(&self.auth);
                let mark = stamp.map_or(json!(true), |(length, written)| json!([length, written]));
                fields.insert(String::from("unreadable"), mark);
            }
        }
        let note = Value::Object(fields).to_string();
        write_durable(&self.over, note.as_bytes(), Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    fn store_discovery(&self, discovery: &DiscoveredEndpoints) -> Persisted {
        let mut fields = Map::new();
        fields.insert(String::from("schema_version"), json!(DISCOVERY_SCHEMA));
        for (name, key) in DISCOVERY_KEYS {
            if let Some(url) = discovery.get(key) {
                fields.insert(String::from(name), Value::String(url.as_str().to_owned()));
            }
        }
        let bytes =
            serde_json::to_vec(&Value::Object(fields)).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        write_durable(&self.discovery, &bytes, Confidentiality::Ordinary, self.hardening.as_ref())
    }
}

const DISCOVERY_KEYS: [(&str, EndpointKey); 5] = [
    ("web", EndpointKey::Web),
    ("platform", EndpointKey::Platform),
    ("account", EndpointKey::Account),
    ("cloud", EndpointKey::Cloud),
    ("mcp", EndpointKey::Mcp),
];

fn purpose_wire(purpose: TokenPurpose) -> &'static str {
    match purpose {
        TokenPurpose::PlatformAccess { scope } => scope.wire(),
        TokenPurpose::ArchiveAccess => ARCHIVE_PURPOSE,
    }
}

fn parse_purpose(text: &str) -> Option<TokenPurpose> {
    if text == ARCHIVE_PURPOSE {
        return Some(TokenPurpose::ArchiveAccess);
    }
    PlatformPurposeScope::parse_wire(text).map(TokenPurpose::platform)
}

fn edition_wire(edition: Edition) -> &'static str {
    match edition {
        Edition::Cn => "cn",
        Edition::Intl => "intl",
    }
}

fn encode_auth(
    epoch: AccountEpoch,
    identity: Option<&AccountIdentity>,
    edition: Option<Edition>,
    table: &CredentialTable,
) -> Value {
    let tokens: Vec<Value> = table
        .entries()
        .map(|(purpose, token)| {
            json!({
                "purpose": purpose_wire(purpose),
                "access_token": token.access_token.expose_secret(),
                "expires_at_ms": token.expires_at.epoch_millis(),
            })
        })
        .collect();
    json!({
        "epoch": epoch.get(),
        "identity": identity.map(|identity| json!({
            "account_id": identity.account_id.as_str(),
            "display_name": identity.display_name,
            "contact": identity.masked_phone_or_email,
        })),
        "edition": edition.map(edition_wire),
        "refresh_token": table.refresh_token().map(|token| token.expose_secret().clone()),
        "received_at_ms": table.received_at().map(|at| at.epoch_millis()),
        "tokens": tokens,
    })
}

fn decode_auth(value: &Value) -> Option<StoredAuth> {
    let identity = value.get("identity")?;
    let identity = AccountIdentity {
        account_id: AccountId::new(identity.get("account_id")?.as_str()?).ok()?,
        display_name: identity.get("display_name")?.as_str()?.to_owned(),
        masked_phone_or_email: identity.get("contact")?.as_str()?.to_owned(),
    };
    let edition = match value.get("edition") {
        None | Some(Value::Null) => None,
        Some(edition) => Some(Edition::parse_wire(edition.as_str()?)?),
    };
    let mut tokens = BTreeMap::new();
    for token in value.get("tokens")?.as_array()? {
        let purpose = parse_purpose(token.get("purpose")?.as_str()?)?;
        let access = Redacted::new(token.get("access_token")?.as_str()?.to_owned());
        let expires_at = UtcTimestamp::from_epoch_millis(token.get("expires_at_ms")?.as_i64()?);
        tokens.insert(purpose, AccessToken::new(access, expires_at).ok()?);
    }
    let refresh = Redacted::new(value.get("refresh_token")?.as_str()?.to_owned());
    let received_at = value.get("received_at_ms").and_then(Value::as_i64).map(UtcTimestamp::from_epoch_millis);
    let table = CredentialTable::from_stored(tokens, refresh, received_at).ok()?;
    Some(StoredAuth { epoch: AccountEpoch::new(value.get("epoch")?.as_u64()?), identity, edition, table })
}

/// What `decode` makes of the file at `path`; `None` where there is none.
fn read_as<T>(path: &Path, decode: impl Fn(&[u8]) -> Option<T>) -> Result<Option<T>, StorageFailure> {
    match read_raw(path)? {
        RawReadOutcome::Missing => Ok(None),
        RawReadOutcome::Bytes(bytes) => decode(&bytes).map(Some).ok_or(StorageFailure::Unreadable),
    }
}

fn envelope_epoch(bytes: &[u8]) -> Option<AccountEpoch> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    if envelope.get("v")?.as_u64()? != ENVELOPE_VERSION || envelope.get("enc").and_then(Value::as_str).is_none() {
        return None;
    }
    envelope.get("epoch").and_then(Value::as_u64).map(AccountEpoch::new)
}

fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((meta.len(), u64::try_from(modified).unwrap_or(u64::MAX)))
}

/// Which file held the sign-in that is over.
enum EndedIn {
    /// None: nothing was stored.
    None,
    /// The one with these bytes.
    Bytes(Sha256Digest),
    /// Nobody could read it: the one of this length that was written then.
    Stamp(u64, u64),
    /// Nobody could even see it: whichever was written by then.
    By(u64),
}

/// What says that a sign-in is over. It is about the file that lay there and about none that was stored since: the
/// epoch of neither says which is which, as nobody knows that of a file that could not be read.
struct OverNote {
    epoch: AccountEpoch,
    ended: EndedIn,
}

impl OverNote {
    /// Whether it is about the file with `digest` and `stamp`, as far as anybody can read or see it.
    fn is_about(&self, digest: Option<Sha256Digest>, stamp: Option<(u64, u64)>) -> bool {
        match self.ended {
            EndedIn::None => false,
            EndedIn::Bytes(ended) => digest == Some(ended),
            EndedIn::Stamp(length, written) => stamp == Some((length, written)),
            EndedIn::By(noted) => stamp.is_none_or(|(_, written)| written <= noted),
        }
    }
}

/// The note that was written at `noted`.
fn decode_over(bytes: &[u8], noted: u64) -> Option<OverNote> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value.get("v")?.as_u64()? != OVER_SCHEMA {
        return None;
    }
    let epoch = AccountEpoch::new(value.get("epoch")?.as_u64()?);
    let ended = match (value.get("auth"), value.get("unreadable")) {
        (Some(hex), _) => EndedIn::Bytes(Sha256Digest::parse_hex(hex.as_str()?).ok()?),
        (None, Some(Value::Array(stamp))) => EndedIn::Stamp(stamp.first()?.as_u64()?, stamp.get(1)?.as_u64()?),
        (None, Some(_)) => EndedIn::By(noted),
        (None, None) => EndedIn::None,
    };
    Some(OverNote { epoch, ended })
}

fn encode_changed(changed: &ChangedKeys) -> Value {
    changed.iter().map(|(whose, of)| json!([whose.to_hex(), of])).collect()
}

/// Whose keys the table in `bytes` changed; `None` when it does not say.
fn decode_changed(bytes: &[u8]) -> Option<ChangedKeys> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    let changed = envelope.get("changed")?.as_array()?.iter();
    changed
        .map(|one| Some((Sha256Digest::parse_hex(one.get(0)?.as_str()?).ok()?, decode_number(one.get(1)?)?)))
        .collect()
}

/// The number of a table; `null` for the one it stands in.
fn decode_number(value: &Value) -> Option<Option<u32>> {
    if value.is_null() { Some(None) } else { u32::try_from(value.as_u64()?).ok().map(Some) }
}

/// What `held` is, with what is `said` of whose it is.
fn encode_key(mut said: Map<String, Value>, held: &HeldKey) -> Value {
    said.insert(String::from("key"), held.key.as_ref().map(|key| key.expose_secret().clone()).into());
    if let Some(of) = held.of {
        said.insert(String::from("of"), of.into());
    }
    Value::Object(said)
}

fn decode_key(value: &Value) -> Option<HeldKey> {
    let key = match value.get("key")? {
        Value::Null => None,
        key => Some(Redacted::new(key.as_str()?.to_owned())),
    };
    Some(HeldKey { key, of: value.get("of").map_or(Some(None), decode_number)? })
}

fn encode_service(service: &ServiceAt) -> Map<String, Value> {
    let said = [("id", service.provider.as_str()), ("address", service.address.as_str())];
    said.map(|(field, text)| (field.to_owned(), text.into())).into_iter().collect()
}

fn encode_byok(keys: &ByokKeyTable) -> Value {
    let provider = |provider: &ProviderId| Map::from_iter([(String::from("id"), provider.as_str().into())]);
    let providers = keys.held_providers().map(|(of, held)| encode_key(provider(of), held));
    let services = keys.held_services().map(|(of, held)| encode_key(encode_service(of), held));
    let staged = keys.staged_services().map(|(_, staged)| {
        let mut said = encode_service(&staged.service);
        said.insert(String::from("fingerprint"), staged.fingerprint.to_hex().into());
        encode_key(said, &staged.held)
    });
    json!({
        "keys": providers.collect::<Vec<_>>(),
        "services": services.collect::<Vec<_>>(),
        "staged": staged.collect::<Vec<_>>(),
    })
}

fn decode_byok(value: &Value) -> Option<ByokKeyTable> {
    let text = |value: &Value, name: &str| Some(value.get(name)?.as_str()?.to_owned());
    let provider = |value: &Value| ProviderId::new(text(value, "id")?).ok();
    let service = |value: &Value| Some(ServiceAt { provider: provider(value)?, address: text(value, "address")? });
    let all = |name: &str| value.get(name)?.as_array();
    let providers = all("keys")?.iter().map(|value| Some((provider(value)?, decode_key(value)?)));
    let services = all("services")?.iter().map(|value| Some((service(value)?, decode_key(value)?)));
    let staged = all("staged")?.iter().map(|value| {
        let fingerprint = Sha256Digest::parse_hex(&text(value, "fingerprint")?).ok()?;
        Some(StagedServiceKey { service: service(value)?, fingerprint, held: decode_key(value)? })
    });
    let (providers, services) = (providers.collect::<Option<_>>()?, services.collect::<Option<_>>()?);
    ByokKeyTable::from_stored(providers, services, staged.collect::<Option<Vec<_>>>()?).ok()
}

fn encode_pkce(pending: &PkceChallengeState) -> Vec<u8> {
    let value = json!({
        "verifier": pending.code_verifier.expose_secret(),
        "state": pending.state_nonce,
        "created_at_ms": pending.created_at.epoch_millis(),
        "expires_at_ms": pending.expires_at.map(|at| at.epoch_millis()),
    });
    value.to_string().into_bytes()
}

fn decode_pkce(bytes: &[u8]) -> Option<PkceChallengeState> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let created_at = UtcTimestamp::from_epoch_millis(value.get("created_at_ms").and_then(Value::as_i64).unwrap_or(0));
    let mut pending = PkceChallengeState::new(
        value.get("state")?.as_str()?.to_owned(),
        Redacted::new(value.get("verifier")?.as_str()?.to_owned()),
        created_at,
        None,
    )
    .ok()?;
    pending.expires_at = match value.get("expires_at_ms") {
        None | Some(Value::Null) => None,
        Some(at) => Some(UtcTimestamp::from_epoch_millis(at.as_i64()?)),
    };
    Some(pending)
}

/// Reads the file the way the desktop baseline loads it: blank lines and `#` comments are
/// skipped, `export ` is allowed, one pair of matching surrounding quotes is stripped, and a
/// name the environment guard refuses is dropped.
fn decode_env(text: &str) -> AllowedEnvSecrets {
    let mut secrets = AllowedEnvSecrets::default();
    for raw in text.lines() {
        let mut line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim();
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        let Ok(name) = EnvSecretName::parse(name.trim()) else { continue };
        let mut value = value.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"')) || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        }
        secrets.set(name, Redacted::new(value.to_owned()));
    }
    secrets
}

fn decode_discovery(bytes: &[u8]) -> Option<DiscoveredEndpoints> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let object = value.as_object()?;
    if object.get("schema_version")?.as_u64()? != DISCOVERY_SCHEMA {
        return None;
    }
    if object.keys().any(|key| key != "schema_version" && !DISCOVERY_KEYS.iter().any(|(name, _)| name == key)) {
        return None;
    }
    let text = |name: &str| object.get(name).and_then(Value::as_str);
    let mcp = match object.get("mcp") {
        None => None,
        Some(value) => Some(value.as_str()?),
    };
    DiscoveredEndpoints::new(text("web")?, text("platform")?, text("account")?, text("cloud")?, mcp).ok()
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(char::from(BASE64[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let trimmed = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - trimmed.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in trimmed.bytes() {
        let value = BASE64.iter().position(|candidate| *candidate == byte)?;
        buffer = (buffer << 6) | u32::try_from(value).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
