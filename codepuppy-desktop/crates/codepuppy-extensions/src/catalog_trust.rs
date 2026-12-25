//! TUF-lite signed catalog verification (T08, `catalog-channels` R1–R14 parity).
//!
//! Mirrors the consumer-side order of `packages/ui-mac/src/main/catalog-channels.ts`:
//! trust (verified by a built-in root or a usable committed trust key, persisted at once so
//! revocations hold offline) → snapshot (pins the exact trust bytes) → advisories (pinned by the
//! snapshot, append-only, persisted before any content they govern is served) → channel metadata
//! (pinned by the snapshot; sequence, version and replacement checks) → payload (exact digest
//! and size, signed by a usable trust key, not revoked or pulled) → one coherent set committed.
//!
//! The documents have the shape alpha-web publishes and signs
//! (`contracts/catalog-channels/*.v1.schema.json`): SPKI public keys and signatures in base64, a key id
//! that is the SHA-256 of the SPKI, and ISO 8601 UTC timestamps.
//!
//! Signatures are checked over the exact bytes before they are parsed. Cryptography and storage
//! are ports, so the state machine stays free of I/O and can be driven by deterministic keys.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{ContentDigest, PackageId, ReleaseChannel, SigningKeyId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::encoding::{decode_base64, ed25519_spki, encode_lower_hex, iso_utc, raw_ed25519_key};
use crate::sha256::{decode_lower_hex, sha256};

/// Ed25519 verification supplied by the composition root.
pub trait SignatureVerifierPort: Send + Sync {
    fn verify_ed25519(&self, public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool;
}

/// Durable writes of verified catalog state; each call is one atomic commit.
pub trait CatalogStorePort: Send + Sync {
    fn persist_trust(&self, trust: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>>;
    fn persist_advisories(&self, advisories: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>>;
    fn persist_coherent_set(&self, set: &CoherentCatalogSet) -> Result<(), MutationFailure<StorageFailure>>;
}

/// Exact document bytes and the detached signature over them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedDocument {
    pub body: Vec<u8>,
    pub signature_hex: String,
}

impl SignedDocument {
    /// A fetched document with the published `.sig` beside it: the base64 text of the signature.
    pub fn published(body: Vec<u8>, signature: &str) -> Option<Self> {
        let signature = decode_base64(signature.trim()).filter(|bytes| bytes.len() == 64)?;
        Some(Self { body, signature_hex: encode_lower_hex(&signature) })
    }

    pub fn digest(&self) -> Sha256Digest {
        sha256(&self.body)
    }
}

/// A built-in trust root shipped with the application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustRoot {
    pub key_id: SigningKeyId,
    pub public_key_hex: String,
}

/// The public key the desktop client ships as its catalog trust root
/// (`BUILTIN_CATALOG_PUBKEY_B64` in `packages/ui-mac/src/main/catalog-channels.ts`).
pub const BUILTIN_CATALOG_KEY: &str = "MCowBQYDK2VwAyEAqBBmG0mbZ3tZF7Vt8VEWhgm1RQdF2boFU5uUTSmsgHI=";

impl TrustRoot {
    /// The root of a base64 SPKI public key, as it is published.
    pub fn from_spki_base64(spki: &str) -> Option<Self> {
        let raw = raw_ed25519_key(spki)?;
        let key_id = SigningKeyId::new(sha256(&ed25519_spki(&raw)).to_hex()).ok()?;
        Some(Self { key_id, public_key_hex: encode_lower_hex(&raw) })
    }
}

// ── wire documents (R2: strict shape, unknown fields rejected) ───────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum TrustSchema {
    #[serde(rename = "codepuppy.catalog.trust.v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum SnapshotSchema {
    #[serde(rename = "codepuppy.catalog.snapshot.v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum ChannelSchema {
    #[serde(rename = "codepuppy.catalog.channel-metadata.v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum AdvisoriesSchema {
    #[serde(rename = "codepuppy.catalog.advisories.v1")]
    V1,
}

/// Whether a published key may still sign. A retiring key signs until its window ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrustKeyStatus {
    Active,
    Retiring,
    Revoked,
}

/// One signing key; usable inside `[not_before, not_after)` unless revoked.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrustKeyV1 {
    pub key_id: SigningKeyId,
    /// Base64 of the SPKI DER.
    pub public_key: String,
    pub status: TrustKeyStatus,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub not_before: UtcTimestamp,
    #[serde(default, deserialize_with = "iso_utc::present")]
    pub not_after: Option<UtcTimestamp>,
}

/// A catalog payload digest withdrawn by the trust document (R11).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevokedTargetV1 {
    pub sha256: Sha256Digest,
    pub reason: String,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub revoked_at: UtcTimestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogTrustV1 {
    pub schema: TrustSchema,
    pub sequence: u64,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub published_at: UtcTimestamp,
    #[serde(rename = "expires", deserialize_with = "iso_utc::deserialize")]
    pub expires_at: UtcTimestamp,
    /// The key that signed this document.
    pub key_id: SigningKeyId,
    pub keys: Vec<TrustKeyV1>,
    pub revoked_targets: Vec<RevokedTargetV1>,
}

/// Members a snapshot pins, seen from one channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PinnedDocument {
    Trust,
    Advisories,
    Channel,
}

