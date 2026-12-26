//! Storage implementations of the extensions domain's ledger ports:
//! * [`LedgerConsents`] implements [`SkillConsentLedger`] for remote MCP skill consents.
//! * [`LedgerMarks`] implements [`CatalogStorePort`] for verified catalog high-water marks.

use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_extensions::catalog_trust::{
    CatalogAdvisoriesV1, CatalogStorePort, CatalogTrustV1, CoherentCatalogSet, SignedDocument,
};
use codepuppy_extensions::skill_consent::{SkillConsentLedger, SkillKey, SkillScope};

use super::{ChannelStateRecord, ChannelTarget, ConsentScope, PackagesDb, PackagesDbError, SkillConsentKey};

/// The consents to skills in the ledger; `None` while there is no ledger, and then nothing was
/// agreed to.
pub struct LedgerConsents<'a> {
    db: Option<&'a PackagesDb>,
    at: UtcTimestamp,
}

impl<'a> LedgerConsents<'a> {
    pub const fn new(db: Option<&'a PackagesDb>, at: UtcTimestamp) -> Self {
        Self { db, at }
    }

    /// Stands for a consent that was withdrawn: the ledger only replaces a consent, and no skill
    /// has this for its digest, which is always one of a JSON array.
    fn withdrawn() -> Sha256Digest {
        Sha256Digest::hash_bytes(b"codepuppy.skill-consent.withdrawn")
    }

    pub fn row(key: &SkillKey) -> SkillConsentKey {
        let scope = match &key.scope {
            SkillScope::Global => ConsentScope::Global,
            SkillScope::Project(project) => ConsentScope::Project(project.clone()),
        };
        SkillConsentKey { scope, server_key: key.server.clone(), skill_id: key.uri.clone() }
    }
}

impl SkillConsentLedger for LedgerConsents<'_> {
    type Error = PackagesDbError;

    fn consented(&self, key: &SkillKey) -> Result<Option<Sha256Digest>, PackagesDbError> {
        let held = self.db.map(|db| db.mcp_skill_consent(&Self::row(key))).transpose()?.flatten();
        Ok(held.filter(|content| *content != Self::withdrawn()))
    }

    fn record(&self, key: &SkillKey, content: &Sha256Digest) -> Result<(), PackagesDbError> {
        let db = self.db.ok_or(PackagesDbError::InvalidInput)?;
        db.record_mcp_skill_consent_tx(&Self::row(key), content, self.at)
    }

    fn withdraw(&self, key: &SkillKey) -> Result<(), PackagesDbError> {
        match (self.db, self.consented(key)?) {
            (Some(db), Some(_)) => db.record_mcp_skill_consent_tx(&Self::row(key), &Self::withdrawn(), self.at),
            _ => Ok(()),
        }
    }
}

/// Keeps the durable high-water marks of verified catalog documents in the ledger, so an older
/// publication is refused after a restart too.
pub struct LedgerMarks<'a> {
    db: &'a PackagesDb,
    at: UtcTimestamp,
    /// Why the ledger took no mark, in its own words.
    refused: Mutex<Option<PackagesDbError>>,
}

impl<'a> LedgerMarks<'a> {
    pub const fn new(db: &'a PackagesDb, at: UtcTimestamp) -> Self {
        Self { db, at, refused: Mutex::new(None) }
    }

    /// The underlying ledger refusal captured during the last port call, if any.
    pub fn refused(&self) -> Option<PackagesDbError> {
        *self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(
        &self,
        document: &str,
        signed: &SignedDocument,
        (sequence, expires): (u64, UtcTimestamp),
        target: Option<ChannelTarget>,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let record = ChannelStateRecord {
            document: document.to_owned(),
            sequence,
            sha256: signed.digest(),
            expires,
            verified_at: self.at,
            target,
        };
        self.db.update_channel_state_tx(&record).map(|_| ()).map_err(|error| {
            *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
            MutationFailure::definite(StorageFailure::Other)
        })
    }
}

impl CatalogStorePort for LedgerMarks<'_> {
    fn persist_trust(&self, trust: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let document: CatalogTrustV1 =
            serde_json::from_slice(&trust.body).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.mark("trust", trust, (document.sequence, document.expires_at), None)
    }

    fn persist_advisories(&self, advisories: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let document: CatalogAdvisoriesV1 =
            serde_json::from_slice(&advisories.body).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.mark("advisories", advisories, (document.sequence, document.expires_at), None)
    }

    fn persist_coherent_set(&self, set: &CoherentCatalogSet) -> Result<(), MutationFailure<StorageFailure>> {
        let (snapshot, metadata) = (&set.snapshot, &set.metadata);
        self.mark("snapshot", &set.snapshot_signed, (snapshot.sequence, snapshot.expires_at), None)?;
        let target =
            ChannelTarget { catalog_version: metadata.target.catalog_version.clone(), sha256: metadata.target.sha256 };
        // Only the stable channel is ever asked for.
        self.mark("channel:stable", &set.metadata_signed, (metadata.sequence, metadata.expires_at), Some(target))
    }
}
