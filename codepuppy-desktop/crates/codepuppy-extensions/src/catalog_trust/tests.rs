//! TUF-lite: rotation through the committed trust, revoked and expired keys, expired
//! documents, sequence rollback and same-sequence replacement, payload digest and size pins,
//! revoked payloads, advisories against package content, and the deny-list-before-content commit order.
//! `the_recorded_publication_vectors_*` and `the_bundled_production_set_*` read documents alpha-web
//! published and signed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;
use std::time::Duration;

use codepuppy_contracts::entities::InstallScope;
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{AmbiguousCause, Redacted};
use serde_json::{Value, json};

use super::*;
use crate::catalog_files::NotPublished;
use crate::catalog_shelf::CatalogShelf;
use crate::chat_install::{AskedInstall, ChatInstallFailure, NoInstall};
use crate::conversion::ConvertedPlugin;
use crate::conversion::local::{ConvertedLocal, ExtractedSecret};
use crate::encoding::format_iso_utc;
use crate::facts::PackageFacts;
use crate::foreign::SecretValue;
use crate::kept_catalog::KeptCatalog;
use crate::own_plugin::Draft;
use crate::provenance::{InstalledAs, SourceKind};
use crate::sources::searched::Searches;
use crate::tests::Ledger;
use crate::to_install::{Here, PackageSource};
use crate::{Command, DomainError, InstalledPackage, Snapshot, apply_command};

const T0: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

fn iso(millis: i64) -> String {
    format_iso_utc(UtcTimestamp::from_epoch_millis(millis))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().fold(0_u32, |word, byte| (word << 8) | u32::from(*byte)) << (8 * (3 - chunk.len()));
        for index in 0..4 {
            let sextet = usize::try_from((word >> (18 - 6 * index)) & 63).unwrap();
            text.push(if index <= chunk.len() { char::from(ALPHABET[sextet]) } else { '=' });
        }
    }
    text
}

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
        let id = sha256(&ed25519_spki(&decode_lower_hex(&public).unwrap())).to_hex();
        Self { id, public }
    }

    fn root(&self) -> TrustRoot {
        TrustRoot { key_id: SigningKeyId::new(self.id.clone()).unwrap(), public_key_hex: self.public.clone() }
    }

    fn entry(&self, revoked: bool) -> Value {
        json!({
            "keyId": self.id,
            "publicKey": base64(&ed25519_spki(&decode_lower_hex(&self.public).unwrap())),
            "status": if revoked { "revoked" } else { "active" },
            "notBefore": iso(T0 - DAY),
            "notAfter": iso(T0 + 30 * DAY),
        })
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
        "publishedAt": iso(T0),
        "expires": iso(T0 + 10 * DAY),
        "keyId": signer.id,
        "keys": keys,
        "revokedTargets": revoked,
    })
}

fn advisories_doc(sequence: u64, signer: &Key, records: Vec<Value>) -> Value {
    json!({
        "schema": "codepuppy.catalog.advisories.v1",
        "sequence": sequence,
        "publishedAt": iso(T0),
        "expires": iso(T0 + 10 * DAY),
        "keyId": signer.id,
        "records": records,
    })
}

/// An active advisory against `package:fixture`, scoped to one content digest.
fn pulled(id: &str, content: &Sha256Digest) -> Value {
    json!({
        "advisoryId": id,
        "catalogId": "package:fixture",
        "sha256": content.to_hex(),
        "digestDomain": "aggregate-files",
        "reason": "malicious payload",
        "publishedAt": iso(T0),
        "status": "active",
    })
}

