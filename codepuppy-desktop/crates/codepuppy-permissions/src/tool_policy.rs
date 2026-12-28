//! The document in which the user's tool settings are kept, as the engine's extension reads it
//! (`packages/ext/src/policy/store.ts`, `packages/schema/src/codepuppy-tool-policy.ts`).
//!
//! There is one document per account and workspace. The extension refuses a whole document over one
//! bad record, since that one may have been a denial, so nothing is written here that it would not
//! read. It judges by the document; the desktop only writes it, because the folder it is in is closed
//! to what runs in the fence.

use std::cmp::Reverse;
use std::collections::HashSet;

use codepuppy_contracts::entities::{CanonicalDirectory, ToolOrigin};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::StorageFailure;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::press::Needed;
use crate::rules::AccountPartition;

const VERSION: u32 = 1;

/// The workspace of the rules that count wherever a folder has none of its own (`USER_GLOBAL_WORKSPACE`).
pub const EVERYWHERE: &str = "user-global";

/// Why a document cannot be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ToolPolicyError {
    #[error("the account and the workspace of a tool policy must be named")]
    UnnamedPartition,
    #[error("a tool policy record is not one the engine reads")]
    InvalidRecord,
    #[error("two tool policy records are about the same tools")]
    DuplicateSelector,
}

/// Whose document it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PartitionParts")]
pub struct ToolPolicyPartition {
    account: String,
    workspace: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartitionParts {
    account: String,
    workspace: String,
}

impl TryFrom<PartitionParts> for ToolPolicyPartition {
    type Error = ToolPolicyError;

    fn try_from(PartitionParts { account, workspace }: PartitionParts) -> Result<Self, Self::Error> {
        Self::new(account, workspace)
    }
}

impl ToolPolicyPartition {
    pub fn new(account: impl Into<String>, workspace: impl Into<String>) -> Result<Self, ToolPolicyError> {
        let (account, workspace) = (account.into(), workspace.into());
        if account.is_empty() || workspace.is_empty() {
            return Err(ToolPolicyError::UnnamedPartition);
        }
        Ok(Self { account, workspace })
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The name of its file, which tells neither (`policyFilePath`).
    pub fn file_name(&self) -> String {
        // The members stand in the order of their names.
        let named = serde_json::to_vec(self).unwrap_or_default();
        format!("{}.json", Sha256Digest::hash_bytes(&named).to_hex())
    }
}

/// The groups the settings show tools in (`ToolClass`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolClass {
    Builtin,
    CodepuppyCloud,
    CodepuppyBundled,
    ThirdPartyMcp,
    Plugin,
}

impl ToolClass {
    /// In the order the settings show them.
    pub const ALL: [Self; 5] =
        [Self::Builtin, Self::CodepuppyBundled, Self::CodepuppyCloud, Self::ThirdPartyMcp, Self::Plugin];

    /// What the tools of it go by before the user chose anything (`classDefaultState`).
    pub const fn default_state(self) -> ToolPolicyState {
        match self {
            Self::Builtin => ToolPolicyState::Enabled,
            Self::CodepuppyCloud | Self::CodepuppyBundled | Self::ThirdPartyMcp | Self::Plugin => ToolPolicyState::Ask,
        }
    }
}

/// Which tools a record is about (`ToolPolicySelector`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "level", rename_all = "kebab-case")]
pub enum ToolPolicySelector {
    Class { class: ToolClass },
    Service { source: ToolOrigin, origin: String },
    Tool { canonical: String },
}

impl ToolPolicySelector {
    /// What the rule about these tools is called wherever one is named. Two rules have two ids.
    pub fn rule_id(&self) -> String {
        match self {
            Self::Class { class } => format!("class:{}", word(class)),
            Self::Service { source, origin } => format!("service:{}:{origin}", word(source)),
            Self::Tool { canonical } => format!("tool:{canonical}"),
        }
    }

    /// What the rule called `id` is about.
    pub fn of_rule(id: &str) -> Option<Self> {
        let (level, of) = id.split_once(':')?;
        Some(match level {
            "class" => Self::Class { class: meant(of)? },
            "service" => {
                let (source, origin) = of.split_once(':')?;
                Self::Service { source: meant(source)?, origin: origin.to_owned() }
            }
            "tool" => Self::Tool { canonical: of.to_owned() },
            _ => return None,
        })
    }
}

/// The word a document has for `of`.
fn word(of: &impl Serialize) -> String {
    match serde_json::to_value(of) {
        Ok(Value::String(word)) => word,
        _ => String::new(),
    }
}

fn meant<T: DeserializeOwned>(word: &str) -> Option<T> {
    serde_json::from_value(Value::String(word.to_owned())).ok()
}

/// What the user chose for them (`ToolPolicyState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolPolicyState {
    Enabled,
    Ask,
    Disabled,
}

