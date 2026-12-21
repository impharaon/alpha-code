//! TUF-lite: rotation through the committed trust, revoked and expired keys, expired
//! documents, sequence rollback and same-sequence replacement, payload digest and size pins,
//! revoked and advisory-pulled payloads, and the deny-list-before-content commit order.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;

use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::AmbiguousCause;
use serde_json::{Value, json};

use super::*;

const T0: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

/// Deterministic stand-in for Ed25519: the signature is SHA-256 over key ‖ NUL ‖ message.
struct FakeEd25519;

fn signature(public_key_hex: &str, message: &[u8]) -> String {
    let mut bytes = public_key_hex.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(message);
    sha256(&bytes).to_hex()
}

impl SignatureVerifierPort for FakeEd25519 {
    fn verify_ed25519(&self, public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
        signature(public_key_hex, message) == signature_hex
    }
}

#[derive(Clone)]
struct Key {
    id: String,
    public: String,
}

impl Key {
    fn named(name: &str) -> Self {
        let public = sha256(name.as_bytes()).to_hex();
        let id = sha256(&decode_lower_hex(&public).unwrap()).to_hex();
        Self { id, public }
    }

    fn root(&self) -> TrustRoot {
        TrustRoot { key_id: SigningKeyId::new(self.id.clone()).unwrap(), public_key_hex: self.public.clone() }
    }

    fn entry(&self, revoked: bool) -> Value {
        json!({ "keyId": self.id, "publicKeyHex": self.public, "notBefore": T0 - DAY, "expiresAt": T0 + 30 * DAY, "revoked": revoked })
    }

    fn sign(&self, value: &Value) -> SignedDocument {
        let body = serde_json::to_vec(value).unwrap();
        SignedDocument { signature_hex: signature(&self.public, &body), body }
    }

    fn sign_bytes(&self, body: &[u8]) -> SignedDocument {
        SignedDocument { body: body.to_vec(), signature_hex: signature(&self.public, body) }
    }
}

#[derive(Default)]
struct MemoryStore {
    calls: Mutex<Vec<PersistStage>>,
    fail: Mutex<Option<(PersistStage, bool)>>,
}

impl MemoryStore {
    fn failing(stage: PersistStage, ambiguous: bool) -> Self {
        Self { calls: Mutex::default(), fail: Mutex::new(Some((stage, ambiguous))) }
    }

    fn calls(&self) -> Vec<PersistStage> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, stage: PersistStage) -> Result<(), MutationFailure<StorageFailure>> {
        self.calls.lock().unwrap().push(stage);
        match *self.fail.lock().unwrap() {
            Some((failing, false)) if failing == stage => Err(MutationFailure::definite(StorageFailure::StorageFull)),
            Some((failing, true)) if failing == stage => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("tx_1"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
            _ => Ok(()),
        }
    }
}

impl CatalogStorePort for MemoryStore {
    fn persist_trust(&self, _trust: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        self.record(PersistStage::Trust)
    }

    fn persist_advisories(&self, _advisories: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        self.record(PersistStage::Advisories)
    }

    fn persist_coherent_set(&self, _set: &CoherentCatalogSet) -> Result<(), MutationFailure<StorageFailure>> {
        self.record(PersistStage::CoherentSet)
    }
}

fn trust_doc(sequence: u64, signer: &Key, keys: Vec<Value>, revoked: Vec<Value>) -> Value {
    json!({
        "schema": "codepuppy.catalog.trust.v1",
        "sequence": sequence,
        "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY,
        "keyId": signer.id,
        "keys": keys,
        "revokedTargets": revoked,
    })
}

fn advisories_doc(sequence: u64, signer: &Key, records: Vec<Value>) -> Value {
    json!({
        "schema": "codepuppy.catalog.advisories.v1",
        "sequence": sequence,
        "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY,
        "keyId": signer.id,
        "records": records,
    })
}