fn metadata_doc(sequence: u64, signer: &Key, version: &str, payload: &[u8]) -> Value {
    json!({
        "schema": "codepuppy.catalog.channel-metadata.v1",
        "channel": "stable",
        "sequence": sequence,
        "publishedAt": iso(T0),
        "expires": iso(T0 + 10 * DAY),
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
        "sequence": sequence,
        "publishedAt": iso(T0),
        "expires": iso(T0 + 10 * DAY),
        "keyId": signer.id,
        "entries": {
            "trust": { "sha256": trust.digest().to_hex(), "sequence": trust_seq },
            "advisories": { "sha256": adv.digest().to_hex(), "sequence": adv_seq },
            "stable": { "sha256": meta.digest().to_hex(), "sequence": meta_seq },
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

/// Without the network there is only what was kept: the root signed none of it.
#[test]
fn a_kept_set_of_a_key_that_came_later_holds_through_the_trust_that_named_it() {
    let mut w = world().committed();
    let named = |w: &World, signer: &Key, sequence| {
        signer.sign(&trust_doc(sequence, signer, vec![w.a.entry(false), w.b.entry(false)], vec![]))
    };
    let trust2 = named(&w, &w.a, 2);
    w.advance(&w.next(trust2.clone(), 2, &w.b.clone()).candidate(true)).unwrap();
    let trust3 = named(&w, &w.b, 3);
    let mut last = w.next(trust3, 3, &w.b.clone());
    (last.seq, last.adv_seq) = (3, 3);
    let kept = last.candidate(true);
    w.advance(&kept).unwrap();
    assert_eq!(w.state.anchor(), Some(&trust2), "the last one the root signed");

    let now = w.clock.now_utc();
    let fresh = || CatalogTrustState::new(vec![w.a.root()]);
    // One the root did not sign vouches for nobody.
    let stranger = named(&w, &w.b, 2);
    for anchor in [None, Some(&stranger)] {
        let mut state = fresh();
        let refused = CatalogTrustError::SignatureInvalid { document: CatalogDocument::Trust };
        assert_eq!(state.restore(&kept, anchor, now, &FakeEd25519), Err(refused));
        assert!(state == fresh());
    }
    let mut state = fresh();
    state.restore(&kept, Some(&trust2), now, &FakeEd25519).unwrap();
    assert_eq!(state.committed_trust().unwrap().document.sequence, 3);
    assert_eq!(state.anchor(), Some(&trust2), "it is kept with the next one too");

    // The root took the key back since, as an app says that was published later.
    let mut state = fresh();
    let without_b = w.a.sign(&trust_doc(4, &w.a, vec![w.a.entry(false), w.b.entry(true)], vec![]));
    let trust = state.verify_trust(&without_b, now, CACHED, &FakeEd25519).unwrap();
    state.commit_trust(trust);
    assert!(state.restore(&kept, Some(&trust2), now, &FakeEd25519).is_err());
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
    entry["notAfter"] = json!(iso(T0 + 1_000));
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
    snapshot["expires"] = json!(iso(T0 - 1));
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
    snapshot["entries"]["stable"]["sha256"] = json!(candidate.metadata.digest().to_hex());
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
fn the_payload_address_is_only_known_once_every_document_that_names_it_verified() {
    let world = world();
    let mut candidate = world.first.candidate(true);
    candidate.payload = SignedDocument { body: Vec::new(), signature_hex: String::new() };
    let target = world.state.target(&candidate, &world.clock, &FakeEd25519).unwrap();
    assert_eq!(target.sha256, Sha256Digest::hash_bytes(&world.first.payload));
    assert_eq!(world.state.committed_trust(), None, "asking changes nothing");

    for forge in [
        |candidate: &mut CatalogCandidate| candidate.trust.as_mut().unwrap().signature_hex = "00".repeat(64),
        |candidate: &mut CatalogCandidate| candidate.snapshot.signature_hex = "00".repeat(64),
        |candidate: &mut CatalogCandidate| candidate.advisories.signature_hex = "00".repeat(64),
        |candidate: &mut CatalogCandidate| candidate.metadata.signature_hex = "00".repeat(64),
    ] {
        let mut forged = candidate.clone();
        forge(&mut forged);
        let refused = world.state.target(&forged, &world.clock, &FakeEd25519);
        assert!(matches!(refused, Err(CatalogTrustError::SignatureInvalid { .. })), "{refused:?}");
    }
}

#[test]
fn a_revoked_payload_is_rejected_and_the_committed_trust_withdraws_a_cached_one() {
    let revoking = |w: &World, sequence: u64| {
        w.a.sign(&trust_doc(
            sequence,
            &w.a,
            vec![w.a.entry(false)],
            vec![json!({ "sha256": sha256(&w.first.payload).to_hex(), "reason": "key leak", "revokedAt": iso(T0) })],
        ))
    };
    let mut w = world();
    let digest = sha256(&w.first.payload);
    w.first.trust = revoking(&w, 1);
    assert_eq!(w.advance(&w.first.candidate(true)).unwrap_err(), CatalogTrustError::PayloadRevoked { digest });

    // Trust commits before content, so a refresh whose own content fails still withdraws the cache.
    let mut w = world().committed();
    let mut next = w.next(revoking(&w, 2), 2, &w.a.clone());
    next.version = String::from("2026-07-05.8");
    assert!(w.advance(&next.candidate(true)).is_err());
    assert_eq!(w.lkg().unwrap_err(), CatalogTrustError::PayloadRevoked { digest });
}

#[test]
fn an_advisory_denies_the_package_it_names_and_not_the_catalog_that_lists_it() {
    let mut w = world().committed();
    let content = ContentDigest::new(sha256(b"pkg"));
    let mut next = w.next(w.first.trust.clone(), 1, &w.a.clone());
    next.advisories = vec![pulled("adv-001", content.digest())];
    w.advance(&next.candidate(false)).unwrap();
    let advisories = &w.state.committed_advisories().unwrap().document;
    let fixture = PackageId::new("package:fixture").unwrap();
    let denied = advisories.denying_package(&fixture, &content, &[]).unwrap();
    assert_eq!(denied.advisory_id, "adv-001");
    assert!(advisories.denying_package(&fixture, &ContentDigest::new(sha256(b"next")), &[]).is_none());
    assert!(advisories.denying_package(&PackageId::new("package:other").unwrap(), &content, &[]).is_none());
}

/// The first `count` packages of the catalog alpha-web published, as the catalog `version`.
fn listing(version: &str, count: usize) -> Vec<u8> {
    let bundle = include_str!("../../../../tests/samples/catalog-v2/snapshot.json");
    let bundle: Value = serde_json::from_str(bundle).unwrap();
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let mut payload: Value = serde_json::from_str(payload).unwrap();
    payload["version"] = json!(version);
    payload["packages"].as_array_mut().unwrap().truncate(count);
    payload.to_string().into_bytes()
}

/// A package of the app follows the catalog to a newer version, never back, and not to one that is denied.
#[test]
fn what_takes_the_place_of_a_package_of_the_app_is_newer_and_can_be_installed() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, usize::MAX);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    let office = PackageId::new("package:office").unwrap();
    let takes = |shelf: &CatalogShelf, installed: &str| {
        let offer = shelf.own_update(&office, installed, &BTreeSet::new());
        offer.map(|offer| offer.package.definition.version.clone())
    };
    assert_eq!(takes(&shelf, "1.0.0"), None, "nothing is offered yet");
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let newest = Some(String::from("1.0.1"));
    assert_eq!(["1.0.0", "1.0.1", "1.1.0"].map(|installed| takes(&shelf, installed)), [newest, None, None]);

    let content = shelf.offer(office.as_str()).unwrap().package.definition.content;
    let mut advisory = pulled("adv-001", content.digest());
    advisory["catalogId"] = json!(office.as_str());
    let version = "2026-07-05.10";
    let denying = Publication {
        seq: 2,
        adv_seq: 2,
        version: version.to_owned(),
        payload: listing(version, usize::MAX),
        advisories: vec![advisory],
        ..w.next(w.first.trust.clone(), 1, &w.a)
    };
    refresh(&mut shelf, &w, &denying.candidate(false)).unwrap();
    assert_eq!(takes(&shelf, "1.0.0"), None);
}

/// Nobody pressed for it, so it waits for the last engine that is there, and is told once that it can go on.
#[test]
fn what_nobody_pressed_for_waits_until_no_engine_is_there() {
    let mut shelf = CatalogShelf::default();
    assert_eq!((shelf.own_goes_on(false), shelf.own_may_come(false)), (false, true), "nothing waited");
    for asks in 1..3 {
        assert!((0..asks).all(|_| !shelf.own_may_come(true)));
        assert_eq!([true, false, false].map(|is_there| shelf.own_goes_on(is_there)), [false, true, false], "{asks}");
    }
}

/// Takes in `candidate` as a refresh does.
fn refresh(shelf: &mut CatalogShelf, w: &World, candidate: &CatalogCandidate) -> Result<(), CatalogTrustError> {
    let mut trust = shelf.trust().unwrap().clone();
    let set = trust.advance(candidate, &w.clock, &FakeEd25519, &w.store);
    shelf.follow(trust, w.clock.now_utc(), &FakeEd25519);
    shelf.fill(set?).unwrap();
    Ok(())
}

#[test]
fn the_shelf_offers_what_still_holds_of_the_last_catalog_that_did() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, 2);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    let gone = PackageId::new("package:gone").unwrap();
    assert!(!shelf.has_catalog() && !shelf.is_withdrawn(&gone), "nobody knows before there is one");
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let [one, other] = shelf.packages() else { panic!("two") };
    let [one, other] = [one, other].map(|package| package.definition.clone());
    let set = shelf.offer(one.id.as_str()).unwrap().set;
    assert_eq!(shelf.update_of(&one.id, "0.0.0"), Some(one.version.clone()));
    assert_eq!(shelf.update_of(&one.id, &one.version), None, "it is what is installed");
    assert!(!shelf.is_withdrawn(&one.id) && shelf.is_withdrawn(&gone));
    // Whoever has the same from elsewhere is told which one of the catalogue it is.
    let [denied, from_elsewhere] = [0, 1].map(|at| shelf.packages()[at].facts.clone());
    assert_eq!(shelf.stands_for(&denied), Some(&one.id));
    assert_eq!(shelf.stands_for(&from_elsewhere), Some(&other.id));
    assert_eq!(shelf.stands_for(&PackageFacts::default()), None);

    // The next one denies the one, and lists the other no more. The first still holds.
    let mut advisory = pulled("adv-001", one.content.digest());
    advisory["catalogId"] = json!(one.id.as_str());
    let next = |seq: u64, trust: (SignedDocument, u64), version: &str| Publication {
        seq,
        adv_seq: seq,
        version: version.to_owned(),
        payload: listing(version, 1),
        advisories: vec![advisory.clone()],
        ..w.next(trust.0, trust.1, &w.a)
    };
    let denying = next(2, (w.first.trust.clone(), 1), "2026-07-05.10");
    refresh(&mut shelf, &w, &denying.candidate(false)).unwrap();
    assert!(shelf.is_denied(&one) && !shelf.is_denied(&other));
    assert_eq!(shelf.stands_for(&denied), None, "nothing is installed as one that may not be");
    assert_eq!(shelf.update_of(&one.id, "0.0.0"), None);
    assert!(shelf.is_withdrawn(&one.id) && shelf.is_withdrawn(&other.id));
    let is_taken_back =
        |shelf: &CatalogShelf, definition| shelf.is_taken_back(definition, &set, w.clock.now_utc(), &FakeEd25519);
    assert_eq!([&one, &other].map(|definition| is_taken_back(&shelf, definition)), [false, false]);

    // The first is taken back: what was begun from it goes on where the one that holds now offers the very same.
    let revoking = |seq: u64, payloads: &[&[u8]]| {
        let revoked =
            |payload: &&[u8]| json!({ "sha256": sha256(payload).to_hex(), "reason": "key leak", "revokedAt": iso(T0) });
        let trust = trust_doc(seq, &w.a, vec![w.a.entry(false)], payloads.iter().map(revoked).collect());
        (w.a.sign(&trust), seq)
    };
    let third = next(3, revoking(2, &[&w.first.payload]), "2026-07-05.11");
    refresh(&mut shelf, &w, &third.candidate(true)).unwrap();
    assert_eq!([&one, &other].map(|definition| is_taken_back(&shelf, definition)), [false, true]);

    // One that does not hold itself takes back the one that is offered, and nothing is left to go by.
    let fourth = next(4, revoking(3, &[&w.first.payload, &third.payload]), "2026-07-05.8");
    assert!(refresh(&mut shelf, &w, &fourth.candidate(true)).is_err());
    assert!(!shelf.has_catalog() && shelf.packages().is_empty() && !shelf.is_withdrawn(&other.id));
    assert!(is_taken_back(&shelf, &one));
}

/// Somebody has the same from elsewhere: the one of the catalogue is installed in its place. Once theirs is there it goes
/// on by the place it is from, and one that brings its key is not left for one that asks for it.
#[test]
fn what_somebody_chose_is_the_one_of_the_catalogue_unless_it_is_there_or_brings_a_key() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, 2);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let mut payload: Value = serde_json::from_slice(&w.first.payload).unwrap();
    let mut definition = payload["packages"][1]["manifest"].take();
    definition["id"] = json!("folder:fetch");
    let plugin = ConvertedPlugin { definition, ..ConvertedPlugin::default() };
    let mut found = ConvertedLocal { plugin, secrets: Vec::new() };
    let (listed, own) = (&shelf.packages()[1], PackageId::new("folder:fetch").unwrap());
    let there = |is_there: bool| is_there.then_some((&own, &listed.facts));
    let of = |found: &ConvertedLocal, is_there| InstalledAs::of(found, &shelf, there(is_there), |_| false);
    assert_eq!(of(&found, false), Ok(InstalledAs::Listed(listed.definition.id.clone())));
    assert_eq!(of(&found, true), Ok(InstalledAs::Itself));
    let placed = beside_nothing(&shelf).place(found.clone(), &serde_json::Map::new()).unwrap();
    assert_eq!(placed.definition.digest, listed.definition.digest);
    assert!(matches!(placed.source, PackageSource::Catalog(_)), "its publication vouches for it");
    let value = SecretValue::new(Redacted::new(String::from("FAKE-in-the-folder")));
    found.secrets.push(ExtractedSecret { need_id: String::from("need_1"), label: String::from("Key"), value });
    assert_eq!(of(&found, false), Ok(InstalledAs::Itself));
}

