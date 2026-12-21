//! Tool call display snapshots (ADR-041) and the anti-spoofing rules of #587 / #879.
//!
//! Only Code Puppy mints provenance. A tool reports what it claims; the host decides what the card
//! shows. A claimed `codepuppy-cloud` or `codepuppy-bundled` authority survives only when its
//! binding id and a non-zero evidence digest match the host's trusted binding set; otherwise the
//! card is downgraded to "not asserted" (third party) and drawn metadata-only. The provenance of a
//! call is fixed by its first snapshot and never overwritten by later reports (ADR-041 §4).

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalToolId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin};
use codepuppy_contracts::primitives::Sha256Digest;

/// Longest tool title a card shows, in characters.
pub const MAX_TOOL_TITLE_CHARS: usize = 120;
/// Longest tool summary a card shows, in characters.
pub const MAX_TOOL_SUMMARY_CHARS: usize = 400;

/// Lifecycle of one tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolCallStatus {
    Pending,
    Running,
    Completed,
    Error,
}

impl ToolCallStatus {
    /// A finished call does not go back to running.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Error)
    }
}

/// Why a card shows metadata only: no input, output, error or summary text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RedactionReason {
    /// A third-party MCP server or plugin: its content is never projected (#587).
    ThirdParty,
    /// The tool claimed a Code Puppy authority the host could not verify (#879).
    UnverifiedAuthority,
}

/// Which first-party authority a trusted binding proves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrustedAuthorityKind {
    Cloud,
    Bundled,
}

/// One binding the host verified (the cloud definition or the bundled manifest).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrustedBinding {
    pub kind: TrustedAuthorityKind,
    pub binding_id: String,
    pub evidence_digest: Sha256Digest,
}

/// The bindings the host verified. Empty by default: nothing is first-party until proven.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedBindingSet {
    bindings: BTreeSet<TrustedBinding>,
}

impl TrustedBindingSet {
    pub fn new(bindings: impl IntoIterator<Item = TrustedBinding>) -> Self {
        Self { bindings: bindings.into_iter().collect() }
    }

    /// True when exactly this binding was verified with a non-zero digest.
    pub fn verifies(&self, kind: TrustedAuthorityKind, binding_id: &str, evidence_digest: &Sha256Digest) -> bool {
        if binding_id.trim().is_empty() || is_zero(evidence_digest) {
            return false;
        }
        self.bindings.iter().any(|binding| {
            binding.kind == kind && binding.binding_id == binding_id && &binding.evidence_digest == evidence_digest
        })
    }
}

fn is_zero(digest: &Sha256Digest) -> bool {
    digest.as_bytes().iter().all(|byte| *byte == 0)
}

/// Keeps a claimed first-party authority only when the host verified its binding. Every other
/// claim, from any origin, becomes `NotAsserted` (fail closed).
pub fn verify_authority(claimed: ToolAuthority, trusted: &TrustedBindingSet) -> ToolAuthority {
    let verified = match &claimed {
        ToolAuthority::NotAsserted => return ToolAuthority::NotAsserted,
        ToolAuthority::CodepuppyCloud { binding_id, evidence_digest } => {
            trusted.verifies(TrustedAuthorityKind::Cloud, binding_id, evidence_digest)
        }
        ToolAuthority::CodepuppyBundled { binding_id, evidence_digest } => {
            trusted.verifies(TrustedAuthorityKind::Bundled, binding_id, evidence_digest)
        }
    };
    if verified { claimed } else { ToolAuthority::NotAsserted }
}

/// What the engine reported about a tool call, before the host checks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedToolCall {
    pub canonical_id: CanonicalToolId,
    pub origin: ToolOrigin,
    pub claimed_authority: ToolAuthority,
    pub location: ToolLocation,
    pub risk: RiskClassification,
    pub status: ToolCallStatus,
    pub title: String,
    pub summary: String,
}

/// The badge a card shows for where a tool comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolProvenance {
    CodepuppyCloud,
    Builtin,
    /// A first-party connector (bundled MCP server).
    Connector,
    ThirdParty,
}

