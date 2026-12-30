//! Tool call display snapshots (ADR-041) and the anti-spoofing rules of #587 / #879.
//!
//! Only Code Puppy mints provenance. A tool reports what it claims; the host decides what the card
//! shows. A claimed `codepuppy-cloud` or `codepuppy-bundled` authority survives only when a trusted
//! manifest entry grants that badge to this very tool — the same origin and canonical tool id — with
//! the same binding id and non-zero evidence digest, or when it is one of the application's
//! [`OwnTools`]. A tool that copies another tool's binding, or claims from another origin, is
//! downgraded to "not asserted" (third party) and drawn metadata-only. The provenance of a call is
//! fixed by its first snapshot and never overwritten by later reports (ADR-041 §4).
//!
//! Card text never shows a credential (E3): private keys, bearer and basic credentials, the keys and
//! tokens providers mark (`sk-`, `ghp_`, `AKIA`, …), signed web tokens, the values of secret-named
//! members (`token=`, `password:`, `"api_key": …`) and URL userinfo are replaced by [`REDACTED`]
//! before anything is bounded, in titles, summaries, errors and in what a tool gave.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{
    CanonicalToolId, ConnectorCallRef, RiskClassification, SessionId, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{Excerpt, FailureCause, InstallCall, StepResult};
use serde::Deserialize;

use crate::made_picture::MadePicture;
use crate::timeline::{FileReading, Span};

/// Longest tool title a card shows, in characters.
pub const MAX_TOOL_TITLE_CHARS: usize = 120;
/// Longest tool summary a card shows, in characters.
pub const MAX_TOOL_SUMMARY_CHARS: usize = 400;
/// The most a picture is described with (`ImageGenerationInputV1`), in characters.
pub const MAX_PICTURE_PROMPT_CHARS: usize = 4_000;

/// Lifecycle of one tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolCallStatus {
    Pending,
    Running,
    Completed,
    Error,
    /// The engine ended while it ran. What it started may have gone on without it, so nobody knows what became of it.
    Unknown,
    /// The engine ended while the user was still asked whether it may run, so it never did.
    NotRun,
}

impl ToolCallStatus {
    /// A finished call does not go back to running.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Error | Self::Unknown | Self::NotRun)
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

/// A binding the host verified (the cloud definition or the bundled manifest), before it is tied
/// to the tools its manifest lists. On its own it grants no tool a badge; see
/// [`TrustedBinding::for_tools`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrustedBinding {
    pub kind: TrustedAuthorityKind,
    pub binding_id: String,
    pub evidence_digest: Sha256Digest,
}

impl TrustedBinding {
    /// The manifest entry that grants this binding's badge to exactly `allowed_tools` registered
    /// from `expected_origin`.
    pub fn for_tools(
        self,
        expected_origin: ToolOrigin,
        allowed_tools: impl IntoIterator<Item = CanonicalToolId>,
    ) -> TrustedToolBinding {
        TrustedToolBinding {
            expected_origin,
            allowed_tools: allowed_tools.into_iter().collect(),
            kind: self.kind,
            binding_id: self.binding_id,
            evidence_digest: self.evidence_digest,
        }
    }
}

/// One trusted manifest entry: which first-party badge a verified binding proves, and the exact
/// tools of one origin it proves it for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedToolBinding {
    pub expected_origin: ToolOrigin,
    pub allowed_tools: BTreeSet<CanonicalToolId>,
    pub kind: TrustedAuthorityKind,
    pub binding_id: String,
    pub evidence_digest: Sha256Digest,
}

impl TrustedToolBinding {
    fn grants(
        &self,
        origin: ToolOrigin,
        tool: &CanonicalToolId,
        kind: TrustedAuthorityKind,
        binding_id: &str,
        evidence_digest: &Sha256Digest,
    ) -> bool {
        self.expected_origin == origin
            && self.allowed_tools.contains(tool)
            && self.kind == kind
            && self.binding_id == binding_id
            && &self.evidence_digest == evidence_digest
    }
}