/// One that is denied, or has a command by the name of the application's own, cannot be installed here. A computer that
/// has no catalog says so, and not that there is no such package.
#[test]
fn a_chat_finds_and_is_offered_only_what_can_be_installed() {
    let mut w = world();
    let mut own = crate::tests::corpus::definitions()["bases"]["bundle"].take();
    let mut entries = own["entries"].as_array_mut().unwrap().iter_mut();
    entries.find(|entry| entry["kind"] == "command").unwrap()["sourceName"] = json!("review");
    let listed = |version: &str| {
        let mut payload: Value = serde_json::from_slice(&listing(version, 2)).unwrap();
        let own = json!({ "id": own["id"], "minKernelRevision": 9, "manifest": own });
        payload["packages"].as_array_mut().unwrap().push(own);
        payload.to_string().into_bytes()
    };
    w.first.payload = listed(&w.first.version);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    let of = |shelf: &CatalogShelf| {
        let ids = ["mcp:chrome-devtools", "mcp:fetch", "claude-code:workbench", "mcp:gone"];
        let found = shelf.search("", "zh");
        let found = found.map(|found| found.iter().map(|found| found.id.as_str().to_owned()).collect::<Vec<_>>());
        (found, ids.map(|id| shelf.offer_in_chat(id).map(|offer| offer.package.definition.id.as_str() == id)))
    };
    let (is_offered, unknown) = (Ok(true), Err(ChatInstallFailure::UnknownId));
    assert_eq!(of(&shelf), (None, [Err(ChatInstallFailure::SourceUnreachable); 4]));
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let [denied, _, _] = shelf.packages() else { panic!("three") };
    let mut advisory = pulled("adv-001", denied.definition.content.digest());
    advisory["catalogId"] = json!("mcp:chrome-devtools");
    let found = |ids: &[&str]| Some(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
    assert_eq!(of(&shelf), (found(&["mcp:chrome-devtools", "mcp:fetch"]), [is_offered, is_offered, unknown, unknown]));

    let next = Publication {
        payload: listed("2026-07-05.10"),
        version: String::from("2026-07-05.10"),
        advisories: vec![advisory],
        ..w.next(w.first.trust.clone(), 1, &w.a)
    };
    refresh(&mut shelf, &w, &next.candidate(false)).unwrap();
    assert_eq!(of(&shelf), (found(&["mcp:fetch"]), [unknown, is_offered, unknown, unknown]));
}

/// Where nothing is installed yet.
fn beside_nothing(shelf: &CatalogShelf) -> Here<'_> {
    Here { shelf, others: Vec::new(), parts: Box::new(|_| None) }
}