fn pulled(id: &str, digest: &Sha256Digest) -> Value {
    json!({
        "advisoryId": id,
        "subject": { "kind": "content-digest", "digest": digest.to_prefixed() },
        "reason": "malicious payload",
        "publishedAt": T0,
    })
}

fn metadata_doc(sequence: u64, signer: &Key, version: &str, payload: &[u8]) -> Value {
    json!({
        "schema": "codepuppy.catalog.channel-metadata.v1",
        "channel": "stable",
        "sequence": sequence,
        "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY,
        "keyId": signer.id,
        "target": {
            "catalogVersion": version,
            "sha256": sha256(payload).to_hex(),
            "bytes": payload.len(),
            "url": "https://catalog.example/stable.json",
            "sigUrl": "https://catalog.example/stable.json.sig",
        },
    })
}

/// A snapshot pinning `(document, sequence)` for trust, advisories and channel metadata.
fn snapshot_doc(sequence: u64, signer: &Key, pins: [(&SignedDocument, u64); 3]) -> Value {
    let [(trust, trust_seq), (adv, adv_seq), (meta, meta_seq)] = pins;
    json!({
        "schema": "codepuppy.catalog.snapshot.v1",
        "channel": "stable",
        "sequence": sequence,
        "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY,
        "keyId": signer.id,
        "targets": {
            "trust": { "sha256": trust.digest().to_hex(), "sequence": trust_seq },
            "advisories": { "sha256": adv.digest().to_hex(), "sequence": adv_seq },
            "channel": { "sha256": meta.digest().to_hex(), "sequence": meta_seq },
        },
    })
}

/// Parameters of one coherent publication.
#[derive(Clone)]
struct Publication {
    trust: SignedDocument,
    trust_seq: u64,
    signer: Key,
    seq: u64,
    advisories: Vec<Value>,
    adv_seq: u64,
    version: String,
    payload: Vec<u8>,
}

impl Publication {
    fn candidate(&self, send_trust: bool) -> CatalogCandidate {
        let advisories = self.signer.sign(&advisories_doc(self.adv_seq, &self.signer, self.advisories.clone()));
        let metadata = self.signer.sign(&metadata_doc(self.seq, &self.signer, &self.version, &self.payload));
        let pins = [(&self.trust, self.trust_seq), (&advisories, self.adv_seq), (&metadata, self.seq)];
        let snapshot = self.signer.sign(&snapshot_doc(self.seq, &self.signer, pins));
        CatalogCandidate {
            channel: ReleaseChannel::Stable,
            trust: send_trust.then(|| self.trust.clone()),
            snapshot,
            advisories,
            metadata,
            payload: self.signer.sign_bytes(&self.payload),
        }
    }
}

struct World {
    a: Key,
    b: Key,
    clock: ManualClock,
    state: CatalogTrustState,
    store: MemoryStore,
    first: Publication,
}

fn world() -> World {
    let a = Key::named("key-a");
    let b = Key::named("key-b");
    let trust = a.sign(&trust_doc(1, &a, vec![a.entry(false)], vec![]));
    let first = Publication {
        trust,
        trust_seq: 1,
        signer: a.clone(),
        seq: 1,
        advisories: vec![],
        adv_seq: 1,
        version: String::from("2026-07-05.9"),
        payload: br#"{"catalog":"v9"}"#.to_vec(),
    };
    World {
        state: CatalogTrustState::new(vec![a.root()]),
        a,
        b,
        clock: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0)),
        store: MemoryStore::default(),
        first,
    }
}

impl World {
    fn advance(&mut self, candidate: &CatalogCandidate) -> Result<CoherentCatalogSet, CatalogTrustError> {
        self.state.advance(candidate, &self.clock, &FakeEd25519, &self.store)
    }

    fn committed(mut self) -> Self {
        let candidate = self.first.candidate(true);
        self.advance(&candidate).unwrap();
        self
    }

