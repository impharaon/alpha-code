//! The capability rules document and the single policy evaluator (AC-09).
//!
//! Precedence, strongest first:
//!
//! 1. **Governance** ([`GovernanceMaterialized`]): an unreadable managed layer, the kill switch or
//!    a managed deny ceiling refuses — nothing below, not even [`TierMode::AutoApprove`] or a user
//!    `Allow`, opens it.
//! 2. **Deny ceiling**: a quarantined rule layer, or a `Deny` rule matching at any selector level
//!    in any layer, refuses.
//! 3. **Read-only tier**: anything above low risk is refused.
//! 4. **Allow / Ask rules**, layer by layer (session, then project, then user-global): the first
//!    layer with a matching rule decides with its most specific rule (a tie between `Allow` and
//!    `Ask` asks). A tool- or service-level `Allow` holds only while the subject's binding
//!    evidence equals the one it was saved with; otherwise it asks again.
//! 5. **Tier default**: low risk runs; above it, `RequestApproval` asks and `AutoApprove` runs.
//!
//! An unattended run never produces an interactive ask: a remaining ask follows the unattended
//! connector policy (registered standard runs, MCP connectors, below high risk) or is refused with
//! a structured [`UnattendedDenial`] (#1699).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use codepuppy_contracts::entities::{
    AccountId, CanonicalDirectory, CanonicalToolId, ProjectId, RiskClassification, ToolOrigin,
};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

use crate::egress_cua::normalize_egress_host;
use crate::fingerprint::{ApprovalAction, ApprovalFacts, classify_risk};

/// The only supported capability rules document version.
pub const CAPABILITY_RULES_VERSION: u32 = 1;

/// The three rule effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleEffect {
    Allow,
    Ask,
    Deny,
}

/// What a rule applies to, from broadest to most specific.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "level", content = "target", rename_all = "kebab-case")]
pub enum PolicySelector {
    Global,
    Origin(ToolOrigin),
    /// The service a tool belongs to (an MCP server name).
    Namespace(String),
    Tool(CanonicalToolId),
    /// A directory and everything below it.
    DirectoryScope(CanonicalDirectory),
    /// An outbound host; `port: None` covers every port.
    EgressHost {
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
    },
    /// One engine permission action for the resources a saved grant covers — the only selector
    /// the capability rules document holds.
    Capability(CapabilityGrant),
}

/// Whether a match is being tested to refuse or to grant. A refusal matches when any target
/// of the call is covered (or cannot be placed); a grant only when every target is covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchPurpose {
    Refuse,
    Grant,
}

impl PolicySelector {
    /// Larger is more specific.
    pub const fn specificity(&self) -> u8 {
        match self {
            Self::Global => 0,
            Self::Origin(_) => 1,
            Self::Namespace(_) => 2,
            Self::Tool(_) | Self::DirectoryScope(_) | Self::EgressHost { .. } | Self::Capability(_) => 3,
        }
    }

    /// Whether an `Allow` at this level is bound to the subject's binding evidence.
    const fn binding_bound(&self) -> bool {
        matches!(self, Self::Tool(_) | Self::Namespace(_))
    }

    pub fn matches(&self, facts: &ApprovalFacts, purpose: MatchPurpose) -> bool {
        match self {
            Self::Global => true,
            Self::Origin(origin) => facts.origin == *origin,
            Self::Namespace(namespace) => facts.namespace.as_deref() == Some(namespace.as_str()),
            Self::Tool(tool) => facts.canonical_tool_id == *tool,
            Self::DirectoryScope(dir) => {
                let targets = directory_targets(facts);
                let covered = |target: &Option<String>| {
                    target
                        .as_deref()
                        .is_some_and(|path| crate::directory_fence::directory_path_covers(dir.as_str(), path))
                };
                match purpose {
                    MatchPurpose::Grant => !targets.is_empty() && targets.iter().all(covered),
                    // A target that cannot be placed cannot be shown to lie outside the scope.
                    MatchPurpose::Refuse => targets.iter().any(|target| target.is_none() || covered(target)),
                }
            }
            Self::EgressHost { host, port } => {
                let destination = match &facts.action {
                    ApprovalAction::Outbound { destination, .. } | ApprovalAction::NetworkTunnel { destination } => {
                        destination
                    }
                    _ => return false,
                };
                normalize_egress_host(host).is_ok_and(|normal| normal == destination.host())
                    && port.is_none_or(|port| port == destination.port())
            }
            Self::Capability(grant) => {
                let Some(resources) = requested_resources(facts, &grant.action) else {
                    return false;
                };
                let covered = |resource: &Option<String>| resource.as_deref().is_some_and(|text| grant.covers(text));
                let granted = |resource: &Option<String>| {
                    // A `*` would reach across an operator into the command behind it.
                    let whole =
                        |line: &str| grant.action != SHELL_ACTION || line == grant.resource || names_one_command(line);
                    covered(resource) && resource.as_deref().is_some_and(whole)
                };
                match purpose {
                    // A single wildcard pattern does not speak for a line of several commands, which come one by one;
                    // exact per-command grants are combined across the layer in `layer_verdict`.
                    MatchPurpose::Grant if grant.action == SHELL_ACTION && resources.len() > 1 => false,
                    MatchPurpose::Grant => resources.iter().all(granted),
                    MatchPurpose::Refuse => resources.iter().any(|resource| resource.is_none() || covered(resource)),
                }
            }
        }
    }
}

/// The absolute directory targets of a call: its write targets, and for file reads and writes
/// each resource placed against the workspace. `None` is a resource that cannot be placed.
fn directory_targets(facts: &ApprovalFacts) -> Vec<Option<String>> {
    let mut targets: Vec<Option<String>> =
        facts.target_identity.iter().flatten().map(|target| Some(target.canonical_dir.as_str().to_owned())).collect();
    if matches!(facts.action, ApprovalAction::Read | ApprovalAction::Write) {
        targets.extend(placed_resources(facts));
    }
    targets
}

/// Each resource of a call placed against the workspace as an absolute path; `None` is a
/// resource that cannot be placed (`~`, `..`, or relative without a workspace).
fn placed_resources(facts: &ApprovalFacts) -> Vec<Option<String>> {
    facts
        .normalized_resources
        .iter()
        .map(|resource| {
            let path = resource.trim().replace('\\', "/");
            let absolute = path.starts_with('/')
                || matches!(path.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic());
            if absolute {
                Some(path)
            } else if path.starts_with('~') || path.split('/').any(|segment| segment == "..") {
                None
            } else {
                facts.workspace_directory.as_ref().map(|dir| format!("{}/{path}", dir.as_str().trim_end_matches('/')))
            }
        })
        .collect()
}

