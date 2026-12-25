//! The document in which the user's tool settings are kept, as the engine's extension reads it
//! (`packages/ext/src/policy/store.ts`, `packages/schema/src/codepuppy-tool-policy.ts`).
//!
//! There is one document per account and workspace. The extension refuses a whole document over one
//! bad record, since that one may have been a denial, so nothing is written here that it would not
//! read. It judges by the document; the desktop only writes it, because the folder it is in is closed
//! to what runs in the fence.

use std::collections::HashSet;

use codepuppy_contracts::entities::ToolOrigin;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