/// The card of one tool call as the timeline keeps it (ADR-041 `ToolDisplaySnapshotV1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDisplaySnapshotV1 {
    pub canonical_id: CanonicalToolId,
    pub origin: ToolOrigin,
    pub authority: ToolAuthority,
    pub location: ToolLocation,
    pub risk: RiskClassification,
    pub status: ToolCallStatus,
    pub title: String,
    pub summary: String,
    pub redacted_reason: Option<RedactionReason>,
}

impl ToolDisplaySnapshotV1 {
    /// The host's card for `report`: the authority is verified, a third-party or downgraded card
    /// keeps only a sanitised bounded title and no summary.
    pub fn from_report(report: ReportedToolCall, trusted: &TrustedBindingSet) -> Self {
        let claimed_first_party = !matches!(report.claimed_authority, ToolAuthority::NotAsserted);
        let authority = verify_authority(report.claimed_authority, trusted);
        let downgraded = claimed_first_party && matches!(authority, ToolAuthority::NotAsserted);
        let third_party = matches!(report.origin, ToolOrigin::Mcp | ToolOrigin::Plugin)
            && matches!(authority, ToolAuthority::NotAsserted);
        let redacted_reason = if downgraded {
            Some(RedactionReason::UnverifiedAuthority)
        } else if third_party {
            Some(RedactionReason::ThirdParty)
        } else {
            None
        };
        let title = sanitize(&report.title, MAX_TOOL_TITLE_CHARS);
        let title = if title.is_empty() { sanitize(report.canonical_id.as_str(), MAX_TOOL_TITLE_CHARS) } else { title };
        let summary =
            if redacted_reason.is_some() { String::new() } else { sanitize(&report.summary, MAX_TOOL_SUMMARY_CHARS) };
        Self {
            canonical_id: report.canonical_id,
            origin: report.origin,
            authority,
            location: report.location,
            risk: report.risk,
            status: report.status,
            title,
            summary,
            redacted_reason,
        }
    }

    /// The badge for this card's verified authority and origin.
    pub const fn provenance(&self) -> ToolProvenance {
        match (&self.authority, self.origin) {
            (ToolAuthority::CodepuppyCloud { .. }, _) => ToolProvenance::CodepuppyCloud,
            (ToolAuthority::CodepuppyBundled { .. }, ToolOrigin::Mcp) => ToolProvenance::Connector,
            (ToolAuthority::CodepuppyBundled { .. }, _) => ToolProvenance::Builtin,
            (ToolAuthority::NotAsserted, ToolOrigin::Mcp | ToolOrigin::Plugin) => ToolProvenance::ThirdParty,
            (ToolAuthority::NotAsserted, ToolOrigin::Builtin | ToolOrigin::BuiltinV2 | ToolOrigin::Host) => {
                ToolProvenance::Builtin
            }
        }
    }

    pub const fn is_metadata_only(&self) -> bool {
        self.redacted_reason.is_some()
    }

    /// A later report of the same call. Identity, origin, authority and location stay as first
    /// written (only Code Puppy mints provenance, once); status, risk and text follow the report
    /// under the same redaction. A finished call never returns to running.
    pub fn merge_update(&mut self, later: Self) {
        if self.status.is_terminal() && !later.status.is_terminal() {
            return;
        }
        self.status = later.status;
        self.risk = later.risk;
        if !later.title.is_empty() {
            self.title = later.title;
        }
        self.summary = if self.is_metadata_only() { String::new() } else { later.summary };
    }
}

/// Invisible formatting characters a name could use to reorder or hide what a card shows.
const fn is_invisible_format(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// Removes control and invisible formatting characters, collapses whitespace runs to one space
/// and bounds the result to `max_chars` characters (a cut ends in `…`).
pub fn sanitize(text: &str, max_chars: usize) -> String {
    let visible: String = text.chars().filter(|ch| !is_invisible_format(*ch)).collect();
    let words: Vec<&str> =
        visible.split(|ch: char| ch.is_whitespace() || ch.is_control()).filter(|word| !word.is_empty()).collect();
    let joined = words.join(" ");
    if joined.chars().count() <= max_chars {
        return joined;
    }
    let mut out: String = joined.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