// ── capability grants ──────────────────────────────────────────────────────────────────────

/// The engine permission action of a shell command.
pub const SHELL_ACTION: &str = "shell";
/// The engine permission action of a folder opened outside the workspace for writing (enters the fence).
pub const EXTERNAL_DIRECTORY_ACTION: &str = "external_directory";
/// Saved capability rule action for reading a folder outside the workspace (never enters the write fence).
pub const EXTERNAL_DIRECTORY_READ_ACTION: &str = "external_directory_read";

/// When a grant was saved: an ISO 8601 date-time, kept as written.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SavedAt(String);

impl SavedAt {
    /// Accepts `YYYY-MM-DD` (or a signed six-digit year), optionally followed by `T` or a space,
    /// `HH:MM`, `:SS`, a fraction and `Z` or `±HH:MM` — the forms `Date.parse` reads the same
    /// everywhere. Anything else makes the document unreadable rather than guessed at.
    pub fn parse(text: &str) -> Result<Self, RulesDocumentError> {
        if iso_date_time(text.as_bytes()) { Ok(Self(text.to_owned())) } else { Err(RulesDocumentError::Malformed) }
    }

    /// The form V1 writes (`Date.prototype.toISOString`): `YYYY-MM-DDTHH:MM:SS.mmmZ`.
    pub fn from_utc(at: UtcTimestamp) -> Self {
        const DAY_MILLIS: i64 = 86_400_000;
        let millis = at.epoch_millis();
        let (year, month, day) = civil_from_days(millis.div_euclid(DAY_MILLIS));
        let of_day = millis.rem_euclid(DAY_MILLIS);
        let (hour, minute, second, milli) =
            (of_day / 3_600_000, of_day / 60_000 % 60, of_day / 1000 % 60, of_day % 1000);
        let year = if (0..=9999).contains(&year) {
            format!("{year:04}")
        } else {
            format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.unsigned_abs())
        };
        Self(format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SavedAt {
    type Error = RulesDocumentError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<SavedAt> for String {
    fn from(value: SavedAt) -> Self {
        value.0
    }
}

/// The proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Reads `count` ASCII digits as a number.
fn digits(text: &[u8], count: usize) -> Option<(u32, &[u8])> {
    let (head, rest) = text.split_at_checked(count)?;
    let mut value = 0_u32;
    for byte in head {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Some((value, rest))
}

fn iso_date_time(text: &[u8]) -> bool {
    let year = match text.first() {
        Some(b'+' | b'-') => digits(text.get(1..).unwrap_or_default(), 6).map(|(year, rest)| (year, rest, true)),
        _ => digits(text, 4).map(|(year, rest)| (year, rest, false)),
    };
    let Some((year, rest, extended)) = year else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let Some((month, rest)) = rest.strip_prefix(b"-").and_then(|rest| digits(rest, 2)) else {
        return false;
    };
    let Some((day, rest)) = rest.strip_prefix(b"-").and_then(|rest| digits(rest, 2)) else {
        return false;
    };
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days_in_month || (extended && year == 0 && text.first() == Some(&b'-')) {
        return false;
    }
    let Some(time) = rest.strip_prefix(b"T").or_else(|| rest.strip_prefix(b" ")) else {
        return rest.is_empty();
    };
    let Some((hour, rest)) = digits(time, 2) else {
        return false;
    };
    let Some((minute, mut rest)) = rest.strip_prefix(b":").and_then(|rest| digits(rest, 2)) else {
        return false;
    };
    if hour > 23 || minute > 59 {
        return false;
    }
    if let Some((second, after)) = rest.strip_prefix(b":").and_then(|rest| digits(rest, 2)) {
        if second > 59 {
            return false;
        }
        rest = after;
        if let Some(fraction) = rest.strip_prefix(b".") {
            let length = fraction.iter().take_while(|byte| byte.is_ascii_digit()).count();
            if length == 0 {
                return false;
            }
            rest = fraction.get(length..).unwrap_or_default();
        }
    }
    match rest {
        [] | [b'Z' | b'z'] => true,
        [b'+' | b'-', offset @ ..] => {
            let Some((hours, after)) = digits(offset, 2) else {
                return false;
            };
            let after = after.strip_prefix(b":").unwrap_or(after);
            matches!(digits(after, 2), Some((minutes, [])) if hours <= 23 && minutes <= 59)
        }
        _ => false,
    }
}

/// One V1 capability rule (`CapabilityRuleEntry` in `tool-policy-wire.ts`): an allow of one
/// engine permission action for one saved resource, and when it was saved.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityGrant {
    /// The engine permission action (`shell`, `external_directory`, …).
    pub action: String,
    /// One saved resource; `*` and `?` are wildcards unless `exact`.
    pub resource: String,
    /// `match: "exact"`: only the identical resource, `*` and `?` read as themselves.
    pub exact: bool,
    pub saved_at: SavedAt,
}

impl CapabilityGrant {
    /// What identifies a saved grant (`capabilityRuleKey`): saving the same action and resource
    /// again replaces it.
    pub(crate) fn key(&self) -> (&str, &str) {
        (&self.action, &self.resource)
    }

    /// Whether this grant covers one requested resource (`capabilityRulesAllow`).
    /// Folder grants (`external_directory` and `external_directory_read`) treat `*` and `?` in the
    /// folder's name as literal characters and cover only that literal folder and paths below it.
    pub fn covers(&self, resource: &str) -> bool {
        if self.action == EXTERNAL_DIRECTORY_ACTION || self.action == EXTERNAL_DIRECTORY_READ_ACTION {
            return folder_grant_covers(&self.resource, self.exact, resource);
        }
        if self.exact { resource == self.resource } else { wildcard_match(resource, &self.resource) }
    }

    /// A non-exact shell pattern made only of wildcards: it would allow every command.
    fn allows_every_command(&self) -> bool {
        self.action == SHELL_ACTION
            && !self.exact
            && self.resource.chars().all(|ch| ch == '*' || ch == '?' || ch.is_whitespace())
    }

    fn validate(&self) -> Result<(), RulesDocumentError> {
        if self.action.is_empty() || self.resource.is_empty() {
            return Err(RulesDocumentError::InvalidSelector);
        }
        Ok(())
    }
}

impl From<CapabilityGrant> for CapabilityRule {
    fn from(grant: CapabilityGrant) -> Self {
        Self { selector: PolicySelector::Capability(grant), effect: RuleEffect::Allow, binding_evidence_digest: None }
    }
}

/// `Wildcard.match` (`packages/core/src/util/wildcard.ts`): `*` is any run of characters, `?` one
/// character, `\` reads as `/`, a trailing ` *` also matches the head alone, and the whole input
/// must match. Case always counts: V1 ignores it on Windows, and an OS-specific reading belongs to
/// the platform crate — counting it there only asks again where V1 would not.
pub fn wildcard_match(input: &str, pattern: &str) -> bool {
    let input: Vec<char> = input.replace('\\', "/").chars().collect();
    let pattern: Vec<char> = pattern.replace('\\', "/").chars().collect();
    if let Some(head) = pattern.strip_suffix(&[' ', '*'][..])
        && glob(&input, head)
    {
        return true;
    }
    glob(&input, &pattern)
}

fn glob(input: &[char], pattern: &[char]) -> bool {
    let (mut at, mut next) = (0_usize, 0_usize);
    // The last `*` seen and the input position it currently stands for.
    let mut star: Option<(usize, usize)> = None;
    while let Some(&found) = input.get(at) {
        match pattern.get(next) {
            Some('*') => {
                star = Some((next, at));
                next += 1;
            }
            Some(&wanted) if wanted == '?' || wanted == found => {
                at += 1;
                next += 1;
            }
            _ => match star {
                Some((position, from)) => {
                    star = Some((position, from + 1));
                    next = position + 1;
                    at = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern.get(next..).is_some_and(|rest| rest.iter().all(|wanted| *wanted == '*'))
}

/// Whether `line` is one command and its arguments: no list, pipe, background job, redirection,
/// subshell or substitution. What a shell would read as text only inside quotes is told apart; where
/// the shells of the supported systems differ (an escaped quote or operator, `$'…'`), or a quote never
/// ends, the answer is no.
fn names_one_command(line: &str) -> bool {
    const OPERATORS: &str = ";|&<>()`\n\r";
    let mut characters = line.chars().peekable();
    let mut quote = None;
    while let Some(character) = characters.next() {
        let next = characters.peek().copied();
        let substitutes = character == '`' || (character == '$' && next == Some('('));
        match quote {
            Some('\'') if character == '\'' => quote = None,
            Some('\'') => {}
            _ if substitutes => return false,
            _ if character == '\\' && next.is_some_and(|next| "'\"".contains(next)) => return false,
            Some(_) if character == '"' => quote = None,
            Some(_) => {}
            None if OPERATORS.contains(character) => return false,
            None if character == '$' && next == Some('\'') => return false,
            None if "'\"".contains(character) => quote = Some(character),
            None => {}
        }
    }
    quote.is_none()
}

/// The commands of a shell call in order, one element each as the engine parsed the line, or the
/// command head without them. Where one ends counts: `echo hello && pwd` is two commands and
/// `echo hello pwd` is one, and a space between them would make both the same.
fn shell_commands(facts: &ApprovalFacts) -> Option<Vec<String>> {
    let ApprovalAction::Shell { program } = &facts.action else {
        return None;
    };
    let commands = if facts.normalized_resources.is_empty() {
        vec![program.trim().to_owned()]
    } else {
        facts.normalized_resources.clone()
    };
    commands.iter().any(|command| !command.trim().is_empty()).then_some(commands)
}

/// The resources a call asks an engine permission action for; `None` when its facts do not
/// state that action, so no grant of it covers the call. A resource that cannot be placed is
/// `None`.
fn requested_resources(facts: &ApprovalFacts, action: &str) -> Option<Vec<Option<String>>> {
    match action {
        SHELL_ACTION => shell_commands(facts).map(|commands| commands.into_iter().map(Some).collect()),
        EXTERNAL_DIRECTORY_ACTION => {
            let mut resources: Vec<Option<String>> = facts
                .target_identity
                .iter()
                .flatten()
                .map(|target| Some(format!("{}/*", target.canonical_dir.as_str().trim_end_matches('/'))))
                .collect();
            if matches!(facts.action, ApprovalAction::Read | ApprovalAction::Write) {
                resources.extend(placed_resources(facts));
            }
            (!resources.is_empty()).then_some(resources)
        }
        EXTERNAL_DIRECTORY_READ_ACTION => {
            if facts.target_identity.is_some() || !matches!(facts.action, ApprovalAction::Read) {
                return None;
            }
            let resources = placed_resources(facts);
            (!resources.is_empty()).then_some(resources)
        }
        _ => None,
    }
}

/// The rules that remember "always allow" for this call in the capability rules document.
///
/// Each parsed command of a shell call is saved as its own exact grant (`match: "exact"`), matching
/// `capabilityRulesAllow` of `packages/ext/src/policy/store.ts` so both Rust and ext read and write
/// one format. No non-shell call is widened to its whole tool here.
pub fn persistable_rules_for_call(
    facts: &ApprovalFacts,
    saved_at: SavedAt,
) -> Result<Vec<CapabilityRule>, RulesDocumentError> {
    let commands = shell_commands(facts).ok_or(RulesDocumentError::NotPersistable)?;
    let mut rules = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for command in &commands {
        if command.trim().is_empty() || seen.contains(&command.as_str()) {
            continue;
        }
        seen.push(command.as_str());
        let grant = CapabilityGrant {
            action: SHELL_ACTION.to_owned(),
            resource: command.clone(),
            exact: true,
            saved_at: saved_at.clone(),
        };
        rules.push(CapabilityRule::from(grant));
    }
    (!rules.is_empty()).then_some(rules).ok_or(RulesDocumentError::NotPersistable)
}

/// Normalizes a folder path for literal folder-rule comparison, optionally stripping one trailing
/// `/*` card wildcard suffix. Rejects empty paths, filesystem roots and `..` traversal segments.
pub fn normalize_literal_folder_path(raw: &str, strip_trailing_wildcard: bool) -> Option<String> {
    let trimmed = raw.trim();
    let is_unc = trimmed.starts_with("//") || trimmed.starts_with("\\\\");
    let mut normalized = trimmed.replace('\\', "/");
    if strip_trailing_wildcard && let Some(stripped) = normalized.strip_suffix("/*") {
        normalized = stripped.to_owned();
    }
    while normalized.ends_with('/') {
        normalized.pop();
    }
    if !is_unc {
        while normalized.contains("//") {
            normalized = normalized.replace("//", "/");
        }
    }
    if normalized.is_empty() || normalized.split('/').any(|segment| segment == "..") {
        return None;
    }
    let is_drive_only = matches!(normalized.as_bytes(), [drive, b':'] if drive.is_ascii_alphabetic());
    let has_path = normalized.starts_with('/')
        || matches!(normalized.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
        || normalized
            .split_once(':')
            .is_some_and(|(prefix, rest)| !prefix.is_empty() && rest.starts_with('/') && rest.len() > 1);
    (!is_drive_only && has_path).then_some(normalized)
}

fn folder_grant_covers(rule_resource: &str, exact: bool, requested: &str) -> bool {
    let Some(rule_folder) = normalize_literal_folder_path(rule_resource, !exact) else {
        return false;
    };
    let Some(target) = normalize_literal_folder_path(requested, true) else {
        return false;
    };
    crate::directory_fence::directory_path_covers(&rule_folder, &target)
}

/// The exact literal folder rules that remember a read-only external directory card (`external_directory_read`):
/// strips at most one trailing `/*` card suffix so `*` and `?` in the folder's own name are stored as literal
/// characters (`exact: true`), collapsing any subfolder already covered by an ancestor in `resources`.
pub fn literal_folder_read_rules(resources: &[String], saved_at: SavedAt) -> Option<Vec<CapabilityRule>> {
    let mut folders: Vec<String> = Vec::new();
    for raw in resources {
        let folder = normalize_literal_folder_path(raw, true)?;
        if folders.iter().any(|open| crate::directory_fence::directory_path_covers(open, &folder)) {
            continue;
        }
        folders.retain(|open| !crate::directory_fence::directory_path_covers(&folder, open));
        folders.push(folder);
    }
    let mut rules = Vec::with_capacity(folders.len());
    for folder in folders {
        let grant = CapabilityGrant {
            action: EXTERNAL_DIRECTORY_READ_ACTION.to_owned(),
            resource: folder,
            exact: true,
            saved_at: saved_at.clone(),
        };
        if grant.validate().is_err() {
            return None;
        }
        rules.push(CapabilityRule::from(grant));
    }
    (!rules.is_empty()).then_some(rules)
}

/// The capability rules that remember what a non-shell capability request explicitly named in
/// `request.save` (`edit`, `read`, `webfetch`, `task`, …). Returns `None`
/// when `action` or `save` carries nothing persistable.
pub fn capability_rules_from_save(action: &str, save: &[String], saved_at: SavedAt) -> Option<Vec<CapabilityRule>> {
    if action.is_empty() {
        return None;
    }
    let mut rules = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for resource in save {
        if resource.is_empty() || seen.contains(&resource.as_str()) {
            continue;
        }
        let grant = CapabilityGrant {
            action: action.to_owned(),
            resource: resource.clone(),
            exact: false,
            saved_at: saved_at.clone(),
        };
        if grant.validate().is_err() || grant.allows_every_command() {
            return None;
        }
        seen.push(resource.as_str());
        rules.push(CapabilityRule::from(grant));
    }
    (!rules.is_empty()).then_some(rules)
}

/// `#[serde(with)]` codec for an optional digest in the `sha256:<hex>` form.
mod optional_prefixed_digest {
    use super::{Deserialize, Deserializer, Serializer, Sha256Digest};

    #[allow(clippy::ref_option, reason = "the serde `with` signature")]
    pub fn serialize<S: Serializer>(digest: &Option<Sha256Digest>, serializer: S) -> Result<S::Ok, S::Error> {
        match digest {
            Some(digest) => serializer.serialize_some(&digest.to_prefixed()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Sha256Digest>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| Sha256Digest::parse_prefixed(&text).map_err(serde::de::Error::custom))
            .transpose()
    }
}

/// One persisted rule.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityRule {
    pub selector: PolicySelector,
    pub effect: RuleEffect,
    /// The binding evidence a tool- or service-level `Allow` was granted for.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "optional_prefixed_digest")]
    pub binding_evidence_digest: Option<Sha256Digest>,
}

/// The account a partition belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AccountPartition {
    Anonymous,
    Account {
        #[serde(rename = "accountId")]
        account_id: AccountId,
    },
}

/// The workspace a partition belongs to: one project, or the user-global fallback.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WorkspacePartition {
    UserGlobal,
    Project {
        #[serde(rename = "projectId")]
        project_id: ProjectId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyPartition {
    pub account: AccountPartition,
    pub workspace: WorkspacePartition,
}

/// The account key of a signed-out user (`ANONYMOUS_POLICY_ACCOUNT`).
pub const ANONYMOUS_ACCOUNT_KEY: &str = "anonymous";
/// The workspace key of every location outside a Git project (`USER_GLOBAL_WORKSPACE`).
pub const USER_GLOBAL_WORKSPACE_KEY: &str = "user-global";

impl AccountPartition {
    /// The key this account has in the document.
    pub fn key(&self) -> &str {
        match self {
            Self::Anonymous => ANONYMOUS_ACCOUNT_KEY,
            Self::Account { account_id } => account_id.as_str(),
        }
    }

    fn from_key(key: &str) -> Result<Self, RulesDocumentError> {
        if key == ANONYMOUS_ACCOUNT_KEY {
            return Ok(Self::Anonymous);
        }
        AccountId::new(key).map(|account_id| Self::Account { account_id }).map_err(|_| RulesDocumentError::Malformed)
    }
}

impl WorkspacePartition {
    /// The key this workspace has under its account.
    pub fn key(&self) -> &str {
        match self {
            Self::UserGlobal => USER_GLOBAL_WORKSPACE_KEY,
            Self::Project { project_id } => project_id.as_str(),
        }
    }

    fn from_key(key: &str) -> Result<Self, RulesDocumentError> {
        if key == USER_GLOBAL_WORKSPACE_KEY {
            return Ok(Self::UserGlobal);
        }
        ProjectId::new(key).map(|project_id| Self::Project { project_id }).map_err(|_| RulesDocumentError::Malformed)
    }
}

impl PolicyPartition {
    /// An account id spelled like the anonymous key, or a project id spelled like the user-global
    /// key, would be written as — and read back as — the other partition.
    fn validate(&self) -> Result<(), RulesDocumentError> {
        let account_aliases = matches!(&self.account, AccountPartition::Account { account_id } if account_id.as_str() == ANONYMOUS_ACCOUNT_KEY);
        let workspace_aliases = matches!(&self.workspace, WorkspacePartition::Project { project_id } if project_id.as_str() == USER_GLOBAL_WORKSPACE_KEY);
        if account_aliases || workspace_aliases {
            return Err(RulesDocumentError::InvalidPartition);
        }
        Ok(())
    }
}

/// Why a capability rules document cannot be used. The owner of the file treats every one of
/// these as a quarantined layer — a rule that might have been a deny is never silently skipped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RulesDocumentError {
    #[error("the capability rules document is not valid")]
    Malformed,
    #[error("the capability rules document version {found} is not supported")]
    UnsupportedVersion { found: u32 },
    #[error("a rule selector is not in its normalized form")]
    InvalidSelector,
    /// The document holds only `allow` grants of one engine permission action and resource; a
    /// deny, an ask, a binding-bound grant or a grant of a whole tool or command line is never
    /// written into it.
    #[error("the rule cannot be saved in the capability rules document")]
    NotPersistable,
    #[error("the partition cannot be told apart from another partition in the document")]
    InvalidPartition,
}

/// The grants of one workspace, in the order the document holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceGrants {
    workspace: WorkspacePartition,
    grants: Vec<CapabilityGrant>,
}

/// The workspaces of one account, in the order the document holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AccountGrants {
    account: AccountPartition,
    workspaces: Vec<WorkspaceGrants>,
}

/// `<userData>/state/policy/capability-rules.json` in the V1 format
/// (`packages/ext/host/shared/tool-policy-wire.ts`): `{"version":1,"partitions":{<account>:
/// {<workspace>:[{"action","resource","effect":"allow","match"?:"exact","at"}]}}}`.
///
/// The ext policy reads the same file, so the document holds exactly what V1 can state and
/// encodes it byte for byte as V1 writes it ([`Self::encode`]): keys keep their order, an
/// array-index key goes first as in a JavaScript object, and a workspace or account left
/// without grants is dropped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapabilityRulesDocument {
    accounts: Vec<AccountGrants>,
}

/// An array-index key of a JavaScript object: a canonical `u32` below `2^32 - 1`.
fn array_index(key: &str) -> Option<u32> {
    let value: u32 = key.parse().ok()?;
    (value != u32::MAX && value.to_string() == key).then_some(value)
}

/// Where a new key goes in a JavaScript object: array-index keys first in numeric order, every
/// other key after them in insertion order.
fn insert_position<T>(entries: &[T], key: &str, key_of: impl Fn(&T) -> &str) -> usize {
    let Some(index) = array_index(key) else {
        return entries.len();
    };
    entries
        .iter()
        .position(|entry| array_index(key_of(entry)).is_none_or(|other| other > index))
        .unwrap_or(entries.len())
}

/// A JSON object read in source order, a repeated key replacing the value in place (`JSON.parse`).
struct OrderedObject<V>(Vec<(String, V)>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for OrderedObject<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor<V>(std::marker::PhantomData<V>);

        impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<V> {
            type Value = OrderedObject<V>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries: Vec<(String, V)> = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<V>()?;
                    if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == key) {
                        slot.1 = value;
                    } else {
                        let at = insert_position(&entries, &key, |(existing, _)| existing);
                        entries.insert(at, (key, value));
                    }
                }
                Ok(OrderedObject(entries))
            }
        }

        deserializer.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

/// The `partitions` member, read in source order.
struct WirePartitions(OrderedObject<OrderedObject<Vec<serde_json::Value>>>);

impl<'de> Deserialize<'de> for WirePartitions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = WirePartitions;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a capability rules document")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut partitions = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "partitions" {
                        partitions = Some(map.next_value()?);
                    } else {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                partitions.map(WirePartitions).ok_or_else(|| serde::de::Error::missing_field("partitions"))
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

/// One entry as `parseCapabilityRuleEntry` reads it.
fn parse_entry(value: &serde_json::Value) -> Result<CapabilityGrant, RulesDocumentError> {
    let malformed = RulesDocumentError::Malformed;
    let record = value.as_object().ok_or(malformed.clone())?;
    let text = |key: &str| record.get(key).and_then(serde_json::Value::as_str).filter(|text| !text.is_empty());
    let mut keys: Vec<&str> = record.keys().map(String::as_str).filter(|key| *key != "at").collect();
    keys.sort_unstable();
    let exact = match keys.as_slice() {
        ["action", "effect", "resource"] => false,
        ["action", "effect", "match", "resource"]
            if record.get("match").and_then(serde_json::Value::as_str) == Some("exact") =>
        {
            true
        }
        _ => return Err(malformed),
    };
    if record.get("effect").and_then(serde_json::Value::as_str) != Some("allow") {
        return Err(malformed);
    }
    let (Some(action), Some(resource)) = (text("action"), text("resource")) else {
        return Err(malformed);
    };
    let saved_at = record.get("at").and_then(serde_json::Value::as_str).ok_or(malformed)?;
    Ok(CapabilityGrant {
        action: action.to_owned(),
        resource: resource.to_owned(),
        exact,
        saved_at: SavedAt::parse(saved_at)?,
    })
}

/// One entry as V1 writes it: `action`, `resource`, `effect`, `match` (exact only), `at`.
#[derive(Serialize)]
struct WireEntry<'a> {
    action: &'a str,
    resource: &'a str,
    effect: &'static str,
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    matching: Option<&'static str>,
    at: &'a str,
}

struct WireWorkspaces<'a>(&'a [WorkspaceGrants]);

