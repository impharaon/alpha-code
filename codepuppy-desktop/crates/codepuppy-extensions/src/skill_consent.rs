//! The user's consent to a skill a connector offers (ADR-054#mcp), as the published desktop keeps it
//! (`packages/ui-mac/src/main/mcp-skill-consent-host.ts`).
//!
//! - A consent is bound to exactly what the skill consisted of when it was given: the listed files with
//!   their digests, or the bytes of the root file of a skill that lists none. The digest is worked out
//!   here from what the engine saw and never taken from it.
//! - The engine observes, reads and withdraws; only the user allows ([`SkillConsents::allow`]), and only
//!   what they were shown: another digest or a later revision is not it.
//! - Content that changed withdraws the consent for good. The old content coming back does not bring it
//!   back.
//! - The ledger holds what was decided. What was seen, and how often it changed, is known for one run of
//!   the app.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::ProjectId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::Serialize;
use serde_json::{Value, json};

/// Whom the connector of a skill serves.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkillScope {
    Global,
    Project(ProjectId),
}

/// One skill a connector offers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SkillKey {
    pub scope: SkillScope,
    pub server: String,
    pub uri: String,
}

/// One listed file of a skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillFile {
    pub uri: String,
    pub digest: Sha256Digest,
    pub size: u64,
}

/// What a skill consists of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillContent {
    Listed(Vec<SkillFile>),
    /// Its files are found out as they are read. Its root file, once that was read.
    Dynamic(Option<Vec<u8>>),
}

/// A skill as the engine saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenSkill {
    pub key: SkillKey,
    /// What its connector is called, for the user only: it identifies nothing.
    pub server_name: String,
    pub name: String,
    pub description: String,
    pub content: SkillContent,
}

/// What a consent to a skill is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillBinding {
    Listed,
    Root { sha256: Sha256Digest, bytes: u64 },
}

/// The exact content of a skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillDigest {
    pub binding: SkillBinding,
    pub content: Sha256Digest,
}

impl SkillContent {
    /// `None` while there is nothing to bind to.
    fn digest(&self, uri: &str) -> Option<SkillDigest> {
        let (binding, named) = match self {
            Self::Listed(files) => {
                let mut files: Vec<_> = files.iter().collect();
                files.sort_by(|one, other| one.uri.as_bytes().cmp(other.uri.as_bytes()));
                let files = files.into_iter().map(|file| json!([file.uri, file.digest.to_prefixed(), file.size]));
                (SkillBinding::Listed, json!([uri, files.collect::<Vec<_>>()]))
            }
            Self::Dynamic(root) => {
                let root = root.as_ref()?;
                let (sha256, bytes) = (Sha256Digest::hash_bytes(root), u64::try_from(root.len()).ok()?);
                (SkillBinding::Root { sha256, bytes }, json!([uri, "dynamic", sha256.to_hex(), bytes]))
            }
        };
        Some(SkillDigest { binding, content: Sha256Digest::hash_bytes(named.to_string().as_bytes()) })
    }
}

/// How the consent to a skill stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsentState {
    /// Nothing of the skill was seen that a consent could be bound to.
    Unbound,
    Unapproved(SkillDigest),
    Approved(SkillDigest),
    /// There was a consent, to other content.
    Changed(SkillDigest),
}

impl ConsentState {
    /// `McpSkillConsentState` of `packages/util/src/codepuppy-skill-consent.ts`.
    pub fn to_json(&self) -> Value {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Told {
            state: &'static str,
            #[serde(skip_serializing_if = "Value::is_null")]
            binding: Value,
            #[serde(skip_serializing_if = "Option::is_none")]
            content_sha256: Option<String>,
        }
        let (state, digest) = match self {
            Self::Unbound => ("unapproved", None),
            Self::Unapproved(digest) => ("unapproved", Some(digest)),
            Self::Approved(digest) => ("approved", Some(digest)),
            Self::Changed(digest) => ("changed", Some(digest)),
        };
        let binding = match digest.map(|digest| &digest.binding) {
            None => Value::Null,
            Some(SkillBinding::Listed) => json!({ "kind": "static" }),
            Some(SkillBinding::Root { sha256, bytes }) => {
                json!({ "kind": "dynamic", "skillMdSha256": sha256.to_hex(), "skillMdByteLength": bytes })
            }
        };
        json!(Told { state, binding, content_sha256: digest.map(|digest| digest.content.to_hex()) })
    }
}