/// How the extension names the cloud as the owner of its tools, and the bindings of the tools it vouches for
/// (`packages/ext/src/policy/identity.ts`, `bundled-plugin.ts`). That of a connector has its name behind it.
const CLOUD_OWNER: &str = "codepuppy-cloud";
const CLOUD_BINDING: &str = "native:codepuppy-cloud";
const EXTENSION_BINDING: &str = "plugin:codepuppy-ext";
const CONNECTOR_BINDING: &str = "mcp:";

/// The tools that come with the application, by the names it lists them under. Which files stood behind a call is
/// not asked: its evidence names those of the version that ran it, and the extension held them against its own list
/// when it registered the tool. No later version can, and what a call was shown as stays (ADR-041 §4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnTools {
    pub of_the_cloud: BTreeSet<String>,
    pub of_the_extension: BTreeSet<String>,
    pub of_connectors: BTreeSet<String>,
}

impl OwnTools {
    /// Whether `tool` is one of them and `binding_id` is what the extension vouches for such a one with.
    fn have(&self, origin: ToolOrigin, tool: &CanonicalToolId, kind: TrustedAuthorityKind, binding_id: &str) -> bool {
        let mut parts = tool.as_str().splitn(3, ':').skip(1);
        let (Some(owner), Some(name)) = (parts.next(), parts.next()) else { return false };
        match (origin, kind) {
            (ToolOrigin::Plugin, TrustedAuthorityKind::Cloud) => {
                owner == CLOUD_OWNER && binding_id == CLOUD_BINDING && self.of_the_cloud.contains(name)
            }
            // Its owner is the place the extension lay at, wherever that was.
            (ToolOrigin::Plugin, TrustedAuthorityKind::Bundled) => {
                owner != CLOUD_OWNER && binding_id == EXTENSION_BINDING && self.of_the_extension.contains(name)
            }
            (ToolOrigin::Mcp, TrustedAuthorityKind::Bundled) => {
                binding_id.strip_prefix(CONNECTOR_BINDING) == Some(owner) && self.of_connectors.contains(name)
            }
            _ => false,
        }
    }
}

/// A bare binding names no tools, so it grants no badge and adds no entry.
impl From<TrustedBinding> for Option<TrustedToolBinding> {
    fn from(_: TrustedBinding) -> Self {
        None
    }
}

/// The trusted manifest entries. Empty by default: nothing is first-party until proven.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedToolBindings {
    entries: Vec<TrustedToolBinding>,
    own: OwnTools,
}

/// The trusted manifest entries, under the name the host and the session commands use.
pub type TrustedBindingSet = TrustedToolBindings;

impl TrustedToolBindings {
    /// The trusted manifest entries. A bare [`TrustedBinding`] names no tools and therefore adds
    /// nothing; [`TrustedBinding::for_tools`] ties it to the tools its manifest lists.
    pub fn new<E: Into<Option<TrustedToolBinding>>>(entries: impl IntoIterator<Item = E>) -> Self {
        Self { entries: entries.into_iter().filter_map(Into::into).collect(), own: OwnTools::default() }
    }

    /// Trusts the tools that come with the application, and nothing else.
    pub const fn of(own: OwnTools) -> Self {
        Self { entries: Vec::new(), own }
    }

    pub fn entries(&self) -> &[TrustedToolBinding] {
        &self.entries
    }

    /// True when `tool` of `origin` comes with the application under this binding id, or an entry grants
    /// `kind` to it with exactly this one; in both cases with a non-zero evidence digest.
    pub fn verifies(
        &self,
        origin: ToolOrigin,
        tool: &CanonicalToolId,
        kind: TrustedAuthorityKind,
        binding_id: &str,
        evidence_digest: &Sha256Digest,
    ) -> bool {
        if binding_id.trim().is_empty() || is_zero(evidence_digest) {
            return false;
        }
        self.own.have(origin, tool, kind, binding_id)
            || self.entries.iter().any(|entry| entry.grants(origin, tool, kind, binding_id, evidence_digest))
    }
}

fn is_zero(digest: &Sha256Digest) -> bool {
    digest.as_bytes().iter().all(|byte| *byte == 0)
}

