//! TUF-lite signed catalog verification (T08, `catalog-channels` R1–R14 parity).
//!
//! Mirrors the consumer-side order of `packages/ui-mac/src/main/catalog-channels.ts`:
//! trust (verified by a built-in root or a usable committed trust key, persisted at once so
//! revocations hold offline) → snapshot (pins the exact trust bytes) → advisories (pinned by the
//! snapshot, append-only, persisted before any content they govern is served) → channel metadata
//! (pinned by the snapshot; sequence, version and replacement checks) → payload (exact digest
//! and size, signed by a usable trust key, not revoked or pulled) → one coherent set committed.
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

/// One signing key; usable inside `[not_before, expires_at)` unless revoked.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrustKeyV1 {
    pub key_id: SigningKeyId,
    pub public_key_hex: String,
    pub not_before: UtcTimestamp,
    pub expires_at: UtcTimestamp,
    pub revoked: bool,
}

/// A catalog payload digest withdrawn by the trust document (R11).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevokedTargetV1 {
    pub sha256: Sha256Digest,
    pub reason: String,
    pub revoked_at: UtcTimestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogTrustV1 {
    pub schema: TrustSchema,
    pub sequence: u64,
    pub published_at: UtcTimestamp,
    pub expires_at: UtcTimestamp,
    /// The key that signed this document.
    pub key_id: SigningKeyId,
    pub keys: Vec<TrustKeyV1>,
    pub revoked_targets: Vec<RevokedTargetV1>,
}

/// Members a snapshot pins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogSnapshotV1 {
    pub schema: SnapshotSchema,
    pub channel: ReleaseChannel,
    pub sequence: u64,
    pub published_at: UtcTimestamp,
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub targets: BTreeMap<PinnedDocument, SnapshotPin>,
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
    pub published_at: UtcTimestamp,
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub target: ChannelTargetV1,
}

/// Versions `[introduced, fixed)`; a missing bound is unbounded.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRange {
    #[serde(default)]
    pub introduced: Option<String>,
    #[serde(default)]
    pub fixed: Option<String>,
}

impl VersionRange {
    pub fn contains(&self, version: &str) -> bool {
        self.introduced.as_deref().is_none_or(|low| !version_less(version, low))
            && self.fixed.as_deref().is_none_or(|high| version_less(version, high))
    }
}