/// Exact bytes digest and sequence of one pinned member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPin {
    pub sha256: Sha256Digest,
    pub sequence: u64,
}

/// The members of one publication. Trust and advisories are always pinned; a channel that is not
/// published has no entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotEntries {
    pub trust: SnapshotPin,
    pub advisories: SnapshotPin,
    #[serde(default, deserialize_with = "present")]
    pub stable: Option<SnapshotPin>,
    #[serde(default, deserialize_with = "present")]
    pub preview: Option<SnapshotPin>,
    #[serde(default, deserialize_with = "present")]
    pub dev: Option<SnapshotPin>,
}

/// An optional member that is either absent or a value: `null` is not published.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogSnapshotV1 {
    pub schema: SnapshotSchema,
    pub sequence: u64,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub published_at: UtcTimestamp,
    #[serde(rename = "expires", deserialize_with = "iso_utc::deserialize")]
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub entries: SnapshotEntries,
}

impl CatalogSnapshotV1 {
    /// What the snapshot pins for `document`, where the channel document is `channel`'s.
    pub const fn pin(&self, document: PinnedDocument, channel: ReleaseChannel) -> Option<SnapshotPin> {
        match (document, channel) {
            (PinnedDocument::Trust, _) => Some(self.entries.trust),
            (PinnedDocument::Advisories, _) => Some(self.entries.advisories),
            (PinnedDocument::Channel, ReleaseChannel::Stable) => self.entries.stable,
            (PinnedDocument::Channel, ReleaseChannel::Preview) => self.entries.preview,
            (PinnedDocument::Channel, ReleaseChannel::Dev) => self.entries.dev,
        }
    }

    fn pins(&self) -> impl Iterator<Item = SnapshotPin> {
        let SnapshotEntries { trust, advisories, stable, preview, dev } = self.entries;
        [Some(trust), Some(advisories), stable, preview, dev].into_iter().flatten()
    }
}

/// The catalog payload one channel points at; the digest is the only authority, the URLs are
/// transport hints for the adapter.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChannelTargetV1 {
    pub catalog_version: String,
    pub sha256: Sha256Digest,
    pub bytes: u64,
    pub url: String,
    pub sig_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogChannelMetadataV1 {
    pub schema: ChannelSchema,
    pub channel: ReleaseChannel,
    pub sequence: u64,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub published_at: UtcTimestamp,
    #[serde(rename = "expires", deserialize_with = "iso_utc::deserialize")]
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub target: ChannelTargetV1,
}

/// What a digest-scoped advisory's `sha256` is the digest of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvisoryDigestDomain {
    /// One file of the package.
    FileSha256,
    /// The package's whole content.
    AggregateFiles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvisoryStatus {
    Active,
    Withdrawn,
}

/// One notice about a catalog package. `catalog_id` is what it applies to; `name` is display only.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdvisoryRecordV1 {
    pub advisory_id: String,
    pub catalog_id: String,
    #[serde(default, deserialize_with = "present")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub sha256: Option<Sha256Digest>,
    #[serde(default, deserialize_with = "present")]
    pub digest_domain: Option<AdvisoryDigestDomain>,
    pub reason: String,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub published_at: UtcTimestamp,
    pub status: AdvisoryStatus,
    #[serde(default, deserialize_with = "iso_utc::present")]
    pub withdrawn_at: Option<UtcTimestamp>,
    #[serde(default, deserialize_with = "present")]
    pub superseded_by: Option<String>,
}