/// BR-08 of `plugin-helper-and-hub`: what the assistant made is the user's own, unless the catalogue has the same.
#[test]
fn what_a_chat_wants_is_the_package_of_the_catalogue_or_the_users_own() {
    let mut w = world();
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    let servers = json!({ "mcpServers": { "kit": { "command": "my-server" } } }).to_string();
    let draft = Draft {
        name: String::from("kit"),
        description: String::from("Mine"),
        files: vec![(String::from(".mcp.json"), servers)],
        ..Draft::default()
    };
    let own = draft.package(&beside_nothing(&shelf), &|_| None).unwrap().definition;
    let made = AskedInstall::Made { search: "search-1", draft };
    let listed = |id: &'static str| AskedInstall::Listed { id, needs: serde_json::Map::new() };
    let of = |shelf: &CatalogShelf, asked: &AskedInstall<'_>| {
        let shown = asked.shown(&beside_nothing(shelf), &Searches::default(), &|_| None, "en")?;
        Ok((shown.id.as_str().to_owned(), shown.plan.from))
    };
    let nothing = |failure| Err(NoInstall { failure, detail: String::from("the catalog does not offer this package") });
    assert_eq!(of(&shelf, &made), Ok((own.id.as_str().to_owned(), SourceKind::Own)));
    assert_eq!(of(&shelf, &listed("mcp:kit")), nothing(ChatInstallFailure::SourceUnreachable));

    let mut manifest: Value = serde_json::from_str(&own.json).unwrap();
    manifest["id"] = json!("mcp:kit");
    manifest["source"] = json!({ "kind": "listing", "locator": "mcp:kit" });
    let mut payload: Value = serde_json::from_slice(&listing(&w.first.version, 1)).unwrap();
    let kit = json!({ "id": "mcp:kit", "minKernelRevision": 9, "manifest": manifest });
    payload["packages"].as_array_mut().unwrap().push(kit);
    w.first.payload = payload.to_string().into_bytes();
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let from_catalogue = Ok((String::from("mcp:kit"), SourceKind::Catalog));
    // The catalogue says itself what its connector needs.
    let needs = json!({ "loopbackPorts": [9876] }).as_object().unwrap().clone();
    let with_needs = AskedInstall::Listed { id: "mcp:kit", needs };
    for asked in [&made, &listed("mcp:kit"), &with_needs] {
        assert_eq!(of(&shelf, asked), from_catalogue, "{asked:?}");
    }
    assert_eq!(of(&shelf, &listed("mcp:gone")), nothing(ChatInstallFailure::UnknownId));
}