impl Serialize for WireWorkspaces<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for entry in self.0 {
            let grants: Vec<WireEntry<'_>> = entry
                .grants
                .iter()
                .map(|grant| WireEntry {
                    action: &grant.action,
                    resource: &grant.resource,
                    effect: "allow",
                    matching: grant.exact.then_some("exact"),
                    at: grant.saved_at.as_str(),
                })
                .collect();
            map.serialize_entry(entry.workspace.key(), &grants)?;
        }
        map.end()
    }
}

struct WireAccounts<'a>(&'a [AccountGrants]);

impl Serialize for WireAccounts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for entry in self.0 {
            map.serialize_entry(entry.account.key(), &WireWorkspaces(&entry.workspaces))?;
        }
        map.end()
    }
}

impl Serialize for CapabilityRulesDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut document = serializer.serialize_struct("CapabilityRulesDocument", 2)?;
        document.serialize_field("version", &CAPABILITY_RULES_VERSION)?;
        document.serialize_field("partitions", &WireAccounts(&self.accounts))?;
        document.end()
    }
}

impl CapabilityRulesDocument {
    /// Decodes a document's bytes exactly as `parseCapabilityRulesDocument` accepts them.
    pub fn decode(bytes: &[u8]) -> Result<Self, RulesDocumentError> {
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| RulesDocumentError::Malformed)?;
        let record = value.as_object().ok_or(RulesDocumentError::Malformed)?;
        if record.len() != 2 || !record.contains_key("partitions") {
            return Err(RulesDocumentError::Malformed);
        }
        let version =
            record.get("version").and_then(serde_json::Value::as_number).ok_or(RulesDocumentError::Malformed)?;
        if version.as_f64() != Some(f64::from(CAPABILITY_RULES_VERSION)) {
            return Err(match version.as_u64().and_then(|found| u32::try_from(found).ok()) {
                Some(found) => RulesDocumentError::UnsupportedVersion { found },
                None => RulesDocumentError::Malformed,
            });
        }
        // The partitions again, this time in source order.
        let WirePartitions(OrderedObject(partitions)) =
            serde_json::from_slice(bytes).map_err(|_| RulesDocumentError::Malformed)?;
        let mut accounts = Vec::with_capacity(partitions.len());
        for (account_key, OrderedObject(workspaces)) in partitions {
            let account = AccountPartition::from_key(&account_key)?;
            let mut entries = Vec::with_capacity(workspaces.len());
            for (workspace_key, values) in workspaces {
                let workspace = WorkspacePartition::from_key(&workspace_key)?;
                let grants = values.iter().map(parse_entry).collect::<Result<Vec<_>, _>>()?;
                entries.push(WorkspaceGrants { workspace, grants });
            }
            accounts.push(AccountGrants { account, workspaces: entries });
        }
        Ok(Self { accounts })
    }

    /// The bytes V1 writes for this document: `JSON.stringify(document, null, 2) + "\n"`.
    pub fn encode(&self) -> Result<Vec<u8>, RulesDocumentError> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|_| RulesDocumentError::Malformed)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// The grants saved for one partition (none when it has no entry).
    pub fn grants_for(&self, partition: &PolicyPartition) -> &[CapabilityGrant] {
        self.accounts
            .iter()
            .find(|entry| entry.account == partition.account)
            .and_then(|entry| entry.workspaces.iter().find(|grants| grants.workspace == partition.workspace))
            .map_or(&[], |grants| grants.grants.as_slice())
    }

    /// Every workspace the document keeps grants of `account` for.
    pub(crate) fn workspaces_of<'a>(
        &'a self,
        account: &AccountPartition,
    ) -> impl Iterator<Item = &'a WorkspacePartition> {
        let own = self.accounts.iter().find(|entry| entry.account == *account);
        own.into_iter().flat_map(|entry| &entry.workspaces).map(|entry| &entry.workspace)
    }

    /// Every grant of `account`, whichever workspace it is of.
    pub(crate) fn grants_of<'a>(&'a self, account: &AccountPartition) -> impl Iterator<Item = &'a CapabilityGrant> {
        let own = self.accounts.iter().find(|entry| entry.account == *account);
        own.into_iter().flat_map(|entry| &entry.workspaces).flat_map(|workspace| &workspace.grants)
    }

    /// The rules of one partition, as the evaluator reads them.
    pub fn rules_for(&self, partition: &PolicyPartition) -> Vec<CapabilityRule> {
        self.grants_for(partition).iter().cloned().map(CapabilityRule::from).collect()
    }

    /// Whether the user allowed every command (or directory-write target) of this call for good in
    /// `partition`, matching `capabilityRulesAllow` of `ext`.
    pub fn remembers(&self, partition: &PolicyPartition, facts: &ApprovalFacts) -> bool {
        let grants = self.grants_for(partition);
        if let Some(targets) = &facts.target_identity {
            return targets.iter().all(|target| {
                grants.iter().any(|grant| {
                    grant.action == EXTERNAL_DIRECTORY_ACTION
                        && !grant.exact
                        && grant.covers(target.canonical_dir.as_str())
                })
            });
        }
        let Some(commands) = shell_commands(facts) else { return false };
        commands
            .iter()
            .all(|command| grants.iter().any(|grant| grant.exact && grant.key() == (SHELL_ACTION, command.as_str())))
    }

    /// Whether `partition` has saved grants covering every resource of `action` (`capabilityRulesAllow`
    /// in `packages/ext/src/policy/store.ts`).
    pub fn remembers_action(&self, partition: &PolicyPartition, action: &str, resources: &[String]) -> bool {
        if action.is_empty() || resources.is_empty() {
            return false;
        }
        let grants = self.grants_for(partition);
        resources.iter().all(|resource| grants.iter().any(|grant| grant.action == action && grant.covers(resource)))
    }

    /// Saves a rule the document can state — an `allow` of one [`PolicySelector::Capability`]
    /// grant, not bound to a binding — replacing the partition's grant of the same action and
    /// resource. Anything else is refused with [`RulesDocumentError::NotPersistable`]: saving a
    /// tool, service or command line as a whole would allow every call of it.
    pub fn upsert(&mut self, partition: &PolicyPartition, rule: CapabilityRule) -> Result<(), RulesDocumentError> {
        partition.validate()?;
        let CapabilityRule {
            selector: PolicySelector::Capability(grant),
            effect: RuleEffect::Allow,
            binding_evidence_digest: None,
        } = rule
        else {
            return Err(RulesDocumentError::NotPersistable);
        };
        grant.validate()?;
        if grant.allows_every_command() {
            return Err(RulesDocumentError::NotPersistable);
        }
        let account = match self.accounts.iter().position(|entry| entry.account == partition.account) {
            Some(index) => index,
            None => {
                let at = insert_position(&self.accounts, partition.account.key(), |entry| entry.account.key());
                self.accounts.insert(at, AccountGrants { account: partition.account.clone(), workspaces: Vec::new() });
                at
            }
        };
        let Some(entry) = self.accounts.get_mut(account) else {
            return Err(RulesDocumentError::Malformed);
        };
        let workspace = match entry.workspaces.iter().position(|grants| grants.workspace == partition.workspace) {
            Some(index) => index,
            None => {
                let at = insert_position(&entry.workspaces, partition.workspace.key(), |grants| grants.workspace.key());
                entry
                    .workspaces
                    .insert(at, WorkspaceGrants { workspace: partition.workspace.clone(), grants: Vec::new() });
                at
            }
        };
        let Some(grants) = entry.workspaces.get_mut(workspace) else {
            return Err(RulesDocumentError::Malformed);
        };
        grants.grants.retain(|existing| existing.key() != grant.key());
        grants.grants.push(grant);
        Ok(())
    }

    /// Removes the partition's grant with the same action and resource as a
    /// [`PolicySelector::Capability`] selector; true when one was removed. A workspace, then an
    /// account, left without grants is dropped.
    pub fn remove(&mut self, partition: &PolicyPartition, selector: &PolicySelector) -> bool {
        let PolicySelector::Capability(grant) = selector else {
            return false;
        };
        let Some(account) = self.accounts.iter().position(|entry| entry.account == partition.account) else {
            return false;
        };
        let Some(entry) = self.accounts.get_mut(account) else {
            return false;
        };
        let mut removed = false;
        if let Some(workspace) = entry.workspaces.iter().position(|grants| grants.workspace == partition.workspace)
            && let Some(grants) = entry.workspaces.get_mut(workspace)
        {
            let before = grants.grants.len();
            grants.grants.retain(|existing| existing.key() != grant.key());
            removed = grants.grants.len() != before;
            if grants.grants.is_empty() {
                entry.workspaces.remove(workspace);
            }
        }
        if entry.workspaces.is_empty() {
            self.accounts.remove(account);
        }
        removed
    }
}