/// One choice of the user (`ToolPolicyRecord`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RecordParts")]
#[serde(rename_all = "camelCase")]
pub struct ToolPolicyRecord {
    selector: ToolPolicySelector,
    state: ToolPolicyState,
    #[serde(skip_serializing_if = "Option::is_none")]
    binding_digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordParts {
    selector: ToolPolicySelector,
    state: ToolPolicyState,
    #[serde(default)]
    binding_digest: Option<String>,
}

impl TryFrom<RecordParts> for ToolPolicyRecord {
    type Error = ToolPolicyError;

    fn try_from(RecordParts { selector, state, binding_digest }: RecordParts) -> Result<Self, Self::Error> {
        let known = match &selector {
            ToolPolicySelector::Tool { canonical } => is_canonical(canonical),
            ToolPolicySelector::Class { .. } | ToolPolicySelector::Service { .. } => true,
        };
        let digest_holds = binding_digest.as_deref().is_none_or(is_digest);
        // Letting a service or a tool through holds for the very one the user saw, so it names it; a
        // whole class names nobody.
        let named = state != ToolPolicyState::Enabled
            || matches!(selector, ToolPolicySelector::Class { .. }) != binding_digest.is_some();
        if !(known && digest_holds && named) {
            return Err(ToolPolicyError::InvalidRecord);
        }
        Ok(Self { selector, state, binding_digest })
    }
}

impl ToolPolicyRecord {
    /// The choice of `state` for what `selector` names. `digest` is what the user saw of a service or a tool; it
    /// is only kept where the choice lets that through.
    pub fn new(
        selector: ToolPolicySelector,
        state: ToolPolicyState,
        digest: Option<String>,
    ) -> Result<Self, ToolPolicyError> {
        let binding_digest = digest.filter(|_| state == ToolPolicyState::Enabled);
        RecordParts { selector, state, binding_digest }.try_into()
    }

    pub const fn selector(&self) -> &ToolPolicySelector {
        &self.selector
    }

    pub const fn state(&self) -> ToolPolicyState {
        self.state
    }

    /// Whether what it let through has changed since: `digest` is what that is now.
    pub fn is_outdated(&self, digest: Option<&str>) -> bool {
        let is_bound = self.state == ToolPolicyState::Enabled && self.binding_digest.is_some();
        is_bound && self.binding_digest.as_deref() != digest
    }

    /// What the tools it is about go by that are `digest` now. What has changed is asked about.
    pub fn state_for(&self, digest: Option<&str>) -> ToolPolicyState {
        if self.is_outdated(digest) { ToolPolicyState::Ask } else { self.state }
    }
}

/// Where the user's rule about a tool is kept: with the project of a folder, or for every one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolRulePlace {
    /// Whose it is. An engine that works for somebody else keeps none of theirs.
    pub account: AccountPartition,
    pub directory: Option<CanonicalDirectory>,
    pub is_everywhere: bool,
}

/// What whoever keeps the rules says of one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KnownRule {
    Is(ToolPolicyRecord),
    /// There is none, which is as much the user's choice as one.
    Nothing,
    /// There may be one, which nobody lists now: its tool is not there, or the document is damaged.
    Unlisted,
}

/// The user's rules about tools, as whoever keeps them reads and writes one.
pub trait ToolRules: Send + Sync {
    /// The rule at `place` about exactly this. It fails when nobody can be asked who keeps the rules of that account.
    fn rule(&self, place: &ToolRulePlace, about: &ToolPolicySelector) -> Result<KnownRule, StorageFailure>;
    /// Writes `rule` at `place`, or takes the one about this away. The rule of an answer (`is_answer`) is written by
    /// whoever asked, and by nobody once they are gone; what stood there before is put back by whoever keeps the rules.
    fn set(
        &self,
        place: &ToolRulePlace,
        about: &ToolPolicySelector,
        rule: Option<&ToolPolicyRecord>,
        is_answer: bool,
    ) -> Result<(), MutationFailure<StorageFailure>>;
}

/// A rule about a tool as an answer writes it, and what stood in its place before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolRuleChange {
    place: ToolRulePlace,
    before: Option<ToolPolicyRecord>,
    written: ToolPolicyRecord,
    /// Its turn among all that were written: a rule does not say itself when it was.
    turn: u64,
}