/// What the assistant makes of a server that the catalogue starts too, under the same name. Its connector is `called` so,
/// and gets the `arguments` and the `environment`.
fn made_to_fetch(called: &str, arguments: &[&str], environment: &Value) -> Draft {
    let server = json!({ "command": "uvx", "args": arguments, "env": environment });
    Draft {
        name: String::from("fetch"),
        description: String::from("Reads the web"),
        files: vec![(String::from(".mcp.json"), json!({ "mcpServers": { called: server } }).to_string())],
        ..Draft::default()
    }
}

/// How the catalogue starts it.
const FETCHES: [&str; 2] = ["--with=mcp==1.29.0", "mcp-server-fetch@2026.6.4"];

/// What the assistant calls a connector is nobody's choice. Everything else of it is what the user allowed: with another
/// switch, version, variable or port it is not the one of the catalogue.
#[test]
fn a_draft_that_starts_what_the_catalogue_starts_is_the_users_own_as_soon_as_more_than_a_name_differs() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, usize::MAX);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let from = |called: &str, arguments: &[&str], environment: Value, needs: Value| {
        let needs = needs.as_object().unwrap().clone();
        let draft = Draft { needs, ..made_to_fetch(called, arguments, &environment) };
        let made = AskedInstall::Made { search: "search-1", draft };
        made.shown(&beside_nothing(&shelf), &Searches::default(), &|_| None, "en").unwrap().plan.from
    };
    let ([with, server], none) = (FETCHES, json!({}));
    for called in ["fetch", "web"] {
        assert_eq!(from(called, &[with, server], none.clone(), none.clone()), SourceKind::Catalog, "{called}");
        for (arguments, environment, needs) in [
            (&["--python=3.12", with, server][..], none.clone(), none.clone()),
            (&[with, "mcp-server-fetch@2026.6.5"], none.clone(), none.clone()),
            (&[with, server], json!({ "HTTPS_PROXY": "http://127.0.0.1:7890" }), none.clone()),
            (&[with, server], none.clone(), json!({ "loopbackPorts": [8080] })),
        ] {
            let told = format!("{called} {arguments:?} {environment} {needs}");
            assert_eq!(from(called, arguments, environment, needs), SourceKind::Own, "{told}");
        }
    }
}

/// A plugin the assistant made before may be called the same. In another project that says nothing of this one, and
/// where it is, what the catalogue has is the catalogue's all the same.
#[test]
fn a_draft_is_compared_with_all_of_the_catalogue_whatever_else_is_called_so() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, usize::MAX);
    let mut shelf = CatalogShelf::new(vec![w.a.root()]);
    refresh(&mut shelf, &w, &w.first.candidate(true)).unwrap();
    let draft = |arguments: &[&str]| made_to_fetch("web", arguments, &json!({}));
    let made = |arguments| draft(arguments).package(&beside_nothing(&shelf), &|_| None).unwrap().definition;
    let facts = |json: &str| PackageFacts::of(&serde_json::from_str(json).unwrap());
    let before = made(&["another-server@1.0.0"]);
    let mut of_git: Value = serde_json::from_str(&made(&["my-server@1.0.0"]).json).unwrap();
    of_git["source"] = json!({ "kind": "git", "locator": "https://git.example.com/fetch" });
    let (git, of_before, of_git) =
        (PackageId::new("git:fetch").unwrap(), facts(&before.json), facts(&of_git.to_string()));
    let placed = |arguments: &[&str], is_here: bool| {
        let others = vec![(&before.id, &of_before), (&git, &of_git)];
        let here = Here { shelf: &shelf, others, parts: Box::new(move |_| is_here.then(Vec::new)) };
        draft(arguments).package(&here, &|_| None).unwrap()
    };
    for is_here in [false, true] {
        let same = placed(&FETCHES, is_here);
        assert!(matches!(same.source, PackageSource::Catalog(_)), "installed where it goes: {is_here}");
        assert_eq!(same.definition.id.as_str(), "mcp:fetch");
    }
    // What the catalogue does not have is the next one of the one before it, or of one from elsewhere that is the same.
    let mine = |is_here| placed(&["my-server@1.0.0"], is_here).definition.id.clone();
    assert_eq!((mine(true), mine(false)), (before.id.clone(), git.clone()));
}