    fn lkg(&self) -> Result<&CoherentCatalogSet, CatalogTrustError> {
        self.state.last_known_good(ReleaseChannel::Stable, &self.clock, &FakeEd25519)
    }

    /// The next publication by `signer` under `trust`, with every sequence bumped.
    fn next(&self, trust: SignedDocument, trust_seq: u64, signer: &Key) -> Publication {
        Publication {
            trust,
            trust_seq,
            signer: signer.clone(),
            seq: self.first.seq + 1,
            adv_seq: self.first.adv_seq + 1,
            version: String::from("2026-07-05.10"),
            payload: br#"{"catalog":"v10"}"#.to_vec(),
            advisories: self.first.advisories.clone(),
        }
    }
}

#[test]
fn a_valid_publication_commits_trust_then_deny_list_then_content() {
    let mut w = world();
    let candidate = w.first.candidate(true);
    assert_eq!(w.state.verify(&candidate, &w.clock, &FakeEd25519).unwrap().channel, ReleaseChannel::Stable);
    assert!(w.store.calls().is_empty(), "verify is read-only");
    let set = w.advance(&candidate).unwrap();
    assert_eq!(set.payload_digest(), sha256(&w.first.payload));
    assert_eq!(w.store.calls(), vec![PersistStage::Trust, PersistStage::Advisories, PersistStage::CoherentSet]);
    assert_eq!(w.lkg().unwrap(), &set);
    // Replaying the identical publication is idempotent and writes only the set again.
    w.advance(&candidate).unwrap();
    assert_eq!(w.store.calls().len(), 4);
}

#[test]
fn keys_rotate_through_the_committed_trust_and_revocation_holds_offline() {
    let mut w = world().committed();
    // trust 2: signed by A (still usable), introduces B; content signed by B verifies.
    let trust2 = w.a.sign(&trust_doc(2, &w.a, vec![w.a.entry(false), w.b.entry(false)], vec![]));
    let rotated = w.next(trust2, 2, &w.b.clone());
    w.advance(&rotated.candidate(true)).unwrap();

    // trust 3: signed by B (not a built-in root, but usable in the committed trust), revokes A.
    let trust3 = w.b.sign(&trust_doc(3, &w.b, vec![w.a.entry(true), w.b.entry(false)], vec![]));
    let mut by_a = w.next(trust3.clone(), 3, &w.a.clone());
    by_a.seq = 3;
    by_a.adv_seq = 3;
    let rejected = w.advance(&by_a.candidate(true)).unwrap_err();
    assert_eq!(rejected, CatalogTrustError::KeyRevoked { key_id: SigningKeyId::new(w.a.id.clone()).unwrap() });
    assert_eq!(w.state.committed_trust().unwrap().document.sequence, 3, "the revocation committed before content");

    let mut by_b = by_a.clone();
    by_b.signer = w.b.clone();
    w.advance(&by_b.candidate(false)).unwrap();
}

#[test]
fn a_cached_set_signed_by_a_now_revoked_key_is_no_longer_served() {
    let mut w = world().committed();
    let trust2 = w.a.sign(&trust_doc(2, &w.a, vec![w.a.entry(false), w.b.entry(false)], vec![]));
    let mut revoke = w.next(trust2.clone(), 2, &w.b.clone());
    revoke.trust = w.b.sign(&trust_doc(2, &w.b, vec![w.a.entry(true), w.b.entry(false)], vec![]));
    // B is not yet trusted: only the root A or the committed trust (A only) may sign trust 2.
    assert_eq!(
        w.advance(&revoke.candidate(true)).unwrap_err(),
        CatalogTrustError::SignatureInvalid { document: CatalogDocument::Trust }
    );
    w.advance(&w.next(trust2, 2, &w.b.clone()).candidate(true)).unwrap();
    let trust3 = w.b.sign(&trust_doc(3, &w.b, vec![w.a.entry(true), w.b.entry(false)], vec![]));
    let mut stale = w.next(trust3, 3, &w.a.clone());
    stale.seq = 3;
    stale.adv_seq = 3;
    // The content is rejected, but trust 3 is committed: the LKG signed by B stays valid…
    assert!(w.advance(&stale.candidate(true)).is_err());
    assert!(w.lkg().is_ok());
    // …while a set signed by A would not be. Re-commit the old A-signed set to observe it.
    let old = w.state.channels.get_mut(&channel_key(ReleaseChannel::Stable)).unwrap();
    let first = w.first.candidate(false);
    let mut set = old.last_known_good.clone().unwrap();
    set.snapshot_signed = first.snapshot.clone();
    old.last_known_good = Some(set);
    assert!(matches!(w.lkg().unwrap_err(), CatalogTrustError::KeyRevoked { .. }));
}