/// Keeps a claimed first-party authority only when a trusted entry grants it to `tool` of
/// `origin`. Every other claim becomes `NotAsserted` (fail closed).
pub fn verify_authority(
    origin: ToolOrigin,
    tool: &CanonicalToolId,
    claimed: ToolAuthority,
    trusted: &TrustedToolBindings,
) -> ToolAuthority {
    let verified = match &claimed {
        ToolAuthority::NotAsserted => return ToolAuthority::NotAsserted,
        ToolAuthority::CodepuppyCloud { binding_id, evidence_digest } => {
            trusted.verifies(origin, tool, TrustedAuthorityKind::Cloud, binding_id, evidence_digest)
        }
        ToolAuthority::CodepuppyBundled { binding_id, evidence_digest } => {
            trusted.verifies(origin, tool, TrustedAuthorityKind::Bundled, binding_id, evidence_digest)
        }
    };
    if verified { claimed } else { ToolAuthority::NotAsserted }
}

/// Which model a subagent worked on, and the one that was asked for and not used (`codepuppyWorkModel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkModel {
    pub model: EngineModelRef,
    pub instead_of: Option<EngineModelRef>,
}

/// Subagent-specific facts recorded on an own `subagent`/`task` call (`codepuppyWorkModel`, `sessionID`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubagentFacts {
    pub work_model: Option<WorkModel>,
    pub child_session: Option<SessionId>,
}

/// What a tool does with a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPhase {
    Preparing,
    Decoding,
    Transcribing,
    Diarizing,
    Frames,
    Exporting,
    Uploading,
    Understanding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoUnit {
    Bytes,
    Millis,
    Items,
}

/// How far a tool is that works on a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoProgress {
    pub phase: VideoPhase,
    pub done: u64,
    /// Never less than `done`.
    pub total: Option<u64>,
    pub unit: VideoUnit,
}

/// What else is known of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallFacts {
    pub time: Span,
    /// What it is for, in the words of the model.
    pub purpose: Option<Box<str>>,
    /// Why it did not work, in the words of the tool, as [`crate::tool_result::error`] has them.
    pub error: Option<Box<Excerpt<str>>>,
    /// Why, as far as that is known.
    pub cause: Option<Box<FailureCause>>,
    /// What it gave, as [`crate::tool_result`] makes it for the tools whose steps show it.
    pub result: Option<Box<StepResult>>,
    /// The files it made or wrote as a whole, where its record says so.
    pub made: Option<Box<Vec<String>>>,
    /// The file it was to change or write, as it was told its path: the text of the card may say that another way.
    pub file: Option<Box<String>>,
    /// What a call says that looks for an extension or installs one.
    pub install: Option<Box<InstallCall>>,
    /// Subagent facts (`work_model`, `child_session`), boxed so ordinary tool calls stay compact.
    pub subagent: Option<Box<SubagentFacts>>,
    /// The calls of connectors in it. They say who was called and nothing of what was said, so a card that hides that
    /// has them too.
    pub connector_calls: Option<Box<Vec<ConnectorCallRef>>>,
    /// The connectors a call in it failed of, by what the engine or its script calls them. A card that hides what was said
    /// has them too.
    pub failed_connectors: Option<Box<Vec<String>>>,
    /// The files of messages it was to read. They hold also for a tool nobody vouches for: nothing of them is shown,
    /// and a file is only looked up among them.
    pub readings: Option<Box<Vec<FileReading>>>,
    /// The picture the cloud was asked for.
    pub picture: Option<Box<MadePicture>>,
    /// How far it is with a video while it goes on.
    pub video: Option<Box<VideoProgress>>,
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
    /// What the call is about.
    pub summary: String,
    pub facts: CallFacts,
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

impl ToolProvenance {
    const fn of(authority: &ToolAuthority, origin: ToolOrigin) -> Self {
        match (authority, origin) {
            (ToolAuthority::CodepuppyCloud { .. }, _) => Self::CodepuppyCloud,
            (ToolAuthority::CodepuppyBundled { .. }, ToolOrigin::Mcp) => Self::Connector,
            (ToolAuthority::CodepuppyBundled { .. }, _) => Self::Builtin,
            (ToolAuthority::NotAsserted, ToolOrigin::Mcp | ToolOrigin::Plugin) => Self::ThirdParty,
            (ToolAuthority::NotAsserted, ToolOrigin::Builtin | ToolOrigin::BuiltinV2 | ToolOrigin::Host) => {
                Self::Builtin
            }
        }
    }