/// What an advisory pulls.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AdvisorySubject {
    ContentDigest {
        digest: ContentDigest,
    },
    PackageVersions {
        #[serde(rename = "packageId")]
        package_id: PackageId,
        range: VersionRange,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdvisoryRecordV1 {
    pub advisory_id: String,
    pub subject: AdvisorySubject,
    pub reason: String,
    pub published_at: UtcTimestamp,
    #[serde(default)]
    pub withdrawn_at: Option<UtcTimestamp>,
}

impl AdvisoryRecordV1 {
    pub const fn active(&self) -> bool {
        self.withdrawn_at.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogAdvisoriesV1 {
    pub schema: AdvisoriesSchema,
    pub sequence: u64,
    pub published_at: UtcTimestamp,
    pub expires_at: UtcTimestamp,
    pub key_id: SigningKeyId,
    pub records: Vec<AdvisoryRecordV1>,
}

impl CatalogAdvisoriesV1 {
    /// The active advisory that pulls this digest, if any.
    pub fn pulling_digest(&self, digest: &Sha256Digest) -> Option<&AdvisoryRecordV1> {
        self.records.iter().find(|record| {
            record.active()
                && matches!(&record.subject, AdvisorySubject::ContentDigest { digest: pulled } if pulled.digest() == digest)
        })
    }

    /// The active advisory that denies this package version or content, if any.
    pub fn denying_package(&self, id: &PackageId, version: &str, content: &ContentDigest) -> Option<&AdvisoryRecordV1> {
        self.records.iter().find(|record| {
            record.active()
                && match &record.subject {
                    AdvisorySubject::ContentDigest { digest } => digest == content,
                    AdvisorySubject::PackageVersions { package_id, range } => {
                        package_id == id && range.contains(version)
                    }
                }
        })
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
    #[error("the payload digest is pulled by an advisory")]
    PayloadPulledByAdvisory { advisory_id: String },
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

/// A key id is an index, not evidence: it must be the SHA-256 of the public key bytes.
fn key_binding_holds(key_id: &SigningKeyId, public_key_hex: &str) -> bool {
    public_key_hex.len() == 64
        && decode_lower_hex(public_key_hex).is_some_and(|bytes| sha256(&bytes).to_hex() == key_id.as_str())
}

/// Lowest key id string accepted: 64 lowercase hex characters.
fn key_id_form(key_id: &SigningKeyId) -> bool {
    Sha256Digest::parse_hex(key_id.as_str()).is_ok()
}

/// R10: the usable key for `key_id` in `trust`.
fn lookup_key<'a>(
    trust: &'a CatalogTrustV1,
    key_id: &SigningKeyId,
    now: UtcTimestamp,
    policy: DocPolicy,
) -> Result<&'a TrustKeyV1, CatalogTrustError> {
    let key = trust
        .keys
        .iter()
        .find(|key| &key.key_id == key_id)
        .ok_or_else(|| CatalogTrustError::UnknownKey { key_id: key_id.clone() })?;
    if key.revoked {
        return Err(CatalogTrustError::KeyRevoked { key_id: key_id.clone() });
    }
    if policy.require_window {
        if now < key.not_before {
            return Err(CatalogTrustError::KeyNotYetValid { key_id: key_id.clone() });
        }
        if now >= key.expires_at {
            return Err(CatalogTrustError::KeyExpired { key_id: key_id.clone() });
        }
    }
    if !key_binding_holds(&key.key_id, &key.public_key_hex) {
        return Err(CatalogTrustError::KeyBindingMismatch { key_id: key_id.clone() });
    }
    Ok(key)
}

fn usable_keys(trust: &CatalogTrustV1, now: UtcTimestamp, policy: DocPolicy) -> Vec<&TrustKeyV1> {
    trust.keys.iter().filter(|key| lookup_key(trust, &key.key_id, now, policy).is_ok()).collect()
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
    document: PinnedDocument,
    body_digest: &Sha256Digest,
    sequence: u64,
) -> Result<(), CatalogTrustError> {
    let pin = snapshot.targets.get(&document).ok_or(CatalogTrustError::SnapshotEntryMissing { document })?;
    if &pin.sha256 != body_digest || pin.sequence != sequence {
        return Err(CatalogTrustError::SnapshotPinMismatch { document });
    }
    Ok(())
}

fn advisories_consistent(document: &CatalogAdvisoriesV1) -> bool {
    let mut ids = BTreeSet::new();
    document.records.iter().all(|record| {
        let id_ok = record.advisory_id.starts_with("adv-")
            && record.advisory_id.len() <= 68
            && record
                .advisory_id
                .bytes()
                .skip(4)
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && record.advisory_id.len() > 4;
        let reason_ok = !record.reason.is_empty() && record.reason.chars().count() <= 500;
        id_ok && reason_ok && ids.insert(record.advisory_id.as_str())
    })
}

/// R14 retention: committed records are never removed or rewritten, and a withdrawal is final.
fn check_retention(previous: &CatalogAdvisoriesV1, next: &CatalogAdvisoriesV1) -> Result<(), CatalogTrustError> {
    for old in &previous.records {
        let violated = || CatalogTrustError::AdvisoryRetentionViolated { advisory_id: old.advisory_id.clone() };
        let new = next.records.iter().find(|record| record.advisory_id == old.advisory_id).ok_or_else(violated)?;
        if new.subject != old.subject || new.reason != old.reason || new.published_at != old.published_at {
            return Err(violated());
        }
        if old.withdrawn_at.is_some() && new.withdrawn_at != old.withdrawn_at {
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

/// Segment-wise, numeric-aware version order: `2026-07-05.10` follows `2026-07-05.9`.
/// Segments split on `.` and `-`; all-digit segments compare by value, others byte-wise.
pub fn version_less(left: &str, right: &str) -> bool {
    let split = |value: &str| value.split(['.', '-']).map(str::to_owned).collect::<Vec<_>>();
    let (lhs, rhs) = (split(left), split(right));
    for index in 0..lhs.len().max(rhs.len()) {
        let x = lhs.get(index).map_or("", String::as_str);
        let y = rhs.get(index).map_or("", String::as_str);
        let numeric = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
        if numeric(x) && numeric(y) {
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            match x.len().cmp(&y.len()).then_with(|| x.cmp(y)) {
                std::cmp::Ordering::Equal => continue,
                order => return order.is_lt(),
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
    trust: Option<VerifiedTrust>,
    advisories: Option<VerifiedAdvisories>,
    channels: BTreeMap<String, CommittedChannel>,
}

fn channel_key(channel: ReleaseChannel) -> String {
    format!("{channel:?}")
}

impl CatalogTrustState {
    pub const fn new(roots: Vec<TrustRoot>) -> Self {
        Self { roots, trust: None, advisories: None, channels: BTreeMap::new() }
    }

    pub const fn committed_trust(&self) -> Option<&VerifiedTrust> {
        self.trust.as_ref()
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
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedTrust, CatalogTrustError> {
        let mut candidates: Vec<(&SigningKeyId, &str)> =
            self.roots.iter().map(|root| (&root.key_id, root.public_key_hex.as_str())).collect();
        if let Some(committed) = &self.trust {
            candidates.extend(
                usable_keys(&committed.document, now, FRESH)
                    .into_iter()
                    .map(|key| (&key.key_id, key.public_key_hex.as_str())),
            );
        }
        let signer = candidates
            .into_iter()
            .filter(|(key_id, public_key)| key_binding_holds(key_id, public_key))
            .find(|(_, public_key)| verifier.verify_ed25519(public_key, &signed.body, &signed.signature_hex))
            .map(|(key_id, _)| key_id.clone())
            .ok_or(CatalogTrustError::SignatureInvalid { document: CatalogDocument::Trust })?;
        let document: CatalogTrustV1 = parse(&signed.body, CatalogDocument::Trust)?;
        check_sequence(CatalogDocument::Trust, document.sequence)?;
        if document.keys.is_empty()
            || !key_id_form(&document.key_id)
            || document.keys.iter().any(|key| !key_id_form(&key.key_id) || key.public_key_hex.len() != 64)
            || document.revoked_targets.iter().any(|target| target.reason.is_empty())
        {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Trust });
        }
        if document.key_id != signer {
            return Err(CatalogTrustError::SignerMismatch { document: CatalogDocument::Trust });
        }
        lookup_key(&document, &document.key_id, now, FRESH)?;
        check_expiry(CatalogDocument::Trust, document.expires_at, now, FRESH)?;
        let committed = self.trust.as_ref().map(|trust| (trust.document.sequence, trust.signed.digest()));
        check_monotonic(CatalogDocument::Trust, committed, document.sequence, &signed.digest())?;
        Ok(VerifiedTrust { document, signed: signed.clone() })
    }

    fn verify_snapshot(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CatalogSnapshotV1, CatalogTrustError> {
        let snapshot: CatalogSnapshotV1 =
            verify_routed(&candidate.snapshot, CatalogDocument::Snapshot, &trust.document, now, FRESH, verifier)?;
        check_sequence(CatalogDocument::Snapshot, snapshot.sequence)?;
        if snapshot.targets.values().any(|pin| pin.sequence == 0) {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Snapshot });
        }
        if snapshot.channel != candidate.channel {
            return Err(CatalogTrustError::ChannelMismatch { requested: candidate.channel, found: snapshot.channel });
        }
        check_expiry(CatalogDocument::Snapshot, snapshot.expires_at, now, FRESH)?;
        let committed = self.committed_channel(candidate.channel).and_then(|channel| channel.snapshot);
        check_monotonic(CatalogDocument::Snapshot, committed, snapshot.sequence, &candidate.snapshot.digest())?;
        check_pin(&snapshot, PinnedDocument::Trust, &trust.signed.digest(), trust.document.sequence)?;
        Ok(snapshot)
    }

    fn verify_advisories(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        snapshot: &CatalogSnapshotV1,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedAdvisories, CatalogTrustError> {
        let document: CatalogAdvisoriesV1 =
            verify_routed(&candidate.advisories, CatalogDocument::Advisories, &trust.document, now, FRESH, verifier)?;
        check_sequence(CatalogDocument::Advisories, document.sequence)?;
        check_expiry(CatalogDocument::Advisories, document.expires_at, now, FRESH)?;
        if !advisories_consistent(&document) {
            return Err(CatalogTrustError::AdvisoriesInconsistent);
        }
        let digest = candidate.advisories.digest();
        check_pin(snapshot, PinnedDocument::Advisories, &digest, document.sequence)?;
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
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CatalogChannelMetadataV1, CatalogTrustError> {
        let metadata: CatalogChannelMetadataV1 =
            verify_routed(&candidate.metadata, CatalogDocument::Channel, &trust.document, now, FRESH, verifier)?;
        check_sequence(CatalogDocument::Channel, metadata.sequence)?;
        if !target_form(&metadata.target) {
            return Err(CatalogTrustError::SchemaInvalid { document: CatalogDocument::Channel });
        }
        if metadata.channel != candidate.channel {
            return Err(CatalogTrustError::ChannelMismatch { requested: candidate.channel, found: metadata.channel });
        }
        check_expiry(CatalogDocument::Channel, metadata.expires_at, now, FRESH)?;
        let digest = candidate.metadata.digest();
        check_pin(snapshot, PinnedDocument::Channel, &digest, metadata.sequence)?;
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
        // Revocation and advisories are judged on the payload digest, which R8 binds to this target.
        Ok(metadata)
    }

    /// R8 exact digest and size, R1 signature by any usable trust key, R11 and advisories.
    fn verify_payload(
        payload: &SignedDocument,
        target: &ChannelTargetV1,
        trust: &CatalogTrustV1,
        advisories: &CatalogAdvisoriesV1,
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
        if let Some(record) = advisories.pulling_digest(&actual) {
            return Err(CatalogTrustError::PayloadPulledByAdvisory { advisory_id: record.advisory_id.clone() });
        }
        Ok(())
    }

    fn effective_trust(
        &self,
        candidate: &CatalogCandidate,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<VerifiedTrust, CatalogTrustError> {
        match &candidate.trust {
            Some(signed) => self.verify_trust(signed, now, verifier),
            None => {
                let committed = self.trust.clone().ok_or(CatalogTrustError::NoTrust)?;
                // A committed trust anchors new state only while unexpired and self-consistent (R4).
                lookup_key(&committed.document, &committed.document.key_id, now, FRESH)?;
                check_expiry(CatalogDocument::Trust, committed.document.expires_at, now, FRESH)?;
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
        let trust = self.effective_trust(candidate, now, verifier)?;
        let snapshot = self.verify_snapshot(candidate, &trust, now, verifier)?;
        let advisories = self.verify_advisories(candidate, &trust, &snapshot, now, verifier)?;
        self.coherent_set(candidate, &trust, snapshot, &advisories, now, verifier)
    }

    fn coherent_set(
        &self,
        candidate: &CatalogCandidate,
        trust: &VerifiedTrust,
        snapshot: CatalogSnapshotV1,
        advisories: &VerifiedAdvisories,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<CoherentCatalogSet, CatalogTrustError> {
        let metadata = self.verify_metadata(candidate, trust, &snapshot, now, verifier)?;
        Self::verify_payload(
            &candidate.payload,
            &metadata.target,
            &trust.document,
            &advisories.document,
            now,
            FRESH,
            verifier,
        )?;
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
        let trust = self.effective_trust(candidate, now, verifier)?;
        if candidate.trust.is_some() && self.trust.as_ref() != Some(&trust) {
            persist(store.persist_trust(&trust.signed), PersistStage::Trust)?;
            self.trust = Some(trust.clone());
        }
        let snapshot = self.verify_snapshot(candidate, &trust, now, verifier)?;
        let advisories = self.verify_advisories(candidate, &trust, &snapshot, now, verifier)?;
        if self.advisories.as_ref() != Some(&advisories) {
            // Never serve content newer than an unpersisted deny-list: persist, then commit.
            persist(store.persist_advisories(&advisories.signed), PersistStage::Advisories)?;
            self.advisories = Some(advisories.clone());
        }
        let set = self.coherent_set(candidate, &trust, snapshot, &advisories, now, verifier)?;
        persist(store.persist_coherent_set(&set), PersistStage::CoherentSet)?;
        let entry = self.channels.entry(channel_key(candidate.channel)).or_default();
        entry.snapshot = Some((set.snapshot.sequence, set.snapshot_signed.digest()));
        entry.metadata = Some((set.metadata.sequence, set.metadata_signed.digest()));
        entry.last_known_good = Some(set.clone());
        Ok(set)
    }

    /// The committed set for `channel`, re-verified against the committed trust and advisories.
    /// Expiry and key windows relax for cached content; revoked keys, revoked or pulled payloads
    /// and a deny-list older than the one the set was published with still reject it.
    pub fn last_known_good(
        &self,
        channel: ReleaseChannel,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
    ) -> Result<&CoherentCatalogSet, CatalogTrustError> {
        let now = clock.now_utc();
        let set = self
            .committed_channel(channel)
            .and_then(|item| item.last_known_good.as_ref())
            .ok_or(CatalogTrustError::NoLastKnownGood)?;
        let trust = self.trust.as_ref().ok_or(CatalogTrustError::NoTrust)?;
        let advisories = self.advisories.as_ref().ok_or(CatalogTrustError::AdvisoriesNotPersisted)?;
        let pinned_advisories = set
            .snapshot
            .targets
            .get(&PinnedDocument::Advisories)
            .ok_or(CatalogTrustError::SnapshotEntryMissing { document: PinnedDocument::Advisories })?;
        if advisories.document.sequence < pinned_advisories.sequence {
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
        Self::verify_payload(
            &set.payload,
            &set.metadata.target,
            &trust.document,
            &advisories.document,
            now,
            CACHED,
            verifier,
        )?;
        Ok(set)
    }
}

fn persist(result: Result<(), MutationFailure<StorageFailure>>, stage: PersistStage) -> Result<(), CatalogTrustError> {
    result.map_err(|failure| CatalogTrustError::PersistenceFailed { stage, ambiguous: failure.is_ambiguous() })
}

#[cfg(test)]
mod tests;