#[test]
fn an_expired_signing_key_or_document_is_rejected() {
    let w = world().committed();
    w.clock.advance_millis(u32::try_from(11 * DAY).unwrap());
    let candidate = w.next(w.first.trust.clone(), 1, &w.a.clone()).candidate(false);
    assert!(matches!(
        w.state.verify(&candidate, &w.clock, &FakeEd25519).unwrap_err(),
        CatalogTrustError::DocumentExpired { document: CatalogDocument::Trust, .. }
    ));
    assert!(w.lkg().is_ok(), "expiry relaxes for cached content");

    let mut w = world();
    let short = w.a.clone();
    let mut entry = short.entry(false);
    entry["expiresAt"] = json!(T0 + 1_000);
    w.first.trust = short.sign(&trust_doc(1, &short, vec![entry], vec![]));
    w.clock.advance_millis(2_000);
    assert_eq!(
        w.advance(&w.first.candidate(true)).unwrap_err(),
        CatalogTrustError::KeyExpired { key_id: SigningKeyId::new(short.id.clone()).unwrap() }
    );
}

#[test]
fn an_expired_snapshot_is_rejected() {
    let mut w = world();
    let mut candidate = w.first.candidate(true);
    let mut snapshot: Value = serde_json::from_slice(&candidate.snapshot.body).unwrap();
    snapshot["expiresAt"] = json!(T0 - 1);
    candidate.snapshot = w.a.sign(&snapshot);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::DocumentExpired {
            document: CatalogDocument::Snapshot,
            expires_at: UtcTimestamp::from_epoch_millis(T0 - 1)
        }
    );
}

#[test]
fn sequence_rollback_and_same_sequence_replacement_are_rejected() {
    let mut w = world().committed();
    let newer = w.next(w.first.trust.clone(), 1, &w.a.clone());
    w.advance(&newer.candidate(false)).unwrap();

    let mut rollback = w.first.clone();
    rollback.adv_seq = newer.adv_seq;
    rollback.advisories = newer.advisories.clone();
    assert_eq!(
        w.advance(&rollback.candidate(false)).unwrap_err(),
        CatalogTrustError::RollbackDetected { document: CatalogDocument::Snapshot, committed: 2, candidate: 1 }
    );

    let mut channel_rollback = newer.clone();
    channel_rollback.seq = 1;
    let mut candidate = channel_rollback.candidate(false);
    // Bump only the snapshot so the channel document is the one going backwards.
    let mut snapshot: Value = serde_json::from_slice(&candidate.snapshot.body).unwrap();
    snapshot["sequence"] = json!(3);
    candidate.snapshot = w.a.sign(&snapshot);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::RollbackDetected { document: CatalogDocument::Channel, committed: 2, candidate: 1 }
    );

    let mut replaced = newer.clone();
    replaced.payload = br#"{"catalog":"other"}"#.to_vec();
    assert_eq!(
        w.advance(&replaced.candidate(false)).unwrap_err(),
        CatalogTrustError::ReplacedAtSameSequence { document: CatalogDocument::Snapshot, sequence: 2 }
    );
}