    /// Whose `tool` of `origin` is by the authority a request for it states. The gate asks before the call has a card,
    /// and what it states there is what the card gets: it is verified alike.
    pub fn stated(
        origin: ToolOrigin,
        tool: &CanonicalToolId,
        stated: &serde_json::Value,
        trusted: &TrustedToolBindings,
    ) -> Self {
        let claimed = ToolAuthority::deserialize(stated).unwrap_or(ToolAuthority::NotAsserted);
        Self::of(&verify_authority(origin, tool, claimed, trusted), origin)
    }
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
    pub facts: CallFacts,
    pub redacted_reason: Option<RedactionReason>,
}

impl ToolDisplaySnapshotV1 {
    /// The host's card for `report`: the authority is verified for this tool, a third-party or
    /// downgraded card keeps only a sanitised bounded title and when the call was, and no text keeps a
    /// credential.
    pub fn from_report(report: ReportedToolCall, trusted: &TrustedToolBindings) -> Self {
        let claimed_first_party = !matches!(report.claimed_authority, ToolAuthority::NotAsserted);
        let authority = verify_authority(report.origin, &report.canonical_id, report.claimed_authority, trusted);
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
        let title = card_text(&report.title, MAX_TOOL_TITLE_CHARS);
        let title =
            if title.is_empty() { card_text(report.canonical_id.as_str(), MAX_TOOL_TITLE_CHARS) } else { title };
        let said = |text: &str| match redacted_reason {
            Some(_) => String::new(),
            None => card_text(text, MAX_TOOL_SUMMARY_CHARS),
        };
        let told = |text: Box<str>| Some(said(&text).into_boxed_str()).filter(|text| !text.is_empty());
        let CallFacts {
            time,
            purpose,
            error,
            cause,
            result,
            made,
            file,
            install,
            subagent,
            connector_calls,
            failed_connectors,
            readings,
            picture,
            video,
        } = report.facts;
        let is_shown = redacted_reason.is_none();
        let is_of_the_cloud = matches!(authority, ToolAuthority::CodepuppyCloud { .. });
        let picture = picture.filter(|_| is_of_the_cloud).map(|picture| {
            Box::new(MadePicture { prompt: card_text(&picture.prompt, MAX_PICTURE_PROMPT_CHARS), ..*picture })
        });
        let facts = CallFacts {
            time,
            purpose: purpose.and_then(told),
            error: error.filter(|error| is_shown && !error.is_empty()),
            // That nobody allowed it is no word of the tool.
            cause: cause.filter(|cause| is_shown || **cause == FailureCause::NotAnswered),
            result: result.filter(|_| is_shown),
            made: made.filter(|_| is_shown),
            file: file.filter(|_| is_shown),
            install: install.filter(|_| is_shown).map(|install| {
                let name = card_text(&install.name, MAX_TOOL_TITLE_CHARS);
                Box::new(InstallCall { name, ..*install })
            }),
            subagent: subagent.filter(|_| is_shown),
            connector_calls,
            failed_connectors,
            readings,
            picture,
            video: video.filter(|_| is_shown),
        };
        let summary = said(&report.summary);
        Self {
            canonical_id: report.canonical_id,
            origin: report.origin,
            authority,
            location: report.location,
            risk: report.risk,
            status: report.status,
            title,
            summary,
            facts,
            redacted_reason,
        }
    }

    /// The badge for this card's verified authority and origin.
    pub const fn provenance(&self) -> ToolProvenance {
        ToolProvenance::of(&self.authority, self.origin)
    }

    pub const fn is_metadata_only(&self) -> bool {
        self.redacted_reason.is_some()
    }

    /// The engine ended while the user was still asked about the call.
    pub(crate) fn ends_unanswered(&mut self) {
        if !self.status.is_terminal() && self.asks_first() {
            self.status = ToolCallStatus::NotRun;
        }
    }