impl AdvisoryRecordV1 {
    /// Whether the notice keeps this package content from being activated.
    pub fn denies(&self, id: &PackageId, content: &ContentDigest, files: &[Sha256Digest]) -> bool {
        self.status == AdvisoryStatus::Active
            && self.catalog_id == id.as_str()
            && match (&self.sha256, self.digest_domain) {
                (None, _) | (Some(_), None) => true,
                (Some(digest), Some(AdvisoryDigestDomain::AggregateFiles)) => digest == content.digest(),
                (Some(digest), Some(AdvisoryDigestDomain::FileSha256)) => files.contains(digest),
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogAdvisoriesV1 {
    pub schema: AdvisoriesSchema,
    pub sequence: u64,
    #[serde(deserialize_with = "iso_utc::deserialize")]
    pub published_at: UtcTimestamp,
    #[serde(rename = "expires", deserialize_with = "iso_utc::deserialize")]
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub records: Vec<AdvisoryRecordV1>,
}

impl CatalogAdvisoriesV1 {
    /// The active advisory that denies this package content, if any; `files` are the digests of the
    /// files the package installs.
    pub fn denying_package(
        &self,
        id: &PackageId,
        content: &ContentDigest,
        files: &[Sha256Digest],
    ) -> Option<&AdvisoryRecordV1> {
        self.records.iter().find(|record| record.denies(id, content, files))
    }
}

// ── failures ─────────────────────────────────────────────────────────────────────────────

/// Which document a failure concerns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CatalogDocument {
    Trust,
    Snapshot,
    Advisories,
    Channel,
    Payload,
}

/// Which durable write failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PersistStage {
    Trust,
    Advisories,
    CoherentSet,
}

/// Closed classification of verification failures. Every variant is a security failure: the
/// caller keeps serving the last-known-good coherent set and never falls back to a weaker source.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogTrustError {
    #[error("R1: no usable key verifies the {document:?} signature")]
    SignatureInvalid { document: CatalogDocument },
    #[error("R2: the {document:?} document does not match its schema")]
    SchemaInvalid { document: CatalogDocument },
    #[error("R1: the {document:?} document names a signer other than the verifying key")]
    SignerMismatch { document: CatalogDocument },
    #[error("R3: requested channel {requested:?}, document is for {found:?}")]
    ChannelMismatch { requested: ReleaseChannel, found: ReleaseChannel },
    #[error("R4: the {document:?} document expired")]
    DocumentExpired { document: CatalogDocument, expires_at: UtcTimestamp },
    #[error("R5: {document:?} sequence {candidate} is behind committed {committed}")]
    RollbackDetected { document: CatalogDocument, committed: u64, candidate: u64 },
    #[error("R5: {document:?} replaced at the same sequence {sequence}")]
    ReplacedAtSameSequence { document: CatalogDocument, sequence: u64 },
    #[error("R6: catalog version {candidate} is older than committed {committed}")]
    CatalogVersionRollback { committed: String, candidate: String },
    #[error("R7: content for catalog version {version} was replaced")]
    ContentReplaced { version: String },
    #[error("R8: payload digest does not match the signed channel target")]
    PayloadDigestMismatch { expected: Sha256Digest, actual: Sha256Digest },
    #[error("R8: payload size {actual} does not match the signed {expected}")]
    PayloadSizeMismatch { expected: u64, actual: u64 },
    #[error("R10: unknown signing key")]
    UnknownKey { key_id: SigningKeyId },
    #[error("R10: the signing key is revoked")]
    KeyRevoked { key_id: SigningKeyId },
    #[error("R10: the signing key is not yet valid")]
    KeyNotYetValid { key_id: SigningKeyId },
    #[error("R10: the signing key expired")]
    KeyExpired { key_id: SigningKeyId },
    #[error("R10: the signing key id does not match its public key")]
    KeyBindingMismatch { key_id: SigningKeyId },
    #[error("R11: the payload digest is revoked by the trust document")]
    PayloadRevoked { digest: Sha256Digest },
    #[error("R13: the snapshot has no entry for {document:?}")]
    SnapshotEntryMissing { document: PinnedDocument },
    #[error("R13: the {document:?} bytes or sequence differ from the snapshot pin")]
    SnapshotPinMismatch { document: PinnedDocument },
    #[error("R14: advisory {advisory_id} was removed or rewritten")]
    AdvisoryRetentionViolated { advisory_id: String },
    #[error("R14: the advisories document is internally inconsistent")]
    AdvisoriesInconsistent,
    #[error("no verifiable trust document is available")]
    NoTrust,
    #[error("no coherent catalog set is committed for this channel")]
    NoLastKnownGood,
    #[error("the coherent set is newer than the persisted advisory deny-list")]
    AdvisoriesNotPersisted,
    #[error("persisting the {stage:?} failed")]
    PersistenceFailed { stage: PersistStage, ambiguous: bool },
}

// ── verified state ───────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedTrust {
    pub document: CatalogTrustV1,
    pub signed: SignedDocument,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedAdvisories {
    pub document: CatalogAdvisoriesV1,
    pub signed: SignedDocument,
}

/// One channel's verified snapshot, channel metadata and payload. The trust and advisories it
/// was verified against are the committed ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoherentCatalogSet {
    pub channel: ReleaseChannel,
    pub snapshot: CatalogSnapshotV1,
    pub snapshot_signed: SignedDocument,
    pub metadata: CatalogChannelMetadataV1,
    pub metadata_signed: SignedDocument,
    pub payload: SignedDocument,
}

impl CoherentCatalogSet {
    pub fn payload_digest(&self) -> Sha256Digest {
        self.payload.digest()
    }
}

/// One refresh's fetched documents. `trust: None` re-uses the committed trust.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogCandidate {
    pub channel: ReleaseChannel,
    pub trust: Option<SignedDocument>,
    pub snapshot: SignedDocument,
    pub advisories: SignedDocument,
    pub metadata: SignedDocument,
    pub payload: SignedDocument,
}

#[derive(Clone, Copy)]
struct DocPolicy {
    require_unexpired: bool,
    require_window: bool,
}

const FRESH: DocPolicy = DocPolicy { require_unexpired: true, require_window: true };
/// Cached content: only expiry and key windows relax; revocation and pins still hold (LKG).
const CACHED: DocPolicy = DocPolicy { require_unexpired: false, require_window: false };

fn parse<T: DeserializeOwned>(body: &[u8], document: CatalogDocument) -> Result<T, CatalogTrustError> {
    serde_json::from_slice(body).map_err(|_| CatalogTrustError::SchemaInvalid { document })
}

/// The `keyId` a document claims, read before its signature is checked to pick the key.
fn claimed_key_id(body: &[u8], document: CatalogDocument) -> Result<SigningKeyId, CatalogTrustError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Claim {
        key_id: SigningKeyId,
    }
    parse::<Claim>(body, document).map(|claim| claim.key_id)
}

/// A key id is an index, not evidence: it must be the SHA-256 of the key's SPKI.
fn key_binding_holds(key_id: &SigningKeyId, public_key_hex: &str) -> bool {
    public_key_hex.len() == 64
        && decode_lower_hex(public_key_hex).is_some_and(|raw| sha256(&ed25519_spki(&raw)).to_hex() == key_id.as_str())
}