#[test]
fn catalog_version_rollback_and_content_replacement_are_rejected() {
    let mut w = world().committed();
    let mut older = w.next(w.first.trust.clone(), 1, &w.a.clone());
    older.version = String::from("2026-07-05.8");
    assert_eq!(
        w.advance(&older.candidate(false)).unwrap_err(),
        CatalogTrustError::CatalogVersionRollback {
            committed: String::from("2026-07-05.9"),
            candidate: String::from("2026-07-05.8")
        }
    );
    let mut same_version = w.next(w.first.trust.clone(), 1, &w.a.clone());
    same_version.version = w.first.version.clone();
    assert_eq!(
        w.advance(&same_version.candidate(false)).unwrap_err(),
        CatalogTrustError::ContentReplaced { version: String::from("2026-07-05.9") }
    );
}

#[test]
fn the_payload_must_match_the_signed_digest_and_size() {
    let mut w = world();
    let mut candidate = w.first.candidate(true);
    candidate.payload = w.a.sign_bytes(br#"{"catalog":"evil"}"#);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::PayloadDigestMismatch {
            expected: sha256(&w.first.payload),
            actual: sha256(br#"{"catalog":"evil"}"#)
        }
    );

    let mut w = world();
    let mut candidate = w.first.candidate(true);
    let mut metadata: Value = serde_json::from_slice(&candidate.metadata.body).unwrap();
    metadata["target"]["bytes"] = json!(w.first.payload.len() + 1);
    candidate.metadata = w.a.sign(&metadata);
    let mut snapshot: Value = serde_json::from_slice(&candidate.snapshot.body).unwrap();
    snapshot["targets"]["channel"]["sha256"] = json!(candidate.metadata.digest().to_hex());
    candidate.snapshot = w.a.sign(&snapshot);
    assert!(matches!(w.advance(&candidate).unwrap_err(), CatalogTrustError::PayloadSizeMismatch { .. }));

    let mut w = world();
    let mut candidate = w.first.candidate(true);
    candidate.payload.signature_hex = signature(&w.b.public, &candidate.payload.body);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::SignatureInvalid { document: CatalogDocument::Payload }
    );
}

#[test]
fn a_pulled_or_revoked_payload_is_rejected_and_the_deny_list_still_commits() {
    let mut w = world().committed();
    let mut pulling = w.next(w.first.trust.clone(), 1, &w.a.clone());
    pulling.advisories = vec![pulled("adv-001", &sha256(&pulling.payload))];
    assert_eq!(
        w.advance(&pulling.candidate(false)).unwrap_err(),
        CatalogTrustError::PayloadPulledByAdvisory { advisory_id: String::from("adv-001") }
    );
    assert_eq!(w.state.committed_advisories().unwrap().document.sequence, 2, "deny-list advanced");
    assert!(w.lkg().is_ok(), "the earlier payload is not pulled");

    // A deny-list that also pulls the committed payload withdraws the last-known-good set,
    // even though this refresh's own content is rejected.
    let mut pull_lkg = w.next(w.first.trust.clone(), 1, &w.a.clone());
    pull_lkg.adv_seq = 3;
    pull_lkg.advisories =
        vec![pulled("adv-001", &sha256(&pulling.payload)), pulled("adv-002", &sha256(&w.first.payload))];
    assert!(w.advance(&pull_lkg.candidate(false)).is_err());
    assert_eq!(
        w.lkg().unwrap_err(),
        CatalogTrustError::PayloadPulledByAdvisory { advisory_id: String::from("adv-002") }
    );

    let mut w = world();
    let revoked_digest = sha256(&w.first.payload);
    w.first.trust = w.a.sign(&trust_doc(
        1,
        &w.a,
        vec![w.a.entry(false)],
        vec![json!({ "sha256": revoked_digest.to_hex(), "reason": "key leak", "revokedAt": T0 })],
    ));
    assert_eq!(
        w.advance(&w.first.candidate(true)).unwrap_err(),
        CatalogTrustError::PayloadRevoked { digest: revoked_digest }
    );
}

