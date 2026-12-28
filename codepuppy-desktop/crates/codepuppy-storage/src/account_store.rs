//! File-backed implementation of the account domain's credential ports for one channel data root.
//!
//! - `Auth` and `ByokKeys` are login credentials: they are written only as a sealed envelope
//!   `{"v":1,"enc":"<base64>"}` produced by the operating-system key store (ADR-052). Without a
//!   key store the write is refused, so a sign-in lives in memory only for this run and a BYOK
//!   edit is refused; plaintext login credentials are never written.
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
    AccessToken, AccountIdentity, AllowedEnvSecrets, ByokKeyTable, CredentialRecord, CredentialSealer, CredentialSlot,
    CredentialTable, DiscoveredEndpoints, Edition, EndpointKey, EnvSecretName, Persisted, PkceChallengeState,
    PlatformPurposeScope, Ports, RestoredAccount, SealError, ServiceAt, StoredAuth, TokenPurpose,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure, Unread};
use serde_json::{Map, Value, json};

use crate::io::{WriteHardening, classify, read_raw, write_durable};
use crate::kept::WholeDocument;
use crate::layout::relative_path;

/// Version of the sealed credential envelope.
const ENVELOPE_VERSION: u64 = 1;
/// Version of the discovery cache.
const DISCOVERY_SCHEMA: u64 = 1;
/// Version of the note about a sign-in that is over.
const OVER_SCHEMA: u64 = 1;
/// Below the state folder, so it can be written where the credentials cannot be: `{"v":1,"epoch":<epoch>}`.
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