/// The answer to a question about a skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillConsent {
    pub state: ConsentState,
    /// Grows with whatever changed about the skill in this run of the app.
    pub revision: u64,
}

/// A skill that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskedSkill {
    pub key: SkillKey,
    pub server_name: String,
    pub name: String,
    pub description: String,
    /// The user agreed to other content of it before.
    pub changed: bool,
    pub revision: u64,
    /// What the user agrees to; `None` while its root file was not read, and nothing can be agreed to.
    pub content: Option<Sha256Digest>,
}

/// Where the consents are kept.
pub trait SkillConsentLedger {
    type Error;

    /// The content the user agreed to and nobody withdrew.
    fn consented(&self, key: &SkillKey) -> Result<Option<Sha256Digest>, Self::Error>;
    fn record(&self, key: &SkillKey, content: &Sha256Digest) -> Result<(), Self::Error>;
    /// Withdraws a consent that is there.
    fn withdraw(&self, key: &SkillKey) -> Result<(), Self::Error>;
}

/// Why the user's answer about a skill was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AnswerRefused<E> {
    /// What the user was shown is not what there is now.
    #[error("the skill is another one by now")]
    Changed,
    #[error("the consent could not be recorded")]
    Ledger(E),
}

struct Observed {
    seen: SeenSkill,
    digest: Option<SkillDigest>,
    revision: u64,
    /// A consent was withdrawn since the user last gave one.
    withdrawn: bool,
    /// The revision the user put off.
    put_off: Option<u64>,
}

impl Observed {
    fn state(&self, consented: Option<&Sha256Digest>) -> ConsentState {
        let Some(digest) = self.digest.clone() else { return ConsentState::Unbound };
        if consented == Some(&digest.content) {
            ConsentState::Approved(digest)
        } else if self.withdrawn {
            ConsentState::Changed(digest)
        } else {
            ConsentState::Unapproved(digest)
        }
    }

    fn consent(&self, consented: Option<&Sha256Digest>) -> SkillConsent {
        SkillConsent { state: self.state(consented), revision: self.revision }
    }
}

const NOTHING_SEEN: SkillConsent = SkillConsent { state: ConsentState::Unbound, revision: 0 };

/// The skills the engines saw in this run of the app.
#[derive(Default)]
pub struct SkillConsents {
    observed: BTreeMap<SkillKey, Observed>,
}

impl SkillConsents {
    /// Takes note of a skill as it is now. A consent to anything else of it is over.
    pub fn observe<L: SkillConsentLedger>(&mut self, seen: SeenSkill, ledger: &L) -> Result<SkillConsent, L::Error> {
        let consented = ledger.consented(&seen.key)?;
        let digest = seen.content.digest(&seen.key.uri);
        let content = digest.as_ref().map(|digest| digest.content);
        let stale = consented.is_some() && consented != content;
        if stale {
            ledger.withdraw(&seen.key)?;
        }
        let consented = consented.filter(|_| !stale);
        let known = self.observed.get(&seen.key);
        let same = known.is_some_and(|known| known.digest == digest);
        let current = Observed {
            digest,
            revision: known.map_or(0, |known| known.revision).saturating_add(u64::from(!same)),
            withdrawn: consented.is_none() && (stale || known.is_some_and(|known| known.withdrawn)),
            put_off: known.and_then(|known| known.put_off),
            seen,
        };
        let consent = current.consent(consented.as_ref());
        self.observed.insert(current.seen.key.clone(), current);
        Ok(consent)
    }