impl ToolRuleChange {
    /// What writing `rule` at `place` changes. Nothing is written.
    pub fn plan(rules: &dyn ToolRules, place: ToolRulePlace, rule: ToolPolicyRecord) -> Result<Self, StorageFailure> {
        let before = match rules.rule(&place, rule.selector())? {
            KnownRule::Is(before) => Some(before),
            KnownRule::Nothing => None,
            // It was asked about, whatever stands there; so it is again if this is taken back.
            KnownRule::Unlisted => ToolPolicyRecord::new(rule.selector.clone(), ToolPolicyState::Ask, None).ok(),
        };
        Ok(Self { place, before, written: rule, turn: 0 })
    }

    /// Writes it, for the engine that asked.
    pub fn write(&self, rules: &dyn ToolRules) -> Result<(), MutationFailure<StorageFailure>> {
        rules.set(&self.place, self.written.selector(), Some(&self.written), true)
    }

    /// Puts back what stood there, unless the user made another choice since. That nobody can say of a tool that is not
    /// there: it is asked again.
    fn take_back(&self, rules: &dyn ToolRules) -> Result<(), MutationFailure<StorageFailure>> {
        match rules.rule(&self.place, self.written.selector()).map_err(MutationFailure::definite)? {
            KnownRule::Is(now) if now == self.written => {
                rules.set(&self.place, self.written.selector(), self.before.as_ref(), false)
            }
            KnownRule::Is(_) | KnownRule::Nothing => Ok(()),
            KnownRule::Unlisted => Err(MutationFailure::definite(StorageFailure::Other)),
        }
    }

    /// Whether this was written over `earlier`.
    fn covers(&self, earlier: &Self) -> bool {
        let about = |change: &Self| (change.place.clone(), change.written.selector().clone());
        self.turn > earlier.turn && about(self) == about(earlier)
    }

    /// What the answer that makes this change needs: this, as the last of all that are `unsettled`, and of those about
    /// the same tool all that it stands on.
    pub(crate) fn among<'a>(mut self, unsettled: impl Iterator<Item = &'a Needed<Self>> + Clone) -> Needed<Self> {
        let known = unsettled.clone().flat_map(|needed| needed.added.iter().chain(&needed.found));
        self.turn = known.map(|known| known.turn).max().unwrap_or_default().saturating_add(1);
        let mut earlier: Vec<_> =
            unsettled.flat_map(|needed| &needed.added).filter(|earlier| self.covers(earlier)).collect();
        earlier.sort_by_key(|earlier| Reverse(earlier.turn));
        let mut there = self.before.as_ref();
        let stood_on = earlier.into_iter().take_while(|earlier| {
            let is_there = there == Some(&earlier.written);
            there = earlier.before.as_ref();
            is_there
        });
        let found = stood_on.cloned().collect();
        let is_new = self.before.as_ref() != Some(&self.written);
        Needed { added: is_new.then_some(self).into_iter().collect(), found }
    }
}

impl Needed<ToolRuleChange> {
    /// Drops what stood there before `other`: nothing of it does any more.
    pub(crate) fn drop_covered(&mut self, other: &Self) {
        self.added.retain(|ours| !other.added.iter().chain(&other.found).any(|later| later.covers(ours)));
    }

    /// Puts back what stood there before each of them, the last one first.
    pub fn take_back(&self, rules: &dyn ToolRules) -> Result<(), MutationFailure<StorageFailure>> {
        let mut written: Vec<_> = self.added.iter().collect();
        written.sort_by_key(|change| Reverse(change.turn));
        written.into_iter().try_for_each(|change| change.take_back(rules))
    }
}

fn is_digest(text: &str) -> bool {
    let hex = text.strip_prefix("sha256:").unwrap_or_default();
    hex.len() == 64 && hex.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `text` is a tool identity in its one spelling (`parseToolIdentity`): origin, namespace and
/// name, in which the characters of the grammar are escaped and nothing else is.
fn is_canonical(text: &str) -> bool {
    let segments: Vec<&str> = text.split(':').collect();
    let [origin, namespace, name] = segments.as_slice() else { return false };
    let escaped = |segment: &str| {
        let mut parts = segment.split('%');
        let plain = |part: &str| !part.contains(['*', '?', '\\', '/']);
        parts.next().is_some_and(plain)
            && parts.all(|part| {
                plain(part) && ["25", "3A", "2A", "3F", "5C", "2F"].iter().any(|escape| part.starts_with(escape))
            })
    };
    matches!(*origin, "builtin" | "builtin-v2" | "plugin" | "mcp" | "host")
        && escaped(namespace)
        && escaped(name)
        && !name.is_empty()
}

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    partition: &'a ToolPolicyPartition,
    records: &'a [ToolPolicyRecord],
}