    /// Whether it does nothing before the user allowed it. A script asks for each thing it comes to, and what makes a
    /// picture or a video asks once more before that takes the place of a file. When a tool of a plugin asks nobody
    /// knows.
    fn asks_first(&self) -> bool {
        let name = self.canonical_id.as_str().rsplit(':').next();
        match self.origin {
            ToolOrigin::Builtin | ToolOrigin::BuiltinV2 => {
                !matches!(name, Some("execute" | "generate_image" | "generate_video"))
            }
            ToolOrigin::Mcp => true,
            ToolOrigin::Plugin | ToolOrigin::Host => false,
        }
    }

    /// Whether it was carried out as the user allowed it. One that may go on although something it asked for was refused
    /// does not say so.
    pub(crate) fn has_run_as_allowed(&self) -> bool {
        self.status == ToolCallStatus::Completed && self.asks_first()
    }

    /// A later report of the same call. Identity, origin, authority and location stay as first
    /// written (only Code Puppy mints provenance, once); status, risk and text follow the report
    /// under the same redaction. One that vouches for nothing has no text of its own and takes back
    /// none. A finished call never returns to running, and one that never ran is not unknown to the host because it is
    /// to the next engine.
    pub fn merge_update(&mut self, mut later: Self) {
        if self.status.is_terminal() && !later.status.is_terminal() {
            return;
        }
        if (self.status, later.status) != (ToolCallStatus::NotRun, ToolCallStatus::Unknown) {
            self.status = later.status;
        }
        self.risk = later.risk;
        let time = self.facts.time.then(later.facts.time);
        let readings = later.facts.readings.take();
        if later.is_metadata_only() && !self.is_metadata_only() {
            (self.facts.time, self.facts.cause, self.facts.readings) = (time, later.facts.cause, readings);
            return;
        }
        if !later.title.is_empty() {
            self.title = later.title;
        }
        let connector_calls = later.facts.connector_calls.take().or(self.facts.connector_calls.take());
        let failed_connectors = later.facts.failed_connectors.take().or(self.facts.failed_connectors.take());
        let (summary, facts) = match self.is_metadata_only() {
            true => (String::new(), CallFacts { cause: later.facts.cause, ..CallFacts::default() }),
            false => {
                let prev = self.facts.subagent.take();
                let subagent = match (prev, later.facts.subagent) {
                    (Some(prev), Some(next)) => Some(Box::new(SubagentFacts {
                        work_model: next.work_model.or(prev.work_model),
                        child_session: next.child_session.or(prev.child_session),
                    })),
                    (prev, next) => next.or(prev),
                };
                let result = later.facts.result.or(self.facts.result.take());
                let made = later.facts.made.or(self.facts.made.take());
                let file = later.facts.file.or(self.facts.file.take());
                (later.summary, CallFacts { subagent, result, made, file, ..later.facts })
            }
        };
        let facts = CallFacts { time, connector_calls, failed_connectors, readings, ..facts };
        (self.summary, self.facts) = (summary, facts);
    }
}