/// What a cold start found in the credential files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialReadReport {
    pub restored: RestoredAccount,
    /// Files that exist but could not be read or opened; their bytes are left as they are.
    pub unreadable: Vec<LayoutKey>,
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

    fn sealed(&self, plaintext: &Value) -> Result<Vec<u8>, MutationFailure<StorageFailure>> {
        self.sealed_with(None, plaintext)
    }

    fn sealed_with(
        &self,
        epoch: Option<AccountEpoch>,
        plaintext: &Value,
    ) -> Result<Vec<u8>, MutationFailure<StorageFailure>> {
        let bytes = serde_json::to_vec(plaintext).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        // No key store: refuse rather than write a login credential in plaintext.
        let sealed =
            self.sealer.seal(&bytes).map_err(|_| MutationFailure::definite(StorageFailure::KeyStoreUnavailable))?;
        let envelope = match epoch {
            Some(epoch) => json!({ "v": ENVELOPE_VERSION, "epoch": epoch.get(), "enc": encode_base64(&sealed) }),
            None => json!({ "v": ENVELOPE_VERSION, "enc": encode_base64(&sealed) }),
        };
        serde_json::to_vec(&envelope).map_err(|_| MutationFailure::definite(StorageFailure::Other))
    }

    fn opened(&self, bytes: &[u8]) -> Result<Value, SealError> {
        let envelope: Value = serde_json::from_slice(bytes).map_err(|_| SealError::Unreadable)?;
        let is_ours = envelope.get("v").and_then(Value::as_u64) == Some(ENVELOPE_VERSION);
        let sealed = envelope.get("enc").filter(|_| is_ours).and_then(Value::as_str).and_then(decode_base64);
        let plaintext = self.sealer.open(&sealed.ok_or(SealError::Unreadable)?)?;
        serde_json::from_slice(&plaintext).map_err(|_| SealError::Unreadable)
    }

    fn opened_auth(&self, bytes: &[u8]) -> Option<StoredAuth> {
        let outer = envelope_epoch(bytes);
        let stored = decode_auth(&self.opened(bytes).ok()?)?;
        if outer.is_some_and(|epoch| epoch != stored.epoch) {
            return None;
        }
        Some(stored)
    }

    fn opened_keys(&self, bytes: &[u8]) -> Result<ByokKeyTable, StorageFailure> {
        let opened = self.opened(bytes).map_err(|error| match error {
            SealError::Unavailable => StorageFailure::KeyStoreUnavailable,
            SealError::Unreadable => StorageFailure::Unreadable,
        })?;
        decode_byok(&opened).ok_or(StorageFailure::Unreadable)
    }

    /// The stored provider keys, for a change that writes all of them. What nobody can open holds keys all the same:
    /// the table [says so](ByokKeyTable::unread), and they stay where they are. What cannot be read, or not without the
    /// key store, is waited for.
    pub fn read_keys(&self) -> Result<ByokKeyTable, StorageFailure> {
        let found = self.byok.look(Unread::ALL, |bytes| self.opened_keys(bytes));
        if let Some(failure) = found.closed {
            return Err(failure);
        }
        let mut keys = ByokKeyTable::default();
        found.documents.into_iter().for_each(|older| keys.takes_beneath(older));
        Ok(keys.with_unread(found.unread))
    }

    /// Reads every credential file once. Nothing is created, renamed, repaired or deleted.
    pub fn read_restored(&self) -> CredentialReadReport {
        let mut report = CredentialReadReport::default();
        let mut read = |key: LayoutKey, path: &Path| match read_raw(path) {
            Ok(RawReadOutcome::Missing) => None,
            Ok(RawReadOutcome::Bytes(bytes)) => Some(bytes),
            Err(_) => {
                report.unreadable.push(key);
                None
            }
        };
        let auth_raw = read_raw(&self.auth);
        let pkce = read(LayoutKey::Pkce, &self.pkce);
        let env = read(LayoutKey::EnvFile, &self.env);
        let discovery = read(LayoutKey::DiscoveredEndpoints, &self.discovery);
        let mut unreadable = |key: LayoutKey| report.unreadable.push(key);
        let over = self.read_over();
        let is_over_unread = over.is_err();
        let over = over.unwrap_or_default();
        let mut restored =
            RestoredAccount { over_before: over.as_ref().map(|note| note.epoch), ..RestoredAccount::default() };
        match auth_raw {
            Ok(RawReadOutcome::Missing) => {}
            Err(_) => {
                let stamp = file_stamp(&self.auth);
                let covered = over.as_ref().is_some_and(|note| match note.unreadable {
                    UnreadableCover::File(a, b) => stamp == Some((a, b)),
                    UnreadableCover::DirBlocked => true,
                    UnreadableCover::None => false,
                });
                restored.auth_is_over = covered;
                if !covered {
                    unreadable(LayoutKey::Auth);
                }
            }
            Ok(RawReadOutcome::Bytes(bytes)) => {
                let digest = Sha256Digest::hash_bytes(&bytes);
                let stamp = file_stamp(&self.auth);
                let decoded = self.opened_auth(&bytes);
                let known_epoch = decoded.as_ref().map(|s| s.epoch).or_else(|| envelope_epoch(&bytes));
                let covered = over.as_ref().is_some_and(|note| {
                    known_epoch.is_some_and(|e| e < note.epoch)
                        || note.auth_sha256 == Some(digest)
                        || match note.unreadable {
                            UnreadableCover::File(a, b) => {
                                stamp == Some((a, b)) && known_epoch.is_none_or(|e| e <= note.epoch)
                            }
                            UnreadableCover::DirBlocked => known_epoch.is_none_or(|e| e <= note.epoch),
                            UnreadableCover::None => false,
                        }
                });
                restored.auth_is_over = covered;
                match decoded {
                    // Whether this sign-in is over stands where nobody can read it: it is taken up by nobody, and
                    // stays until that is known.
                    Some(stored) if is_over_unread => {
                        restored.over_before = Some(stored.epoch.next());
                        unreadable(LayoutKey::Auth);
                    }
                    Some(stored) => restored.auth = Some(stored),
                    None if !covered => unreadable(LayoutKey::Auth),
                    None => {}
                }
            }
        }
        if let Some(bytes) = pkce {
            match decode_pkce(&bytes) {
                Some(pending) => restored.pending_sign_in = Some(pending),
                None => unreadable(LayoutKey::Pkce),
            }
        }
        let keys = self.read_keys();
        if keys.as_ref().map_or(true, |keys| !keys.unread().is_none()) {
            unreadable(LayoutKey::ByokKeys);
        }
        // Without an answer nothing is known of them: whoever changes one looks again.
        restored.byok = keys.unwrap_or_default();
        if let Some(bytes) = env {
            match std::str::from_utf8(&bytes) {
                Ok(text) => restored.env_secrets = decode_env(text),
                Err(_) => unreadable(LayoutKey::EnvFile),
            }
        }
        if let Some(bytes) = discovery {
            match decode_discovery(&bytes) {
                Some(found) => restored.discovery = Some(found),
                None => unreadable(LayoutKey::DiscoveredEndpoints),
            }
        }
        report.restored = restored;
        report
    }

    /// What is noted about a sign-in that is over; an empty note is about none.
    fn read_over(&self) -> Result<Option<OverNote>, StorageFailure> {
        match read_raw(&self.over)? {
            RawReadOutcome::Bytes(bytes) if !bytes.is_empty() => {
                decode_over(&bytes).map(Some).ok_or(StorageFailure::Unreadable)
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
                self.sealed_with(Some(epoch), &encode_auth(epoch, identity, edition, table))?
            }
            CredentialRecord::ByokKeys(keys) => {
                return self.byok.commit(keys.unread(), &self.sealed(&encode_byok(keys))?);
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
                let already_covered = envelope_epoch(&bytes).is_some_and(|stored_epoch| stored_epoch < epoch);
                if !already_covered {
                    fields.insert(String::from("auth"), json!(Sha256Digest::hash_bytes(&bytes).to_hex()));
                }
            }
            Err(_) => {
                let marker = match file_stamp(&self.auth) {
                    Some((a, b)) => json!([a, b]),
                    None => json!(true),
                };
                fields.insert(String::from("unreadable"), marker);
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

enum UnreadableCover {
    None,
    File(u64, u64),
    DirBlocked,
}

struct OverNote {
    epoch: AccountEpoch,
    auth_sha256: Option<Sha256Digest>,
    unreadable: UnreadableCover,
}

fn decode_over(bytes: &[u8]) -> Option<OverNote> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value.get("v")?.as_u64()? != OVER_SCHEMA {
        return None;
    }
    let epoch = AccountEpoch::new(value.get("epoch")?.as_u64()?);
    let auth_sha256 = match value.get("auth") {
        None | Some(Value::Null) => None,
        Some(hex) => Some(Sha256Digest::parse_hex(hex.as_str()?).ok()?),
    };
    let unreadable = match value.get("unreadable") {
        Some(Value::Bool(true)) => UnreadableCover::DirBlocked,
        Some(Value::Array(pair)) if pair.len() == 2 => UnreadableCover::File(pair[0].as_u64()?, pair[1].as_u64()?),
        _ => UnreadableCover::None,
    };
    Some(OverNote { epoch, auth_sha256, unreadable })
}

fn encode_byok(keys: &ByokKeyTable) -> Value {
    let mut map = Map::new();
    for provider in keys.configured_providers() {
        if let Some(key) = keys.key(&provider) {
            map.insert(provider.as_str().to_owned(), Value::String(key.expose_secret().clone()));
        }
    }
    let services = keys.services().map(|(service, key)| {
        json!({ "id": service.provider.as_str(), "address": service.address, "key": key.expose_secret() })
    });
    if !keys.has_staged() {
        return json!({ "keys": Value::Object(map), "services": services.collect::<Vec<_>>() });
    }
    let staged = keys.staged_services().map(|(op, entry)| {
        json!({
            "op": op,
            "id": entry.service.provider.as_str(),
            "address": entry.service.address,
            "fingerprint": entry.fingerprint.to_hex(),
            "key": entry.api_key.expose_secret(),
        })
    });
    json!({
        "keys": Value::Object(map),
        "services": services.collect::<Vec<_>>(),
        "staged": staged.collect::<Vec<_>>(),
    })
}

fn decode_byok(value: &Value) -> Option<ByokKeyTable> {
    let mut keys = ByokKeyTable::default();
    for (provider, key) in value.get("keys")?.as_object()? {
        keys.set(ProviderId::new(provider.as_str()).ok()?, Redacted::new(key.as_str()?.to_owned())).ok()?;
    }
    for service in value.get("services")?.as_array()? {
        let text = |name: &str| Some(service.get(name)?.as_str()?.to_owned());
        let at = ServiceAt { provider: ProviderId::new(text("id")?).ok()?, address: text("address")? };
        keys.set_service(at, Redacted::new(text("key")?)).ok()?;
    }
    if let Some(staged) = value.get("staged") {
        for entry in staged.as_array()? {
            let text = |name: &str| Some(entry.get(name)?.as_str()?.to_owned());
            let op = entry.get("op")?.as_u64()?;
            let at = ServiceAt { provider: ProviderId::new(text("id")?).ok()?, address: text("address")? };
            let fingerprint = Sha256Digest::parse_hex(&text("fingerprint")?).ok()?;
            keys.stage_service(op, at, fingerprint, Redacted::new(text("key")?)).ok()?;
        }
    }
    Some(keys)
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