/// A usable trust key as the verifier takes it.
struct UsableKey {
    id: SigningKeyId,
    public_key_hex: String,
}

/// Lowest key id string accepted: 64 lowercase hex characters.
fn key_id_form(key_id: &SigningKeyId) -> bool {
    Sha256Digest::parse_hex(key_id.as_str()).is_ok()
}

/// R10: the usable key for `key_id` in `trust`.
fn lookup_key(
    trust: &CatalogTrustV1,
    key_id: &SigningKeyId,
    now: UtcTimestamp,
    policy: DocPolicy,
) -> Result<UsableKey, CatalogTrustError> {
    let key = trust
        .keys
        .iter()
        .find(|key| &key.key_id == key_id)
        .ok_or_else(|| CatalogTrustError::UnknownKey { key_id: key_id.clone() })?;
    if key.status == TrustKeyStatus::Revoked {
        return Err(CatalogTrustError::KeyRevoked { key_id: key_id.clone() });
    }
    if policy.require_window {
        if now < key.not_before {
            return Err(CatalogTrustError::KeyNotYetValid { key_id: key_id.clone() });
        }
        if key.not_after.is_some_and(|end| now >= end) {
            return Err(CatalogTrustError::KeyExpired { key_id: key_id.clone() });
        }
    }
    raw_ed25519_key(&key.public_key)
        .map(|raw| UsableKey { id: key.key_id.clone(), public_key_hex: encode_lower_hex(&raw) })
        .filter(|usable| key_binding_holds(&usable.id, &usable.public_key_hex))
        .ok_or_else(|| CatalogTrustError::KeyBindingMismatch { key_id: key_id.clone() })
}

fn usable_keys(trust: &CatalogTrustV1, now: UtcTimestamp, policy: DocPolicy) -> Vec<UsableKey> {
    trust.keys.iter().filter_map(|key| lookup_key(trust, &key.key_id, now, policy).ok()).collect()
}

fn check_expiry(
    document: CatalogDocument,
    expires_at: UtcTimestamp,
    now: UtcTimestamp,
    policy: DocPolicy,
) -> Result<(), CatalogTrustError> {
    if policy.require_unexpired && now >= expires_at {
        return Err(CatalogTrustError::DocumentExpired { document, expires_at });
    }
    Ok(())
}

/// Verifies a document signed by a key the trust document routes to by its claimed `keyId`.
fn verify_routed<T: DeserializeOwned>(
    signed: &SignedDocument,
    document: CatalogDocument,
    trust: &CatalogTrustV1,
    now: UtcTimestamp,
    policy: DocPolicy,
    verifier: &dyn SignatureVerifierPort,
) -> Result<T, CatalogTrustError> {
    let key_id = claimed_key_id(&signed.body, document)?;
    let key = lookup_key(trust, &key_id, now, policy)?;
    if !verifier.verify_ed25519(&key.public_key_hex, &signed.body, &signed.signature_hex) {
        return Err(CatalogTrustError::SignatureInvalid { document });
    }
    parse(&signed.body, document)
}

fn check_sequence(document: CatalogDocument, sequence: u64) -> Result<(), CatalogTrustError> {
    if sequence == 0 {
        return Err(CatalogTrustError::SchemaInvalid { document });
    }
    Ok(())
}

/// R5 against a committed high-water mark: behind is a rollback; equal is accepted only with
/// identical bytes (idempotent replay), never as a replacement.
fn check_monotonic(
    document: CatalogDocument,
    committed: Option<(u64, Sha256Digest)>,
    candidate: u64,
    candidate_digest: &Sha256Digest,
) -> Result<(), CatalogTrustError> {
    let Some((sequence, digest)) = committed else {
        return Ok(());
    };
    if candidate < sequence {
        return Err(CatalogTrustError::RollbackDetected { document, committed: sequence, candidate });
    }
    if candidate == sequence && &digest != candidate_digest {
        return Err(CatalogTrustError::ReplacedAtSameSequence { document, sequence });
    }
    Ok(())
}

fn check_pin(
    snapshot: &CatalogSnapshotV1,
    channel: ReleaseChannel,
    document: PinnedDocument,
    body_digest: &Sha256Digest,
    sequence: u64,
) -> Result<(), CatalogTrustError> {
    let pin = snapshot.pin(document, channel).ok_or(CatalogTrustError::SnapshotEntryMissing { document })?;
    if &pin.sha256 != body_digest || pin.sequence != sequence {
        return Err(CatalogTrustError::SnapshotPinMismatch { document });
    }
    Ok(())
}