/// The whole document of `partition` with `records`, as `savePolicyDocument` writes it.
pub fn tool_policy_document(
    partition: &ToolPolicyPartition,
    records: &[ToolPolicyRecord],
) -> Result<Vec<u8>, ToolPolicyError> {
    let mut seen = HashSet::new();
    if !records.iter().all(|record| seen.insert(&record.selector)) {
        return Err(ToolPolicyError::DuplicateSelector);
    }
    serde_json::to_vec_pretty(&Document { version: VERSION, partition, records })
        .map_err(|_| ToolPolicyError::InvalidRecord)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Result<ToolPolicyRecord, serde_json::Error> {
        serde_json::from_value(value)
    }

    fn digest() -> String {
        format!("sha256:{}", "ab".repeat(32))
    }

    #[test]
    fn a_document_has_the_name_and_the_bytes_the_extension_gives_it() {
        // Taken from `canonicalJsonDigest` of `packages/util/src/codepuppy-hash.ts`.
        let named = ToolPolicyPartition::new("acct:1", "/Users/u/项目 \"a\"\u{7}").unwrap();
        assert_eq!(named.file_name(), "fb22b726d2bbf3556e155d43434dcdaaff8e81de6a964e9087ca80a014ab6852.json");

        let partition = ToolPolicyPartition::new("anonymous", "w").unwrap();
        let records = [
            record(json!({ "selector": { "level": "class", "class": "builtin" }, "state": "ask" })).unwrap(),
            record(json!({ "state": "enabled", "bindingDigest": digest(),
                "selector": { "level": "tool", "canonical": "mcp:notes:read%2Fall" } }))
            .unwrap(),
        ];
        let written = String::from_utf8(tool_policy_document(&partition, &records).unwrap()).unwrap();
        let expected = format!(
            r#"{{
  "version": 1,
  "partition": {{
    "account": "anonymous",
    "workspace": "w"
  }},
  "records": [
    {{
      "selector": {{
        "level": "class",
        "class": "builtin"
      }},
      "state": "ask"
    }},
    {{
      "selector": {{
        "level": "tool",
        "canonical": "mcp:notes:read%2Fall"
      }},
      "state": "enabled",
      "bindingDigest": "{}"
    }}
  ]
}}"#,
            digest()
        );
        assert_eq!(written, expected);
        assert!(tool_policy_document(&partition, &[]).unwrap().ends_with(b"\"records\": []\n}"));
    }

    #[test]
    fn a_record_the_extension_would_quarantine_the_document_for_is_never_written() {
        let class = json!({ "level": "class", "class": "plugin" });
        let service = json!({ "level": "service", "source": "mcp", "origin": "notes" });
        let tool = |canonical: &str| json!({ "level": "tool", "canonical": canonical });
        for refused in [
            json!({ "selector": class, "state": "enabled", "bindingDigest": digest() }),
            json!({ "selector": service, "state": "enabled" }),
            json!({ "selector": tool("mcp:notes:read"), "state": "enabled" }),
            json!({ "selector": service, "state": "enabled", "bindingDigest": "sha256:AB" }),
            json!({ "selector": service, "state": "allowed" }),
            json!({ "selector": { "level": "class", "class": "other" }, "state": "ask" }),
            json!({ "selector": { "level": "service", "source": "web", "origin": "x" }, "state": "ask" }),
            json!({ "selector": tool("mcp:notes"), "state": "ask" }),
            json!({ "selector": tool("mcp:notes:"), "state": "ask" }),
            json!({ "selector": tool("mcp:notes:*"), "state": "ask" }),
            json!({ "selector": tool("mcp:notes:%2a"), "state": "ask" }),
            json!({ "selector": tool("web:notes:read"), "state": "ask" }),
            json!({ "state": "ask" }),
        ] {
            assert!(record(refused.clone()).is_err(), "{refused}");
        }
        for taken in [
            json!({ "selector": class, "state": "enabled" }),
            json!({ "selector": service, "state": "enabled", "bindingDigest": digest() }),
            json!({ "selector": tool("builtin::shell"), "state": "disabled" }),
        ] {
            assert!(record(taken.clone()).is_ok(), "{taken}");
        }
    }

    #[test]
    fn two_records_about_the_same_tools_make_no_document() {
        let partition = ToolPolicyPartition::new("a", "w").unwrap();
        let of = |state: &str| {
            record(json!({ "selector": { "level": "service", "source": "mcp", "origin": "n" }, "state": state }))
        };
        let records = [of("ask").unwrap(), of("disabled").unwrap()];
        assert_eq!(tool_policy_document(&partition, &records), Err(ToolPolicyError::DuplicateSelector));
        assert!(serde_json::from_value::<ToolPolicyPartition>(json!({ "account": "", "workspace": "w" })).is_err());
        let more = json!({ "account": "a", "workspace": "w", "path": "/" });
        assert!(serde_json::from_value::<ToolPolicyPartition>(more).is_err());
    }
}