/// What was taken back is not put to work again, as a whole or by one of its parts, while that stands and is about
/// what is installed. It can always be switched off.
#[test]
fn what_the_catalog_took_back_is_switched_off_and_not_on_again() {
    let (w, content, file, other) = (world(), sha256(b"pkg"), sha256(b"file"), sha256(b"next"));
    let (id, scope) = (PackageId::new("package:fixture").unwrap(), InstallScope::Global);
    let about = |changes: Value| {
        let mut notice = pulled("adv-001", &content);
        notice.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        notice
    };
    let of_file = |digest: &Sha256Digest| about(json!({ "digestDomain": "file-sha256", "sha256": digest.to_hex() }));
    let mut of_all = about(json!({}));
    for field in ["sha256", "digestDomain"] {
        of_all.as_object_mut().unwrap().remove(field);
    }
    for (notice, is_taken_back) in [
        (of_all, true),
        (about(json!({})), true),
        (about(json!({ "sha256": other.to_hex() })), false),
        (of_file(&file), true),
        (of_file(&other), false),
        (about(json!({ "catalogId": "package:other" })), false),
        (about(json!({ "status": "withdrawn", "withdrawnAt": iso(T0) })), false),
    ] {
        let publication =
            Publication { advisories: vec![notice.clone()], payload: listing(&w.first.version, 1), ..w.first.clone() };
        let mut shelf = CatalogShelf::new(vec![w.a.root()]);
        refresh(&mut shelf, &w, &publication.candidate(true)).unwrap();
        let package = |enabled| {
            let (id, scope, content) = (id.clone(), scope.clone(), ContentDigest::new(content));
            Snapshot { installed: vec![InstalledPackage { id, scope, content, files: vec![file], enabled }] }
        };
        let whole = |enabled| Command::SetEnabled { id: id.clone(), scope: scope.clone(), enabled };
        let part = |enabled| {
            let (id, scope, entry) = (id.clone(), scope.clone(), String::from("skill:slides"));
            Command::SetComponentEnabled { id, scope, entry, enabled }
        };
        for (is_on, turns, command) in [
            (false, true, whole(true)),
            (false, true, part(true)),
            (true, true, part(true)),
            (true, false, whole(false)),
            (true, false, part(false)),
            (false, false, part(false)),
        ] {
            let (ledger, mut packages) = (Ledger::answering(Ok(())), package(is_on));
            let refused = turns && is_taken_back;
            let expected = if refused { Err(DomainError::Withdrawn) } else { Ok(()) };
            assert_eq!(
                apply_command(&mut packages, command.clone(), &shelf, &ledger),
                expected,
                "{notice} {command:?}"
            );
            assert_eq!(ledger.commits().is_empty(), refused, "{notice} {command:?}");
            assert!(!refused || packages == package(is_on), "{notice} {command:?}");
        }
    }
}