/// Invisible formatting characters a name could use to reorder or hide what a card shows.
pub(crate) const fn is_invisible_format(ch: char) -> bool {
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

/// Card text: invisible characters removed and whitespace collapsed first (so they cannot split a
/// credential past the scrubber), then credentials redacted, then bounded (so a cut cannot leave
/// a credential too short to recognise).
fn card_text(text: &str, max_chars: usize) -> String {
    sanitize(&scrub_secrets(&sanitize(text, usize::MAX)), max_chars)
}

/// Replacement for a redacted credential.
pub const REDACTED: &str = "[REDACTED]";

/// Shortest `Basic` credential treated as one.
const MIN_BASIC_CREDENTIAL: usize = 8;

const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// Whether a member name says that it holds a secret: `api_key`, `x-api-key`, `accessToken`, `DB_PASSWORD_PROD`.
fn secret_member(word: &str) -> bool {
    const SECRETS: [&str; 9] =
        ["token", "secret", "password", "passwd", "credential", "authorization", "apikey", "accesskey", "privatekey"];
    let name: String = word.chars().filter(|ch| !matches!(ch, '_' | '-')).map(|ch| ch.to_ascii_lowercase()).collect();
    SECRETS.iter().any(|secret| name.contains(secret)) || name == "pwd" || word.to_ascii_lowercase().ends_with("_pwd")
}

/// Whether `value` is none although its name says so: how many tokens something took, or that there is none.
fn is_no_secret(word: &str, value: &str) -> bool {
    let is_count = value.bytes().all(|byte| byte.is_ascii_digit());
    let counts = word.to_ascii_lowercase().contains("tokens");
    matches!(value, "null" | "true" | "false") || (counts && is_count)
}

/// Index after a value starting at `start`: a quoted value runs to its closing quote, an unquoted
/// one to the next separator (an `authorization` value keeps its scheme word with it). No value
/// goes on in the next line.
fn value_end(bytes: &[u8], start: usize, multi_word: bool) -> usize {
    let Some(&first) = bytes.get(start) else { return start };
    if first == b'"' || first == b'\'' {
        let mut index = start + 1;
        while let Some(&byte) = bytes.get(index) {
            match byte {
                b'\n' => return index,
                b'\\' if bytes.get(index + 1).is_some_and(|next| *next != b'\n') => index += 2,
                _ if byte == first => return index + 1,
                _ => index += 1,
            }
        }
        return bytes.len();
    }
    let stop = |byte: u8| matches!(byte, b'&' | b',' | b';' | b'}' | b')' | b']' | b'"' | b'\'' | b'\n' | b'\r');
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        if stop(byte) || (!multi_word && byte.is_ascii_whitespace()) {
            break;
        }
        index += 1;
    }
    index.min(bytes.len())
}

/// `key=value`, `key: value` and JSON members whose name holds a secret.
fn scrub_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let starts_word = is_word_byte(bytes[index]) && (index == 0 || !is_word_byte(bytes[index - 1]));
        if !starts_word {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < bytes.len() && is_word_byte(bytes[end]) {
            end += 1;
        }
        let word = &input[index..end];
        if !secret_member(word) {
            index = end;
            continue;
        }
        let mut cursor = end;
        if matches!(bytes.get(cursor), Some(b'"' | b'\'')) {
            cursor += 1;
        }
        while matches!(bytes.get(cursor), Some(b' ' | b'\t')) {
            cursor += 1;
        }
        if !matches!(bytes.get(cursor), Some(b'=' | b':')) {
            index = end;
            continue;
        }
        cursor += 1;
        while matches!(bytes.get(cursor), Some(b' ' | b'\t')) {
            cursor += 1;
        }
        if input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let multi_word = word.to_ascii_lowercase().ends_with("authorization");
        let stop = value_end(bytes, cursor, multi_word);
        if stop == cursor || is_no_secret(word, &input[cursor..stop]) {
            index = end;
            continue;
        }
        let quote = bytes.get(cursor).copied().filter(|byte| *byte == b'"' || *byte == b'\'');
        out.push_str(&input[copied..cursor]);
        match quote {
            Some(quote) => {
                out.push(char::from(quote));
                out.push_str(REDACTED);
                out.push(char::from(quote));
            }
            None => out.push_str(REDACTED),
        }
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// Whether the word after `Basic` looks like an encoded credential rather than an ordinary word
/// ("basic setup"): long enough, in the base64 alphabet, and not plain lower-case prose.
fn basic_credential(token: &str) -> bool {
    let base64 =
        token.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'-' | b'_'));
    let upper = token.bytes().filter(u8::is_ascii_uppercase).count();
    let marked = token.bytes().any(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'/' | b'='));
    token.len() >= MIN_BASIC_CREDENTIAL && base64 && (marked || upper >= 2)
}

