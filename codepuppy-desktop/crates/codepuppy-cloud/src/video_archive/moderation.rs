//! Moderation keywords (writer `chat-archive-moderation`), mirroring
//! `packages/ui-mac/src/shared/moderation-keywords.ts` and `main/moderation-keywords.ts`.
//!
//! Matching must agree with the server's `matchKeywords` rule for rule: plain substring
//! containment, both sides lower-cased, stored words trimmed, blank words skipped, hits in list
//! order without deduplication, and no Unicode normalisation. The local check only tells a
//! person at once that a message will not pass; the server's review is the authority.
//!
//! Without a synced list nothing is blocked (fail-open, as approved): a check that was not
//! made does not pretend it was. A 401 drops the list (it belongs to another identity now); a
//! 5xx keeps the last one. Each installed list is versioned by a monotonic revision and the
//! SHA-256 of its canonical form.

use codepuppy_contracts::entities::{AccountEpoch, CloudAuthMode};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest};
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::jobs::{CloudAnswer, CloudContext, CloudFailure, CloudJobService};
use crate::tools::{CloudRequestPlanner, CloudRoute, RequestSpec};

/// One enabled keyword.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModerationKeyword {
    pub category_code: String,
    pub keyword: String,
}

/// A keyword the text contains, as stored (not trimmed or folded).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeywordHit {
    pub category_code: String,
    pub keyword: String,
}

/// Every enabled keyword `text` contains.
pub fn match_keywords(text: &str, keywords: &[ModerationKeyword]) -> Vec<KeywordHit> {
    let haystack = text.to_lowercase();
    keywords
        .iter()
        .filter(|entry| {
            let needle = entry.keyword.trim().to_lowercase();
            !needle.is_empty() && haystack.contains(&needle)
        })
        .map(|entry| KeywordHit { category_code: entry.category_code.clone(), keyword: entry.keyword.clone() })
        .collect()
}

/// `ChatArchiveKeywordsResponseV1` (POSTEL_READ).
#[derive(Deserialize)]
struct KeywordsResponseWire {
    keywords: Vec<ModerationKeyword>,
}

/// Decodes the keyword list. A malformed answer is not an empty list.
pub fn decode_keywords_response(bytes: &[u8]) -> Result<Vec<ModerationKeyword>, DomainError> {
    serde_json::from_slice::<KeywordsResponseWire>(bytes)
        .map(|wire| wire.keywords)
        .map_err(|_| DomainError::ContractIncompatible)
}

/// An installed keyword list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModerationKeywordsSnapshot {
    revision: u64,
    digest: Sha256Digest,
    keywords: Vec<ModerationKeyword>,
}

impl ModerationKeywordsSnapshot {
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub const fn digest(&self) -> &Sha256Digest {
        &self.digest
    }

    pub fn keywords(&self) -> &[ModerationKeyword] {
        &self.keywords
    }
}

fn digest_of(keywords: &[ModerationKeyword]) -> Sha256Digest {
    // Serialising plain strings in declared field order cannot fail and is canonical.
    Sha256Digest::hash_bytes(&serde_json::to_vec(keywords).unwrap_or_default())
}

/// Result of one sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModerationRefresh {
    Updated,
    Unchanged,
    /// No answer was obtained; the last list stays.
    Unavailable,
}

/// The keyword list this machine holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModerationKeywordStore {
    snapshot: Option<ModerationKeywordsSnapshot>,
    revisions: u64,
    /// The account the list was read for.
    owner: Option<AccountEpoch>,
}