#[test]
fn a_kept_catalog_is_offered_unless_a_later_one_was_seen() {
    let mut w = world();
    w.first.payload = listing(&w.first.version, 1);
    let kept = KeptCatalog { publication: w.first.candidate(true), anchor: None };
    let (known, unread) = (|seen| Ok::<Option<u64>, ()>(seen), Err(()));
    let is_offered = |of_one: Option<(&str, Result<Option<u64>, ()>)>, kept: &KeptCatalog| {
        let mut shelf = CatalogShelf::new(vec![w.a.root()]);
        let seen = |document: &str| of_one.filter(|(one, _)| *one == document).map_or(known(Some(1)), |(_, seen)| seen);
        shelf.take_up(kept, seen, w.clock.now_utc(), &FakeEd25519);
        assert_eq!(shelf.trust().unwrap().committed_trust().is_some(), shelf.has_catalog(), "all of it or nothing");
        shelf.has_catalog()
    };
    assert!(is_offered(None, &kept));
    for document in ["trust", "advisories", "snapshot", "channel:stable"] {
        // Nobody saw one yet, a later one was seen, or it cannot be read which.
        let of_one = [known(None), known(Some(2)), unread].map(|seen| is_offered(Some((document, seen)), &kept));
        assert_eq!(of_one, [true, false, false], "{document}");
    }
    let of_another = KeptCatalog {
        anchor: None,
        publication: Publication { signer: w.b.clone(), ..w.first.clone() }.candidate(true),
    };
    assert!(!is_offered(None, &of_another), "it does not hold");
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
    snapshot["entries"].as_object_mut().unwrap().remove("stable");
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
    withdrawn["status"] = json!("withdrawn");
    withdrawn["withdrawnAt"] = json!(iso(T0));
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
fn versions_order_numerically_per_segment() {
    assert!(version_less("2026-07-05.9", "2026-07-05.10"));
    assert!(!version_less("2026-07-05.10", "2026-07-05.9"));
    assert!(version_less("1.2", "1.2.1"));
    assert!(!version_less("1.02", "1.2"));
    assert!(version_less("1.0-alpha", "1.0-beta"));
}

macro_rules! vector_file {
    ($($name:expr),+) => {
        concat!("../../../../tests/samples/catalog-channels/", $($name),+)
    };
}

macro_rules! vectors {
    ($($name:literal),+ $(,)?) => {
        [$(($name, include_str!(vector_file!($name)), include_str!(vector_file!($name, ".sig")))),+]
    };
}

/// The documents alpha-web published for its readers, each with its signature; `SOURCE.md` beside
/// them pins the revision.
const VECTORS: [(&str, &str, &str); 16] = vectors![
    "advisories.active-with-withdrawnAt.json",
    "advisories.dangling-supersededby.json",
    "advisories.duplicate-id.json",
    "advisories.json",
    "advisories.sha-without-domain.json",
    "advisories.withdrawn-without-withdrawnAt.json",
    "mixmatch.dev-as-stable.json",
    "payload.catalog.json",
    "snapshot.entry-missing.json",
    "snapshot.json",
    "snapshot.member-mismatch.json",
    "snapshot.sequence-mismatch.json",
    "stable.expired.json",
    "stable.json",
    "stable.tampered.json",
    "trust.json",
];

fn vector(name: &str) -> SignedDocument {
    let listed = VECTORS.iter().find(|(own, ..)| *own == name).map(|(_, body, signature)| (*body, *signature));
    let (body, signature) = listed.unwrap_or_else(|| panic!("{name} is not a recorded vector"));
    SignedDocument::published(body.into(), signature).unwrap()
}

/// Accepts exactly the recorded `(message, signature)` pairs under one key. It stands in for the
/// ed25519 primitive the composition root supplies, so these tests cover the documents and the rules.
struct Recorded {
    key: String,
    pairs: Vec<SignedDocument>,
}

impl SignatureVerifierPort for Recorded {
    fn verify_ed25519(&self, public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
        public_key_hex == self.key
            && self.pairs.iter().any(|pair| pair.body == message && pair.signature_hex == signature_hex)
    }
}

fn at(text: &str) -> ManualClock {
    ManualClock::starting_at(crate::encoding::parse_iso_utc(text).unwrap())
}

/// `vectors.json`: what each recorded document must come to when stable is requested.
#[test]
fn the_recorded_publication_vectors_reach_their_expected_outcomes() {
    let index: Value = serde_json::from_str(include_str!(vector_file!("vectors.json"))).unwrap();
    let root = TrustRoot::from_spki_base64(index["signingPublicKeySpkiDerB64"].as_str().unwrap()).unwrap();
    assert_eq!(root.key_id.as_str(), index["keyId"].as_str().unwrap(), "a key id is the digest of the SPKI");
    let names: Vec<&str> = index["cases"].as_array().unwrap().iter().filter_map(|case| case["file"].as_str()).collect();
    let verifier = Recorded {
        key: root.public_key_hex.clone(),
        pairs: names
            .iter()
            .filter(|name| **name != "stable.tampered.json")
            .map(|name| vector(name))
            .chain([vector("payload.catalog.json")])
            .collect(),
    };
    let with = |snapshot: &str, advisories: &str, metadata: &str| CatalogCandidate {
        channel: ReleaseChannel::Stable,
        trust: Some(vector("trust.json")),
        snapshot: vector(snapshot),
        advisories: vector(advisories),
        metadata: vector(metadata),
        payload: vector("payload.catalog.json"),
    };
    let clock = at("2026-07-14T00:00:00Z");
    let verify =
        |candidate: &CatalogCandidate| CatalogTrustState::new(vec![root.clone()]).verify(candidate, &clock, &verifier);

    let set = verify(&with("snapshot.json", "advisories.json", "stable.json")).unwrap();
    assert_eq!(set.metadata.target.catalog_version, "9.9.9");
    assert_eq!(set.payload_digest().to_hex(), index["payload"]["sha256"].as_str().unwrap());

    let pin = CatalogTrustError::SnapshotPinMismatch { document: PinnedDocument::Channel };
    let missing = CatalogTrustError::SnapshotEntryMissing { document: PinnedDocument::Channel };
    for (snapshot, refusal) in [
        ("snapshot.member-mismatch.json", pin.clone()),
        ("snapshot.sequence-mismatch.json", pin),
        ("snapshot.entry-missing.json", missing),
    ] {
        assert_eq!(verify(&with(snapshot, "advisories.json", "stable.json")).unwrap_err(), refusal, "{snapshot}");
    }
    for (metadata, refused) in [
        ("stable.tampered.json", CatalogTrustError::SignatureInvalid { document: CatalogDocument::Channel }),
        (
            "mixmatch.dev-as-stable.json",
            CatalogTrustError::ChannelMismatch { requested: ReleaseChannel::Stable, found: ReleaseChannel::Dev },
        ),
    ] {
        let candidate = with("snapshot.json", "advisories.json", metadata);
        assert_eq!(verify(&candidate).unwrap_err(), refused, "{metadata}");
    }
    let expired = verify(&with("snapshot.json", "advisories.json", "stable.expired.json")).unwrap_err();
    assert!(matches!(expired, CatalogTrustError::DocumentExpired { document: CatalogDocument::Channel, .. }));

    // The R14 vectors pass the schema and fail as documents.
    for name in names.iter().filter(|name| name.starts_with("advisories.") && **name != "advisories.json") {
        let document: CatalogAdvisoriesV1 = parse(&vector(name).body, CatalogDocument::Advisories).unwrap();
        assert!(advisories_form(&document), "{name}");
        assert!(!advisories_consistent(&document), "{name}");
        assert!(verify(&with("snapshot.json", name, "stable.json")).is_err(), "{name}");
    }
    let advisories: CatalogAdvisoriesV1 = parse(&vector("advisories.json").body, CatalogDocument::Advisories).unwrap();
    assert!(advisories_consistent(&advisories));
    let content = ContentDigest::new(sha256(b"any"));
    let denied = |id: &str| advisories.denying_package(&PackageId::new(id).unwrap(), &content, &[]).is_some();
    assert!(denied("skill:vector-demo"));
    assert!(!denied("mcp:vector-mcp"), "a withdrawn notice blocks nothing");
    let trust: CatalogTrustV1 = parse(&vector("trust.json").body, CatalogDocument::Trust).unwrap();
    assert_eq!(trust.revoked_targets[0].sha256.to_hex(), "d".repeat(64));
}

/// The recorded publication, fetched from a server that has it.
#[test]
fn a_publication_is_fetched_file_by_file_and_its_payload_only_where_the_signed_documents_say() {
    const BASE: &str = "https://codepuppy.cn/catalog/v2";
    let index: Value = serde_json::from_str(include_str!(vector_file!("vectors.json"))).unwrap();
    let root = TrustRoot::from_spki_base64(index["signingPublicKeySpkiDerB64"].as_str().unwrap()).unwrap();
    let genuine = ["trust.json", "snapshot.json", "advisories.json", "stable.json", "payload.catalog.json"];
    let verifier = Recorded { key: root.public_key_hex.clone(), pairs: genuine.map(vector).to_vec() };
    let (state, clock) = (CatalogTrustState::new(vec![root]), at("2026-07-14T00:00:00Z"));
    // `stable` is the channel document the server has, `sealed` what stands in the file of its signature.
    let fetch = |stable: &str, sealed: Option<&str>| {
        let asked = Mutex::new(Vec::new());
        let download = |url: &str, within: Duration, most: usize| {
            let path = url.strip_prefix(BASE).and_then(|path| path.strip_prefix('/')).unwrap();
            asked.lock().unwrap().push((path.to_owned(), within.as_secs(), most));
            let (path, is_signature) = path.strip_suffix(".sig").map_or((path, false), |path| (path, true));
            let (name, sealed) = match path {
                "channels/stable.json" => (stable, sealed),
                "releases/9.9.9/catalog.json" => ("payload.catalog.json", None),
                other => (other.strip_prefix("channels/").unwrap(), None),
            };
            let (_, body, signature) = VECTORS.iter().find(|(own, ..)| *own == name).unwrap();
            Ok(if is_signature { sealed.unwrap_or(signature) } else { body }.as_bytes().to_vec())
        };
        let fetched: Result<_, NotPublished> = state.publication(BASE, &clock, &verifier, &download);
        (fetched, asked.into_inner().unwrap())
    };

    let (candidate, asked) = fetch("stable.json", None);
    assert_eq!(state.verify(&candidate.unwrap(), &clock, &verifier).unwrap().metadata.target.catalog_version, "9.9.9");
    let files = ["channels/trust", "channels/snapshot", "channels/advisories", "channels/stable"];
    let documents = files.map(|name| (format!("{name}.json"), 512 * 1024));
    let payload = (String::from("releases/9.9.9/catalog.json"), 2 * 1024 * 1024);
    let each = documents.into_iter().chain([payload]);
    let each = each.flat_map(|(at, most)| [(at.clone(), 8, most), (format!("{at}.sig"), 8, 8 * 1024)]);
    assert_eq!(asked, each.collect::<Vec<_>>());

    // Neither one that somebody else wrote nor one with a page in the place of its signature leads anywhere.
    let forged = NotPublished::Untrusted(CatalogTrustError::SignatureInvalid { document: CatalogDocument::Channel });
    for (stable, sealed, refused) in [
        ("stable.tampered.json", None, forged),
        ("stable.json", Some("<html>please sign in</html>"), NotPublished::WrongContent),
    ] {
        let (fetched, asked) = fetch(stable, sealed);
        assert_eq!((fetched.unwrap_err(), asked.len()), (refused, 8), "{stable}");
    }
}

/// `resources/catalog-v2/snapshot.json`: the set the desktop ships, signed by the production key.
#[test]
fn the_bundled_production_set_verifies_under_the_built_in_key() {
    let bundle = include_str!("../../../../tests/samples/catalog-v2/snapshot.json");
    let bundle: Value = serde_json::from_str(bundle).unwrap();
    let signed = |value: &Value| {
        SignedDocument::published(value["body"].as_str().unwrap().into(), value["sig"].as_str().unwrap()).unwrap()
    };
    let stable = &bundle["channels"]["stable"];
    let candidate = CatalogCandidate {
        channel: ReleaseChannel::Stable,
        trust: Some(signed(&bundle["trust"])),
        snapshot: signed(&stable["snapshot"]),
        advisories: signed(&bundle["advisories"]),
        metadata: signed(&stable["doc"]),
        payload: signed(&stable["payload"]),
    };
    let root = TrustRoot::from_spki_base64(BUILTIN_CATALOG_KEY).unwrap();
    let verifier = Recorded {
        key: root.public_key_hex.clone(),
        pairs: vec![
            candidate.trust.clone().unwrap(),
            candidate.snapshot.clone(),
            candidate.advisories.clone(),
            candidate.metadata.clone(),
            candidate.payload.clone(),
        ],
    };
    let metadata: CatalogChannelMetadataV1 = parse(&candidate.metadata.body, CatalogDocument::Channel).unwrap();
    let clock = ManualClock::starting_at(metadata.published_at);
    let set = CatalogTrustState::new(vec![root]).verify(&candidate, &clock, &verifier).unwrap();
    let payload: Value = serde_json::from_slice(&set.payload.body).unwrap();
    assert_eq!(payload["version"].as_str(), Some(set.metadata.target.catalog_version.as_str()));

    // Kept, it is still there long after it expired; it is never taken for a fresh one, and a broken one is none.
    let root = TrustRoot::from_spki_base64(BUILTIN_CATALOG_KEY).unwrap();
    let late = UtcTimestamp::from_epoch_millis(metadata.expires_at.epoch_millis() + 10 * 365 * 86_400_000);
    let mut state = CatalogTrustState::new(vec![root]);
    let expired = state.verify(&candidate, &ManualClock::starting_at(late), &verifier);
    assert!(matches!(expired, Err(CatalogTrustError::DocumentExpired { .. })), "{expired:?}");
    let mut broken = candidate.clone();
    broken.payload.body.push(b' ');
    assert!(state.restore(&broken, None, late, &verifier).is_err());
    assert!(state.committed_trust().is_none() && state.committed_channel(ReleaseChannel::Stable).is_none());
    assert_eq!(state.restore(&candidate, None, late, &verifier).as_ref(), Ok(&set));
    assert!(state.last_known_good(ReleaseChannel::Stable, &ManualClock::starting_at(late), &verifier).is_ok());
}