#[test]
fn an_unpersisted_deny_list_never_lets_newer_content_through() {
    let mut w = world().committed();
    let before = w.lkg().unwrap().clone();
    w.store = MemoryStore::failing(PersistStage::Advisories, false);
    let next = w.next(w.first.trust.clone(), 1, &w.a.clone());
    assert_eq!(
        w.advance(&next.candidate(false)).unwrap_err(),
        CatalogTrustError::PersistenceFailed { stage: PersistStage::Advisories, ambiguous: false }
    );
    assert_eq!(w.store.calls(), vec![PersistStage::Advisories], "content is never written");
    assert_eq!(w.lkg().unwrap(), &before, "fails closed to the last-known-good set");
    assert_eq!(w.state.committed_advisories().unwrap().document.sequence, 1);

    w.store = MemoryStore::failing(PersistStage::CoherentSet, true);
    assert_eq!(
        w.advance(&next.candidate(false)).unwrap_err(),
        CatalogTrustError::PersistenceFailed { stage: PersistStage::CoherentSet, ambiguous: true }
    );
    assert_eq!(w.lkg().unwrap(), &before);
    assert_eq!(w.state.committed_advisories().unwrap().document.sequence, 2, "the deny-list persisted first");

    // A set newer than the committed deny-list is refused even if it were cached.
    w.state.advisories.as_mut().unwrap().document.sequence = 0;
    assert_eq!(w.lkg().unwrap_err(), CatalogTrustError::AdvisoriesNotPersisted);
}

#[test]
fn snapshot_pins_channel_and_schema_are_enforced() {
    let mut w = world();
    let mut skew = w.first.clone();
    skew.trust_seq = 7;
    assert_eq!(
        w.advance(&skew.candidate(true)).unwrap_err(),
        CatalogTrustError::SnapshotPinMismatch { document: PinnedDocument::Trust }
    );

    let mut candidate = w.first.candidate(true);
    let mut snapshot: Value = serde_json::from_slice(&candidate.snapshot.body).unwrap();
    snapshot["targets"].as_object_mut().unwrap().remove("channel");
    candidate.snapshot = w.a.sign(&snapshot);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::SnapshotEntryMissing { document: PinnedDocument::Channel }
    );

    let mut candidate = w.first.candidate(true);
    let mut metadata: Value = serde_json::from_slice(&candidate.metadata.body).unwrap();
    metadata["channel"] = json!("preview");
    candidate.metadata = w.a.sign(&metadata);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::ChannelMismatch { requested: ReleaseChannel::Stable, found: ReleaseChannel::Preview }
    );

    let mut candidate = w.first.candidate(true);
    let mut advisories: Value = serde_json::from_slice(&candidate.advisories.body).unwrap();
    advisories["extra"] = json!(true);
    candidate.advisories = w.a.sign(&advisories);
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::SchemaInvalid { document: CatalogDocument::Advisories }
    );

    let mut candidate = w.first.candidate(true);
    candidate.snapshot.body.push(b' ');
    assert_eq!(
        w.advance(&candidate).unwrap_err(),
        CatalogTrustError::SignatureInvalid { document: CatalogDocument::Snapshot },
        "signatures cover the exact bytes"
    );
}