// ── inputs ─────────────────────────────────────────────────────────────────────────────────

/// The managed (enterprise) layer as last materialized.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum GovernanceMaterialized {
    /// No managed policy is installed.
    #[default]
    Unmanaged,
    Managed {
        /// Emergency stop: every capability is refused.
        kill_switch: bool,
        /// Managed deny selectors; a match refuses.
        deny_ceiling: Vec<PolicySelector>,
    },
    /// A managed policy exists but could not be read: every capability is refused.
    Unreadable,
}

/// A rule layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleLayer {
    Session,
    Project,
    User,
}

/// One persisted layer as read for this evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerView<'a> {
    Absent,
    Rules(&'a [CapabilityRule]),
    /// The document could not be used; the layer refuses everything it would have governed.
    Quarantined,
}

impl<'a> LayerView<'a> {
    const fn rules(self) -> &'a [CapabilityRule] {
        match self {
            Self::Rules(rules) => rules,
            Self::Absent | Self::Quarantined => &[],
        }
    }
}

/// The composer tier the call runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TierMode {
    /// Only low-risk calls run; an `Allow` rule does not lift this.
    ReadOnly,
    /// Above low risk, a call without an allowing rule asks.
    RequestApproval,
    /// Calls without a rule run. An explicit `Ask` rule still asks.
    AutoApprove,
}