impl ModerationKeywordStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn snapshot(&self) -> Option<&ModerationKeywordsSnapshot> {
        self.snapshot.as_ref()
    }

    /// Installs a freshly synced list; an identical list keeps its revision.
    pub fn install(&mut self, keywords: Vec<ModerationKeyword>) -> ModerationRefresh {
        let digest = digest_of(&keywords);
        if self.snapshot.as_ref().is_some_and(|current| current.digest == digest) {
            return ModerationRefresh::Unchanged;
        }
        self.revisions = self.revisions.saturating_add(1);
        self.snapshot = Some(ModerationKeywordsSnapshot { revision: self.revisions, digest, keywords });
        ModerationRefresh::Updated
    }

    /// The account changed to `epoch`: a list read for another one is dropped.
    pub fn account_changed(&mut self, epoch: AccountEpoch) {
        if self.owner.is_some_and(|owner| owner != epoch) {
            self.snapshot = None;
            self.owner = None;
        }
    }

    /// The archive credential was refused: the list no longer belongs to this identity.
    pub fn on_unauthorized(&mut self) {
        self.snapshot = None;
    }

    /// The sync failed for another reason: keep the last list.
    pub const fn on_unavailable(&self) -> ModerationRefresh {
        ModerationRefresh::Unavailable
    }

    /// The first keyword `text` contains; `None` without a list.
    pub fn first_hit(&self, text: &str) -> Option<KeywordHit> {
        let snapshot = self.snapshot.as_ref()?;
        match_keywords(text, &snapshot.keywords).into_iter().next()
    }
}

/// Who blocked content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentBlockSource {
    /// The model provider stopped on its content policy.
    Provider,
    /// The synced keyword list matched before sending.
    LocalKeywords,
}

/// Whether content passed moderation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModerationVerdict {
    Clear,
    BlockedByModeration { source: ContentBlockSource, category_code: Option<String> },
}

/// Provider finish reasons that mean a content-policy stop.
const POLICY_FINISHES: [&str; 6] =
    ["content_filter", "content-filter", "safety", "prohibited_content", "blocklist", "spii"];

/// Classifies a chat or automation turn: a provider policy stop first, then the keyword list.
/// Only a real block is reported as one; anything else is clear.
pub fn classify_content(
    text: &str,
    provider_finish: Option<&str>,
    store: &ModerationKeywordStore,
) -> ModerationVerdict {
    if provider_finish.is_some_and(|finish| POLICY_FINISHES.iter().any(|policy| finish.eq_ignore_ascii_case(policy))) {
        return ModerationVerdict::BlockedByModeration { source: ContentBlockSource::Provider, category_code: None };
    }
    match store.first_hit(text) {
        Some(hit) => ModerationVerdict::BlockedByModeration {
            source: ContentBlockSource::LocalKeywords,
            category_code: Some(hit.category_code),
        },
        None => ModerationVerdict::Clear,
    }
}

impl CloudJobService {
    /// Reads the keyword list of the current account. A refused credential drops the held list;
    /// no answer keeps it. An answer that arrives after the account changed is discarded.
    pub fn sync_keywords(
        &self,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<ModerationRefresh, DomainError> {
        let epoch = ctx.account.current_epoch();
        let request = planner.plan(RequestSpec {
            epoch,
            request_id: ctx.ids.mint_request_id()?,
            route: CloudRoute::ArchiveKeywords,
            auth: CloudAuthMode::ArchiveAccess,
            tool: None,
            job: None,
            query: Vec::new(),
            body: Vec::new(),
            uploads: Vec::new(),
        })?;
        let (answer, _) = self.send_once_or_renew(&request, ctx);
        if ctx.account.current_epoch() != epoch {
            return Err(DomainError::StaleEpoch);
        }
        match answer {
            Ok(CloudAnswer::Body(body)) => {
                let keywords = decode_keywords_response(&body)?;
                let mut store = self.keywords();
                store.owner = Some(epoch);
                Ok(store.install(keywords))
            }
            Ok(CloudAnswer::Accepted { .. }) => Err(DomainError::ContractIncompatible),
            Err(MutationFailure::Definite { error }) => {
                if error == CloudFailure::Unauthorized {
                    self.keywords().on_unauthorized();
                }
                Err(DomainError::Refused(error))
            }
            Err(MutationFailure::Ambiguous { .. }) => Ok(self.keywords().on_unavailable()),
        }
    }

    /// Checks a turn of `epoch`'s account against the list read for it. Without one nothing is
    /// blocked.
    pub fn moderate(&self, epoch: AccountEpoch, text: &str, provider_finish: Option<&str>) -> ModerationVerdict {
        let store = self.keywords();
        if store.owner == Some(epoch) {
            classify_content(text, provider_finish, &store)
        } else {
            classify_content(text, provider_finish, &ModerationKeywordStore::new())
        }
    }

    /// The list held now.
    pub fn moderation_keywords(&self) -> Option<ModerationKeywordsSnapshot> {
        self.keywords().snapshot().cloned()
    }
}