/// `Bearer <credential>` and `Basic <credential>` anywhere: the credential is redacted, the scheme
/// kept.
fn scrub_auth_schemes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        let scheme = [b"bearer".as_slice(), b"basic".as_slice()].into_iter().find(|scheme| {
            boundary && bytes.get(index..index + scheme.len()).is_some_and(|word| word.eq_ignore_ascii_case(scheme))
        });
        let Some(scheme) = scheme else {
            index += 1;
            continue;
        };
        let mut cursor = index + scheme.len();
        let gap_start = cursor;
        while matches!(bytes.get(cursor), Some(b' ' | b'\t')) {
            cursor += 1;
        }
        if cursor == gap_start || input[cursor..].starts_with(REDACTED) {
            index = cursor.max(index + 1);
            continue;
        }
        let mut stop = cursor;
        while let Some(&byte) = bytes.get(stop) {
            if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b',' | b';' | b'}' | b')' | b']') {
                break;
            }
            stop += 1;
        }
        let credential = &input[cursor..stop];
        let basic = scheme.len() == 5;
        if stop == cursor || (basic && !basic_credential(credential)) {
            index = stop.max(index + 1);
            continue;
        }
        out.push_str(&input[copied..cursor]);
        out.push_str(REDACTED);
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// How the keys and tokens of providers begin, and how long what follows is at least.
const MARKED: [(&str, usize); 16] = [
    ("sk-", 6),
    ("sk_", 6),
    ("rk-", 16),
    ("rk_", 16),
    ("pk-", 16),
    ("ghp_", 16),
    ("gho_", 16),
    ("ghu_", 16),
    ("ghs_", 16),
    ("ghr_", 16),
    ("github_pat_", 22),
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxa-", 10),
    ("xoxs-", 10),
    ("AKIA", 16),
];

/// Keys and tokens a provider marks, and signed web tokens (`eyJ….….…`), anywhere. The mark stays.
fn scrub_marked(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        if !is_word_byte(bytes[index]) {
            index += 1;
            continue;
        }
        let run = |from: usize| bytes[from..].iter().take_while(|byte| is_word_byte(**byte)).count();
        let mut stop = index + run(index);
        let word = &input[index..stop];
        let marked = MARKED.iter().find(|(mark, least)| word.len() >= mark.len() + least && word.starts_with(mark));
        let kept = match marked {
            Some((mark, _)) => Some(mark.len()),
            None if word.starts_with("eyJ") && bytes.get(stop) == Some(&b'.') => {
                let payload = stop + 1 + run(stop + 1);
                let is_signed = payload > stop + 4 && bytes.get(payload) == Some(&b'.') && run(payload + 1) >= 4;
                is_signed.then(|| {
                    stop = payload + 1 + run(payload + 1);
                    3
                })
            }
            None => None,
        };
        if let Some(kept) = kept {
            out.push_str(&input[copied..index + kept]);
            out.push_str(REDACTED);
            copied = stop;
        }
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// Private keys as they stand in files. One without an end hides everything after it.
fn scrub_private_keys(input: &str) -> String {
    const BEGINS: &str = "-----BEGIN ";
    const ENDS: &str = "PRIVATE KEY-----";
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(begins) = rest.find(BEGINS) {
        let (before, key) = rest.split_at(begins);
        let line = key.lines().next().unwrap_or(key);
        let Some(named) = line.find(ENDS) else {
            out.push_str(&rest[..begins + BEGINS.len()]);
            rest = &key[BEGINS.len()..];
            continue;
        };
        out.push_str(before);
        out.push_str(REDACTED);
        let body = &key[named + ENDS.len()..];
        rest = body.find(ENDS).map_or("", |end| &body[end + ENDS.len()..]);
    }
    out.push_str(rest);
    out
}

/// The userinfo of every `scheme://userinfo@host` (the authority ends at `/ ? #` or whitespace;
/// userinfo runs to its last `@`).
fn scrub_userinfo(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(found) = rest.find("://") {
        let start = found + 3;
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let authority_end =
            after.find(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '?' | '#')).unwrap_or(after.len());
        let authority = &after[..authority_end];
        match authority.rfind('@') {
            Some(at) if at > 0 && !authority[..at].starts_with(REDACTED) => {
                out.push_str(REDACTED);
                rest = &after[at..];
            }
            _ => rest = after,
        }
    }
    out.push_str(rest);
    out
}

/// Redacts credentials from card text. Idempotent; the rest of the text is kept.
pub fn scrub_secrets(input: &str) -> String {
    scrub_marked(&scrub_auth_schemes(&scrub_key_values(&scrub_userinfo(&scrub_private_keys(input)))))
}