fn advisory_id_form(id: &str) -> bool {
    id.strip_prefix("adv-").is_some_and(|rest| {
        rest.len() <= 64
            && rest.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && rest.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

fn catalog_id_form(id: &str) -> bool {
    id.split_once(':').is_some_and(|(kind, name)| {
        matches!(kind, "package" | "mcp" | "skill" | "plugin" | "bundle" | "agent" | "cloud")
            && name.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

/// R2: the text forms the advisories schema fixes.
fn advisories_form(document: &CatalogAdvisoriesV1) -> bool {
    // The schema counts UTF-16 units, as every JSON-schema validator in JavaScript does.
    let sized = |text: &str, max: usize| !text.is_empty() && text.encode_utf16().count() <= max;
    document.records.iter().all(|record| {
        advisory_id_form(&record.advisory_id)
            && catalog_id_form(&record.catalog_id)
            && record.name.as_deref().is_none_or(|name| sized(name, 200))
            && sized(&record.reason, 500)
            && record.superseded_by.as_deref().is_none_or(advisory_id_form)
    })
}

/// R14: ids are unique, a withdrawal is dated exactly when withdrawn, a digest names its domain and
/// a successor exists.
fn advisories_consistent(document: &CatalogAdvisoriesV1) -> bool {
    let ids: BTreeSet<&str> = document.records.iter().map(|record| record.advisory_id.as_str()).collect();
    ids.len() == document.records.len()
        && document.records.iter().all(|record| {
            (record.status == AdvisoryStatus::Withdrawn) == record.withdrawn_at.is_some()
                && (record.sha256.is_none() || record.digest_domain.is_some())
                && record.superseded_by.as_deref().is_none_or(|next| ids.contains(next))
        })
}

/// R14 retention: committed records are never removed or rewritten, and a withdrawal is final.
fn check_retention(previous: &CatalogAdvisoriesV1, next: &CatalogAdvisoriesV1) -> Result<(), CatalogTrustError> {
    for old in &previous.records {
        let violated = || CatalogTrustError::AdvisoryRetentionViolated { advisory_id: old.advisory_id.clone() };
        let new = next.records.iter().find(|record| record.advisory_id == old.advisory_id).ok_or_else(violated)?;
        let fixed = |record: &AdvisoryRecordV1| {
            (
                record.catalog_id.clone(),
                record.name.clone(),
                record.sha256,
                record.digest_domain,
                record.reason.clone(),
                record.published_at,
            )
        };
        if fixed(new) != fixed(old) {
            return Err(violated());
        }
        let withdrawal = |record: &AdvisoryRecordV1| (record.status, record.withdrawn_at, record.superseded_by.clone());
        if old.status == AdvisoryStatus::Withdrawn && withdrawal(new) != withdrawal(old) {
            return Err(violated());
        }
    }
    Ok(())
}

fn target_form(target: &ChannelTargetV1) -> bool {
    let version_ok = target.catalog_version.len() <= 64
        && target.catalog_version.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        && target
            .catalog_version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    version_ok && target.bytes > 0 && target.url.starts_with("https://") && target.sig_url.starts_with("https://")
}

/// A version segment as the catalog's own comparison reads it: JavaScript's `Number(segment)`, when
/// that is finite. Segments are ASCII letters, digits and `_`.
fn segment_number(segment: &str) -> Option<f64> {
    let radix = [("0x", 16), ("0o", 8), ("0b", 2)]
        .into_iter()
        .find_map(|(prefix, radix)| Some((segment.to_ascii_lowercase().strip_prefix(prefix)?.to_owned(), radix)));
    if let Some((digits, radix)) = radix {
        let digits: Vec<u32> = digits.chars().map(|digit| digit.to_digit(radix)).collect::<Option<_>>()?;
        let value = digits.iter().fold(0.0, |value, digit| value * f64::from(radix) + f64::from(*digit));
        return (!digits.is_empty() && value.is_finite()).then_some(value);
    }
    let decimal = segment.starts_with(|first: char| first.is_ascii_digit())
        && segment.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'e' | b'E'));
    segment.parse().ok().filter(|value: &f64| decimal && value.is_finite())
}

/// Segment-wise, numeric-aware version order: `2026-07-05.10` follows `2026-07-05.9`. The rules are
/// `catalogVersionLess` of the desktop client, which the publisher shares: segments split on `.`
/// and `-`; two numbers compare by value, anything else byte-wise.
pub fn version_less(left: &str, right: &str) -> bool {
    let split = |value: &str| value.split(['.', '-']).map(str::to_owned).collect::<Vec<_>>();
    let (lhs, rhs) = (split(left), split(right));
    for index in 0..lhs.len().max(rhs.len()) {
        let x = lhs.get(index).map_or("", String::as_str);
        let y = rhs.get(index).map_or("", String::as_str);
        if let (Some(x), Some(y)) = (segment_number(x), segment_number(y)) {
            if x < y || y < x {
                return x < y;
            }
        } else if x != y {
            return x < y;
        }
    }
    false
}

/// Committed high-water marks and the last-known-good set per channel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommittedChannel {
    pub snapshot: Option<(u64, Sha256Digest)>,
    pub metadata: Option<(u64, Sha256Digest)>,
    pub last_known_good: Option<CoherentCatalogSet>,
}

/// Verification state machine. Mutations happen only after the matching durable write succeeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogTrustState {
    roots: Vec<TrustRoot>,
    /// The last trust document a root signed itself. It names the key that signed the one held now, if that is
    /// another.
    anchor: Option<SignedDocument>,
    trust: Option<VerifiedTrust>,
    advisories: Option<VerifiedAdvisories>,
    channels: BTreeMap<String, CommittedChannel>,
}

fn channel_key(channel: ReleaseChannel) -> String {
    format!("{channel:?}")
}

impl CatalogTrustState {
    pub const fn new(roots: Vec<TrustRoot>) -> Self {
        Self { roots, anchor: None, trust: None, advisories: None, channels: BTreeMap::new() }
    }

    pub const fn committed_trust(&self) -> Option<&VerifiedTrust> {
        self.trust.as_ref()
    }

    /// What a kept publication needs to be [taken up](Self::restore) again beside its own documents.
    pub const fn anchor(&self) -> Option<&SignedDocument> {
        self.anchor.as_ref()
    }

    fn commit_trust(&mut self, trust: VerifiedTrust) {
        if self.roots.iter().any(|root| root.key_id == trust.document.key_id) {
            self.anchor = Some(trust.signed.clone());
        }
        self.trust = Some(trust);
    }

    pub const fn committed_advisories(&self) -> Option<&VerifiedAdvisories> {
        self.advisories.as_ref()
    }

    pub fn committed_channel(&self, channel: ReleaseChannel) -> Option<&CommittedChannel> {
        self.channels.get(&channel_key(channel))
    }

    /// Trust: a candidate key verifies the exact bytes (R1), the schema holds (R2), the named
    /// signer is the verifying key, the signer is registered, unrevoked and in window in the
    /// document itself (R10), the document is unexpired (R4) and does not go backwards (R5).
    fn verify_trust(
        &self,
        signed: &SignedDocument,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedTrust, CatalogTrustError> {
        let committed = self.trust.iter().flat_map(|trust| usable_keys(&trust.document, now, policy));
        let signer = self
            .roots
            .iter()
            .map(|root| UsableKey { id: root.key_id.clone(), public_key_hex: root.public_key_hex.clone() })
            .chain(committed)
            .filter(|key| key_binding_holds(&key.id, &key.public_key_hex))
            .find(|key| verifier.verify_ed25519(&key.public_key_hex, &signed.body, &signed.signature_hex))
            .map(|key| key.id)
            .ok_or(CatalogTrustError::SignatureInvalid { document: CatalogDocument::Trust })?;
        let document: CatalogTrustV1 = parse(&signed.body, CatalogDocument::Trust)?;
        check_sequence(CatalogDocument::Trust, document.sequence)?;
        if document.keys.is_empty()
            || !key_id_form(&document.key_id)
            || document.keys.iter().any(|key| !key_id_form(&key.key_id))
            || document
                .revoked_targets
                .iter()
                .any(|target| target.reason.is_empty() || target.reason.encode_utf16().count() > 500)
        {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Trust });
        }
        if document.key_id != signer {
            return Err(CatalogTrustError::SignerMismatch { document: CatalogDocument::Trust });
        }
        lookup_key(&document, &document.key_id, now, policy)?;
        check_expiry(CatalogDocument::Trust, document.expires_at, now, policy)?;
        let committed = self.trust.as_ref().map(|trust| (trust.document.sequence, trust.signed.digest()));
        check_monotonic(CatalogDocument::Trust, committed, document.sequence, &signed.digest())?;
        Ok(VerifiedTrust { document, signed: signed.clone() })
    }

    fn verify_snapshot(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CatalogSnapshotV1, CatalogTrustError> {
        let snapshot: CatalogSnapshotV1 =
            verify_routed(&candidate.snapshot, CatalogDocument::Snapshot, &trust.document, now, policy, verifier)?;
        check_sequence(CatalogDocument::Snapshot, snapshot.sequence)?;
        if snapshot.pins().any(|pin| pin.sequence == 0) {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Snapshot });
        }
        check_expiry(CatalogDocument::Snapshot, snapshot.expires_at, now, policy)?;
        let committed = self.committed_channel(candidate.channel).and_then(|channel| channel.snapshot);
        check_monotonic(CatalogDocument::Snapshot, committed, snapshot.sequence, &candidate.snapshot.digest())?;
        let trust_digest = trust.signed.digest();
        check_pin(&snapshot, candidate.channel, PinnedDocument::Trust, &trust_digest, trust.document.sequence)?;
        Ok(snapshot)
    }

    fn verify_advisories(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        snapshot: &CatalogSnapshotV1,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedAdvisories, CatalogTrustError> {
        let document: CatalogAdvisoriesV1 =
            verify_routed(&candidate.advisories, CatalogDocument::Advisories, &trust.document, now, policy, verifier)?;
        check_sequence(CatalogDocument::Advisories, document.sequence)?;
        if !advisories_form(&document) {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Advisories });
        }
        check_expiry(CatalogDocument::Advisories, document.expires_at, now, policy)?;
        if !advisories_consistent(&document) {
            return Err(CatalogTrustError::AdvisoriesInconsistent);
        }
        let digest = candidate.advisories.digest();
        check_pin(snapshot, candidate.channel, PinnedDocument::Advisories, &digest, document.sequence)?;
        let committed = self.advisories.as_ref().map(|item| (item.document.sequence, item.signed.digest()));
        check_monotonic(CatalogDocument::Advisories, committed, document.sequence, &digest)?;
        if let Some(previous) = &self.advisories {
            check_retention(&previous.document, &document)?;
        }
        Ok(VerifiedAdvisories { document, signed: candidate.advisories.clone() })
    }

    fn verify_metadata(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        snapshot: &CatalogSnapshotV1,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CatalogChannelMetadataV1, CatalogTrustError> {
        let metadata: CatalogChannelMetadataV1 =
            verify_routed(&candidate.metadata, CatalogDocument::Channel, &trust.document, now, policy, verifier)?;
        check_sequence(CatalogDocument::Channel, metadata.sequence)?;
        if !target_form(&metadata.target) {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Channel });
        }
        if metadata.channel != candidate.channel {
            return Err(CatalogTrustError::ChannelMismatch { requested: candidate.channel, found: metadata.channel });
        }
        check_expiry(CatalogDocument::Channel, metadata.expires_at, now, policy)?;
        let digest = candidate.metadata.digest();
        check_pin(snapshot, candidate.channel, PinnedDocument::Channel, &digest, metadata.sequence)?;
        let committed = self.committed_channel(candidate.channel);
        check_monotonic(
            CatalogDocument::Channel,
            committed.and_then(|item| item.metadata),
            metadata.sequence,
            &digest,
        )?;
        if let Some(previous) = committed.and_then(|item| item.last_known_good.as_ref())
            && previous.metadata_signed.body != candidate.metadata.body
        {
            let (old, new) = (&previous.metadata.target, &metadata.target);
            if version_less(&new.catalog_version, &old.catalog_version) {
                return Err(CatalogTrustError::CatalogVersionRollback {
                    committed: old.catalog_version.clone(),
                    candidate: new.catalog_version.clone(),
                });
            }
            if new.catalog_version == old.catalog_version && new.sha256 != old.sha256 {
                return Err(CatalogTrustError::ContentReplaced { version: new.catalog_version.clone() });
            }
        }
        // Revocation is judged on the payload digest, which R8 binds to this target.
        Ok(metadata)
    }

    /// R8 exact digest and size, R1 signature by any usable trust key, R11 revocation. Advisories
    /// name packages, not payloads: [`CatalogAdvisoriesV1::denying_package`] judges those.
    fn verify_payload(
        payload: &SignedDocument,
        target: &ChannelTargetV1,
        trust: &CatalogTrustV1,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<(), CatalogTrustError> {
        let actual = payload.digest();
        if actual != target.sha256 {
            return Err(CatalogTrustError::PayloadDigestMismatch { expected: target.sha256, actual });
        }
        let size = payload.body.len() as u64;
        if size != target.bytes {
            return Err(CatalogTrustError::PayloadSizeMismatch { expected: target.bytes, actual: size });
        }
        if !usable_keys(trust, now, policy)
            .iter()
            .any(|key| verifier.verify_ed25519(&key.public_key_hex, &payload.body, &payload.signature_hex))
        {
            return Err(CatalogTrustError::SignatureInvalid { document: CatalogDocument::Payload });
        }
        if trust.revoked_targets.iter().any(|revoked| revoked.sha256 == actual) {
            return Err(CatalogTrustError::PayloadRevoked { digest: actual });
        }
        Ok(())
    }

    fn effective_trust(
        &self,
        candidate: &CatalogCandidate,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedTrust, CatalogTrustError> {
        match &candidate.trust {
            Some(signed) => self.verify_trust(signed, now, policy, verifier),
            None => {
                let committed = self.trust.clone().ok_or(CatalogTrustError::NoTrust)?;
                // A committed trust anchors new state only while unexpired and self-consistent (R4).
                lookup_key(&committed.document, &committed.document.key_id, now, policy)?;
                check_expiry(CatalogDocument::Trust, committed.document.expires_at, now, policy)?;
                Ok(committed)
            }
        }
    }

    /// Verifies a candidate without changing any state.
    pub fn verify(
        &self,
        candidate: &CatalogCandidate,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CoherentCatalogSet, CatalogTrustError> {
        let now = clock.now_utc();
        let trust = self.effective_trust(candidate, now, FRESH, verifier)?;
        let snapshot = self.verify_snapshot(candidate, &trust, now, FRESH, verifier)?;
        self.verify_advisories(candidate, &trust, &snapshot, now, FRESH, verifier)?;
        self.coherent_set(candidate, &trust, snapshot, now, FRESH, verifier)
    }

    /// Where the signed channel document says the payload of `candidate` is, once every document
    /// that vouches for it verified. The payload itself is not read, so this answers before it is
    /// fetched: nothing unverified ever decides which address is asked. Changes no state.
    pub fn target(
        &self,
        candidate: &CatalogCandidate,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<ChannelTargetV1, CatalogTrustError> {
        let now = clock.now_utc();
        let trust = self.effective_trust(candidate, now, FRESH, verifier)?;
        let snapshot = self.verify_snapshot(candidate, &trust, now, FRESH, verifier)?;
        self.verify_advisories(candidate, &trust, &snapshot, now, FRESH, verifier)?;
        Ok(self.verify_metadata(candidate, &trust, &snapshot, now, FRESH, verifier)?.target)
    }

    fn coherent_set(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        snapshot: CatalogSnapshotV1,
        now: UtcTimestamp,
        policy: DocPolicy,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CoherentCatalogSet, CatalogTrustError> {
        let metadata = self.verify_metadata(candidate, trust, &snapshot, now, policy, verifier)?;
        Self::verify_payload(&candidate.payload, &metadata.target, &trust.document, now, policy, verifier)?;
        Ok(CoherentCatalogSet {
            channel: candidate.channel,
            snapshot,
            snapshot_signed: candidate.snapshot.clone(),
            metadata,
            metadata_signed: candidate.metadata.clone(),
            payload: candidate.payload.clone(),
        })
    }

    /// Verifies and commits a candidate. A new trust document and the advisory deny-list are
    /// each persisted and committed as soon as they verify, so a revocation or pull holds even
    /// when the channel content is later rejected. The coherent set commits last; any failure
    /// leaves the previous last-known-good set in place.
    pub fn advance(
        &mut self,
        candidate: &CatalogCandidate,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
        store: &dyn CatalogStorePort,
    ) -> Result<CoherentCatalogSet, CatalogTrustError> {
        let now = clock.now_utc();
        let trust = self.effective_trust(candidate, now, FRESH, verifier)?;
        if candidate.trust.is_some() && self.trust.as_ref() != Some(&trust) {
            persist(store.persist_trust(&trust.signed), PersistStage::Trust)?;
            self.commit_trust(trust.clone());
        }
        let snapshot = self.verify_snapshot(candidate, &trust, now, FRESH, verifier)?;
        let advisories = self.verify_advisories(candidate, &trust, &snapshot, now, FRESH, verifier)?;
        if self.advisories.as_ref() != Some(&advisories) {
            // Never serve content newer than an unpersisted deny-list: persist, then commit.
            persist(store.persist_advisories(&advisories.signed), PersistStage::Advisories)?;
            self.advisories = Some(advisories.clone());
        }
        let set = self.coherent_set(candidate, &trust, snapshot, now, FRESH, verifier)?;
        persist(store.persist_coherent_set(&set), PersistStage::CoherentSet)?;
        self.commit(&set);
        Ok(set)
    }

    fn commit(&mut self, set: &CoherentCatalogSet) {
        let entry = self.channels.entry(channel_key(set.channel)).or_default();
        entry.snapshot = Some((set.snapshot.sequence, set.snapshot_signed.digest()));
        entry.metadata = Some((set.metadata.sequence, set.metadata_signed.digest()));
        entry.last_known_good = Some(set.clone());
    }

    /// Takes up a publication that was verified and kept before, or came with the app: every signature, pin
    /// and revocation holds as for a fetched one, and only the expiry and the windows of the keys do not count.
    /// Its trust is signed by a root, or by a key the trust document `anchor` names, which a root signed. It is
    /// all of it or nothing, and nothing is written.
    pub fn restore(
        &mut self,
        kept: &CatalogCandidate,
        anchor: Option<&SignedDocument>,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CoherentCatalogSet, CatalogTrustError> {
        let mut state = self.clone();
        let of_a_root = Self::new(self.roots.clone());
        let anchor = anchor.and_then(|anchor| of_a_root.verify_trust(anchor, now, CACHED, verifier).ok());
        let held = self.trust.as_ref().map(|trust| trust.document.sequence);
        // An earlier one than is held says nothing that one does not.
        if let Some(anchor) = anchor.filter(|anchor| held < Some(anchor.document.sequence)) {
            state.commit_trust(anchor);
        }
        let trust = state.effective_trust(kept, now, CACHED, verifier)?;
        let snapshot = state.verify_snapshot(kept, &trust, now, CACHED, verifier)?;
        let advisories = state.verify_advisories(kept, &trust, &snapshot, now, CACHED, verifier)?;
        let set = state.coherent_set(kept, &trust, snapshot, now, CACHED, verifier)?;
        state.commit_trust(trust);
        state.advisories = Some(advisories);
        state.commit(&set);
        *self = state;
        Ok(set)
    }

    /// The committed set for `channel`, re-verified against the committed trust and advisories.
    /// Expiry and key windows relax for cached content; revoked keys, revoked payloads and a
    /// deny-list older than the one the set was published with still reject it.
    pub fn last_known_good(
        &self,
        channel: ReleaseChannel,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<&CoherentCatalogSet, CatalogTrustError> {
        let set = self
            .committed_channel(channel)
            .and_then(|item| item.last_known_good.as_ref())
            .ok_or(CatalogTrustError::NoLastKnownGood)?;
        self.vouches_for(set, clock.now_utc(), verifier)?;
        Ok(set)
    }

    /// Whether the committed trust and advisories still hold for `set`, which was committed before.
    pub fn vouches_for(
        &self,
        set: &CoherentCatalogSet,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<(), CatalogTrustError> {
        let trust = self.trust.as_ref().ok_or(CatalogTrustError::NoTrust)?;
        let advisories = self.advisories.as_ref().ok_or(CatalogTrustError::AdvisoriesNotPersisted)?;
        if advisories.document.sequence < set.snapshot.entries.advisories.sequence {
            return Err(CatalogTrustError::AdvisoriesNotPersisted);
        }
        verify_routed::<CatalogSnapshotV1>(
            &set.snapshot_signed,
            CatalogDocument::Snapshot,
            &trust.document,
            now,
            CACHED,
            verifier,
        )?;
        verify_routed::<CatalogChannelMetadataV1>(
            &set.metadata_signed,
            CatalogDocument::Channel,
            &trust.document,
            now,
            CACHED,
            verifier,
        )?;
        Self::verify_payload(&set.payload, &set.metadata.target, &trust.document, now, CACHED, verifier)
    }
}

fn persist(result: Result<(), MutationFailure<StorageFailure>>, stage: PersistStage) -> Result<(), CatalogTrustError> {
    result.map_err(|failure| CatalogTrustError::PersistenceFailed { stage, ambiguous: failure.is_ambiguous() })
}

#[cfg(test)]
mod tests;