/// How an unattended run treats the tools it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedProfile {
    /// The run follows the unattended connector policy for MCP connectors.
    Standard,
    /// The run gets nothing beyond what policy already allows.
    Restricted,
}

/// Whether the run is a registered automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunRegistration {
    Registered,
    Unregistered,
}

/// The user's choice for connectors that would ask while nobody is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedConnectorPolicy {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnattendedRun {
    pub profile: UnattendedProfile,
    pub registration: RunRegistration,
    pub connector_policy: UnattendedConnectorPolicy,
}

/// Whether a person can answer an approval card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExecutionContext {
    Interactive,
    Unattended(UnattendedRun),
}

/// Everything one evaluation reads besides the call's facts.
#[derive(Clone, Copy, Debug)]
pub struct PolicyInputs<'a> {
    pub governance: &'a GovernanceMaterialized,
    /// In-memory session grants.
    pub session: &'a [CapabilityRule],
    pub project: LayerView<'a>,
    /// The user-global partition.
    pub user: LayerView<'a>,
    pub tier: TierMode,
    pub context: ExecutionContext,
}

// ── verdicts ───────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllowBasis {
    Rule { layer: RuleLayer, selector: PolicySelector },
    TierDefault,
    UnattendedConnectorPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskBasis {
    Rule {
        layer: RuleLayer,
        selector: PolicySelector,
    },
    /// A saved `Allow` no longer matches the subject's binding evidence.
    BindingChanged {
        layer: RuleLayer,
        selector: PolicySelector,
    },
    TierDefault,
}