#[test]
fn advisories_are_append_only() {
    let mut w = world();
    w.first.advisories = vec![pulled("adv-001", &sha256(b"old"))];
    let mut w = w.committed();
    let mut erased = w.next(w.first.trust.clone(), 1, &w.a.clone());
    erased.advisories = vec![];
    assert_eq!(
        w.advance(&erased.candidate(false)).unwrap_err(),
        CatalogTrustError::AdvisoryRetentionViolated { advisory_id: String::from("adv-001") }
    );
    let mut duplicate = w.next(w.first.trust.clone(), 1, &w.a.clone());
    duplicate.advisories = vec![pulled("adv-001", &sha256(b"old")), pulled("adv-001", &sha256(b"old"))];
    assert_eq!(w.advance(&duplicate.candidate(false)).unwrap_err(), CatalogTrustError::AdvisoriesInconsistent);

    let mut rewritten = w.next(w.first.trust.clone(), 1, &w.a.clone());
    let mut edited = pulled("adv-001", &sha256(b"old"));
    edited["reason"] = json!("quietly edited");
    rewritten.advisories = vec![edited];
    assert_eq!(
        w.advance(&rewritten.candidate(false)).unwrap_err(),
        CatalogTrustError::AdvisoryRetentionViolated { advisory_id: String::from("adv-001") }
    );

    // Withdrawing is allowed; un-withdrawing afterwards is not.
    let mut withdrawn = pulled("adv-001", &sha256(b"old"));
    withdrawn["withdrawnAt"] = json!(T0);
    let mut withdraw = w.next(w.first.trust.clone(), 1, &w.a.clone());
    withdraw.advisories = vec![withdrawn];
    w.advance(&withdraw.candidate(false)).unwrap();
    let mut revive = withdraw.clone();
    revive.seq = 3;
    revive.adv_seq = 3;
    revive.advisories = vec![pulled("adv-001", &sha256(b"old"))];
    assert_eq!(
        w.advance(&revive.candidate(false)).unwrap_err(),
        CatalogTrustError::AdvisoryRetentionViolated { advisory_id: String::from("adv-001") }
    );
}

#[test]
fn a_mismatched_key_binding_is_never_trusted() {
    let mut w = world();
    let forged = Key { id: w.b.id.clone(), public: w.a.public.clone() };
    w.state = CatalogTrustState::new(vec![forged.root()]);
    assert_eq!(
        w.advance(&w.first.candidate(true)).unwrap_err(),
        CatalogTrustError::SignatureInvalid { document: CatalogDocument::Trust }
    );
    let w = world();
    assert_eq!(
        w.state.verify(&w.first.candidate(false), &w.clock, &FakeEd25519).unwrap_err(),
        CatalogTrustError::NoTrust
    );
}

#[test]
fn versions_order_numerically_per_segment_and_ranges_deny_packages() {
    assert!(version_less("2026-07-05.9", "2026-07-05.10"));
    assert!(!version_less("2026-07-05.10", "2026-07-05.9"));
    assert!(version_less("1.2", "1.2.1"));
    assert!(!version_less("1.02", "1.2"));
    assert!(version_less("1.0-alpha", "1.0-beta"));

    let id = PackageId::new("claude-code:review-kit").unwrap();
    let content = ContentDigest::new(sha256(b"pkg"));
    let doc: CatalogAdvisoriesV1 = serde_json::from_value(json!({
        "schema": "codepuppy.catalog.advisories.v1",
        "sequence": 1, "publishedAt": T0, "expiresAt": T0 + DAY, "keyId": Key::named("k").id,
        "records": [
            { "advisoryId": "adv-range", "reason": "cve",  "publishedAt": T0,
              "subject": { "kind": "package-versions", "packageId": id.as_str(), "range": { "introduced": "1.2.0", "fixed": "1.4.0" } } },
            { "advisoryId": "adv-gone", "reason": "withdrawn", "publishedAt": T0, "withdrawnAt": T0,
              "subject": { "kind": "content-digest", "digest": content.digest().to_prefixed() } },
        ],
    }))
    .unwrap();
    assert!(doc.denying_package(&id, "1.3.9", &ContentDigest::new(sha256(b"x"))).is_some());
    assert!(doc.denying_package(&id, "1.4.0", &ContentDigest::new(sha256(b"x"))).is_none());
    assert!(doc.denying_package(&id, "1.1.0", &ContentDigest::new(sha256(b"x"))).is_none());
    assert!(doc.denying_package(&id, "2.0.0", &content).is_none(), "a withdrawn advisory denies nothing");
}