    /// How the consent to a skill stands. `listed` is the skill as its connector lists it now, if it does.
    pub fn read<L: SkillConsentLedger>(
        &mut self,
        key: &SkillKey,
        listed: Option<SeenSkill>,
        ledger: &L,
    ) -> Result<SkillConsent, L::Error> {
        let known = self.observed.get(key);
        let bound = known.and_then(|known| known.digest.as_ref()).map(|digest| &digest.binding);
        match listed.filter(|listed| &listed.key == key) {
            // What was agreed to was a list of files, and there is none any more.
            Some(listed)
                if bound == Some(&SkillBinding::Listed) && matches!(listed.content, SkillContent::Dynamic(_)) =>
            {
                ledger.withdraw(key)?;
                let revision = known.map_or(0, |known| known.revision).saturating_add(1);
                let put_off = known.and_then(|known| known.put_off);
                let current = Observed { digest: None, revision, withdrawn: true, put_off, seen: listed };
                self.observed.insert(key.clone(), current);
            }
            // Listing one says nothing of what it consists of: that is observed.
            Some(listed) if bound.is_none() => {
                let (revision, withdrawn) = known.map_or((0, false), |known| (known.revision, known.withdrawn));
                let put_off = known.and_then(|known| known.put_off);
                self.observed
                    .insert(key.clone(), Observed { digest: None, revision, withdrawn, put_off, seen: listed });
            }
            _ => {}
        }
        let consented = ledger.consented(key)?;
        Ok(self.observed.get(key).map_or(NOTHING_SEEN, |known| known.consent(consented.as_ref())))
    }

    /// What was read of a skill contradicts what the user agreed to: the consent is over until they give
    /// another one.
    pub fn invalidate<L: SkillConsentLedger>(&mut self, key: &SkillKey, ledger: &L) -> Result<SkillConsent, L::Error> {
        ledger.withdraw(key)?;
        let Some(known) = self.observed.get_mut(key) else { return Ok(NOTHING_SEEN) };
        known.withdrawn = true;
        known.revision = known.revision.saturating_add(1);
        Ok(known.consent(None))
    }

    /// The user agrees to `content` as it was shown at `revision`.
    pub fn allow<L: SkillConsentLedger>(
        &mut self,
        key: &SkillKey,
        content: &Sha256Digest,
        revision: u64,
        ledger: &L,
    ) -> Result<SkillConsent, AnswerRefused<L::Error>> {
        let shown = |known: &&mut Observed| {
            known.revision == revision && known.digest.as_ref().is_some_and(|digest| digest.content == *content)
        };
        let known = self.observed.get_mut(key).filter(shown).ok_or(AnswerRefused::Changed)?;
        ledger.record(key, content).map_err(AnswerRefused::Ledger)?;
        known.withdrawn = false;
        // An engine that withdrew the last consent takes this one as a new decision.
        known.revision = known.revision.saturating_add(1);
        Ok(known.consent(Some(content)))
    }

    /// The user does not want to be asked about the skill as it was at `revision`. Nothing is decided.
    pub fn put_off(&mut self, key: &SkillKey, revision: u64) {
        if let Some(known) = self.observed.get_mut(key) {
            known.put_off = Some(revision);
        }
    }

    /// The skills that wait for the user. None does while the ledger cannot tell what they decided.
    pub fn asked<L: SkillConsentLedger>(&self, ledger: &L) -> Vec<AskedSkill> {
        let waiting = |known: &Observed| -> Result<Option<AskedSkill>, L::Error> {
            let state = known.state(ledger.consented(&known.seen.key)?.as_ref());
            if matches!(state, ConsentState::Approved(_)) || known.put_off == Some(known.revision) {
                return Ok(None);
            }
            let SeenSkill { key, server_name, name, description, .. } = known.seen.clone();
            let content = known.digest.as_ref().map(|digest| digest.content);
            let changed = matches!(state, ConsentState::Changed(_));
            Ok(Some(AskedSkill { key, server_name, name, description, changed, revision: known.revision, content }))
        };
        let waiting: Result<Vec<_>, _> = self.observed.values().map(waiting).collect();
        waiting.map_or_else(|_| Vec::new(), |waiting| waiting.into_iter().flatten().collect())
    }
}

#[cfg(test)]
mod tests;