/// Why an unattended run refused a call that would have asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedDenialReason {
    UnregisteredRun,
    HighRisk,
    /// The saved approval no longer matches the service: a person has to confirm it again.
    NeedsConfirmation,
    ConnectorPolicy,
    /// The call needs an approval and the run has no allowance for it.
    NoApprover,
}

/// The structured refusal an unattended run records instead of an approval card.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnattendedDenial {
    pub reason: UnattendedDenialReason,
    pub tool: CanonicalToolId,
    pub risk: RiskClassification,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyReason {
    KillSwitch,
    GovernanceUnreadable,
    ManagedDenyCeiling { selector: PolicySelector },
    QuarantinedRules { layer: RuleLayer },
    Rule { layer: RuleLayer, selector: PolicySelector },
    ReadOnlyTier,
    Unattended(UnattendedDenial),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyVerdict {
    Allow(AllowBasis),
    Ask(AskBasis),
    Deny(DenyReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub verdict: PolicyVerdict,
    pub risk: RiskClassification,
}

// ── evaluation ─────────────────────────────────────────────────────────────────────────────

fn layers<'a>(inputs: &PolicyInputs<'a>) -> [(RuleLayer, &'a [CapabilityRule]); 3] {
    [
        (RuleLayer::Session, inputs.session),
        (RuleLayer::Project, inputs.project.rules()),
        (RuleLayer::User, inputs.user.rules()),
    ]
}

fn governance_verdict(governance: &GovernanceMaterialized, facts: &ApprovalFacts) -> Option<DenyReason> {
    match governance {
        GovernanceMaterialized::Unmanaged => None,
        GovernanceMaterialized::Unreadable => Some(DenyReason::GovernanceUnreadable),
        GovernanceMaterialized::Managed { kill_switch: true, .. } => Some(DenyReason::KillSwitch),
        GovernanceMaterialized::Managed { kill_switch: false, deny_ceiling } => deny_ceiling
            .iter()
            .find(|selector| selector.matches(facts, MatchPurpose::Refuse))
            .map(|selector| DenyReason::ManagedDenyCeiling { selector: selector.clone() }),
    }
}

/// The deciding `Allow` / `Ask` rule of one layer, if any rule there matches.
fn layer_verdict(layer: RuleLayer, rules: &[CapabilityRule], facts: &ApprovalFacts) -> Option<PolicyVerdict> {
    let mut matching: Vec<&CapabilityRule> = rules
        .iter()
        .filter(|rule| rule.effect != RuleEffect::Deny && rule.selector.matches(facts, MatchPurpose::Grant))
        .collect();
    // A multi-command shell call is covered when every command has an exact `shell` Allow grant in this
    // layer, unless an Ask `shell` rule in this layer matches any command.
    if let Some(commands) = shell_commands(facts).filter(|commands| commands.len() > 1) {
        let shell_ask = rules.iter().find(|rule| {
            rule.effect == RuleEffect::Ask
                && matches!(
                    &rule.selector,
                    PolicySelector::Capability(grant)
                        if grant.action == SHELL_ACTION && commands.iter().any(|cmd| grant.covers(cmd))
                )
        });
        if let Some(ask) = shell_ask {
            matching.push(ask);
        } else {
            let exact_allow = |cmd: &str| {
                rules.iter().find(|rule| {
                    rule.effect == RuleEffect::Allow
                        && matches!(
                            &rule.selector,
                            PolicySelector::Capability(grant)
                                if grant.exact && grant.key() == (SHELL_ACTION, cmd)
                        )
                })
            };
            if let Some(first) = commands.first().and_then(|cmd| exact_allow(cmd))
                && commands.iter().all(|cmd| exact_allow(cmd).is_some())
            {
                matching.push(first);
            }
        }
    }
    let best = matching.iter().map(|rule| rule.selector.specificity()).max()?;
    let chosen: Vec<&&CapabilityRule> = matching.iter().filter(|rule| rule.selector.specificity() == best).collect();
    if let Some(ask) = chosen.iter().find(|rule| rule.effect == RuleEffect::Ask) {
        return Some(PolicyVerdict::Ask(AskBasis::Rule { layer, selector: ask.selector.clone() }));
    }
    let allow = chosen.first()?;
    let selector = allow.selector.clone();
    if allow.selector.binding_bound() && allow.binding_evidence_digest != facts.binding_evidence_digest {
        return Some(PolicyVerdict::Ask(AskBasis::BindingChanged { layer, selector }));
    }
    Some(PolicyVerdict::Allow(AllowBasis::Rule { layer, selector }))
}

fn interactive_verdict(facts: &ApprovalFacts, inputs: &PolicyInputs<'_>, risk: RiskClassification) -> PolicyVerdict {
    if let Some(reason) = governance_verdict(inputs.governance, facts) {
        return PolicyVerdict::Deny(reason);
    }
    for (layer, view) in [(RuleLayer::Project, inputs.project), (RuleLayer::User, inputs.user)] {
        if view == LayerView::Quarantined {
            return PolicyVerdict::Deny(DenyReason::QuarantinedRules { layer });
        }
    }
    for (layer, rules) in layers(inputs) {
        if let Some(rule) = rules
            .iter()
            .find(|rule| rule.effect == RuleEffect::Deny && rule.selector.matches(facts, MatchPurpose::Refuse))
        {
            return PolicyVerdict::Deny(DenyReason::Rule { layer, selector: rule.selector.clone() });
        }
    }
    if inputs.tier == TierMode::ReadOnly && risk > RiskClassification::Low {
        return PolicyVerdict::Deny(DenyReason::ReadOnlyTier);
    }
    for (layer, rules) in layers(inputs) {
        if let Some(verdict) = layer_verdict(layer, rules, facts) {
            return verdict;
        }
    }
    match inputs.tier {
        TierMode::AutoApprove => PolicyVerdict::Allow(AllowBasis::TierDefault),
        TierMode::ReadOnly | TierMode::RequestApproval if risk == RiskClassification::Low => {
            PolicyVerdict::Allow(AllowBasis::TierDefault)
        }
        TierMode::ReadOnly | TierMode::RequestApproval => PolicyVerdict::Ask(AskBasis::TierDefault),
    }
}

/// Replaces an ask with what an unattended run does instead; never returns `Ask`.
fn unattended_verdict(
    run: UnattendedRun,
    facts: &ApprovalFacts,
    risk: RiskClassification,
    basis: AskBasis,
) -> PolicyVerdict {
    let deny = |reason| {
        PolicyVerdict::Deny(DenyReason::Unattended(UnattendedDenial {
            reason,
            tool: facts.canonical_tool_id.clone(),
            risk,
        }))
    };
    if run.registration == RunRegistration::Unregistered {
        return deny(UnattendedDenialReason::UnregisteredRun);
    }
    if risk == RiskClassification::High {
        return deny(UnattendedDenialReason::HighRisk);
    }
    if matches!(basis, AskBasis::BindingChanged { .. }) {
        return deny(UnattendedDenialReason::NeedsConfirmation);
    }
    if run.profile == UnattendedProfile::Standard && facts.origin == ToolOrigin::Mcp {
        return match run.connector_policy {
            UnattendedConnectorPolicy::Allow => PolicyVerdict::Allow(AllowBasis::UnattendedConnectorPolicy),
            UnattendedConnectorPolicy::Deny => deny(UnattendedDenialReason::ConnectorPolicy),
        };
    }
    deny(UnattendedDenialReason::NoApprover)
}

/// Evaluates one call against governance, the rule layers, the tier and the execution context.
pub fn evaluate(facts: &ApprovalFacts, inputs: &PolicyInputs<'_>) -> PolicyEvaluation {
    let risk = classify_risk(facts);
    let verdict = match (interactive_verdict(facts, inputs, risk), inputs.context) {
        (PolicyVerdict::Ask(basis), ExecutionContext::Unattended(run)) => unattended_verdict(run, facts, risk, basis),
        (verdict, _) => verdict,
    };
    PolicyEvaluation { verdict, risk }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
