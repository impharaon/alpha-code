//! The canonical `PermissionFingerprint` of the facts shown on an approval card, and the
//! rule-based risk classification of those facts (#1314).
//!
//! The fingerprint is the SHA-256 of one canonical JSON text: object keys sorted by byte order,
//! no insignificant whitespace, strings escaped as `JSON.stringify` escapes them, arrays kept in
//! order (a shell command's pieces are ordered). Identical facts therefore always give the same
//! fingerprint, and any change to a fact — a command argument, the target's `(device, inode)`, the
//! MCP binding digest — gives a different one, so a decision taken on stale facts is refused with
//! [`crate::DomainError::FingerprintMismatch`].
//!
//! The classifier is pure and conservative: a probe can only raise a level, never lower it.

use codepuppy_contracts::entities::{
    CanonicalDirectory, CanonicalToolId, PermissionFingerprint, RiskClassification, ToolOrigin,
};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::directory_fence::{DirectoryTargetIdentity, DirectoryTargets};
use crate::egress_cua::{ComputerUseClass, EgressDestination};

/// Version folded into every fingerprint; changing the fact set or its encoding bumps it.
pub const FINGERPRINT_VERSION: u64 = 1;

/// How an outbound request is carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutboundTransport {
    /// TLS to a named host (`https`, `wss`).
    Https,
    /// Anything readable on the wire (`http`, `ws`, `ftp`, …).
    Cleartext,
}

/// What the call does, as derived by the engine before the card is shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ApprovalAction {
    /// Read, list, glob or search files.
    Read,
    /// Create, edit, patch or delete files through a file tool.
    Write,
    /// Run a shell command. `program` is the command head the engine derived (`rm`, `git push`).
    Shell { program: String },
    /// Install a package through a package manager.
    PackageInstall,
    /// A request to one destination through the egress proxy.
    Outbound { destination: EgressDestination, transport: OutboundTransport },
    /// A raw `CONNECT` tunnel to one destination.
    NetworkTunnel { destination: EgressDestination },
    /// Drive the desktop through the computer-use driver.
    ComputerUse { class: ComputerUseClass },
    /// Load code into the host process. `verified` is true only for bundled, digest-checked code.
    HostCode { verified: bool },
    /// Any other tool call; its capability is the tool's own.
    Tool,
}

/// The facts one approval card shows. Everything that can change what the call does is here.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ApprovalFacts {
    pub canonical_tool_id: CanonicalToolId,
    pub origin: ToolOrigin,
    /// The service a tool belongs to (an MCP server name); `None` for tools without one.
    pub namespace: Option<String>,
    pub action: ApprovalAction,
    /// Resources the engine normalized (paths relative to the workspace or absolute, command
    /// pieces in order, URLs). The order is significant and kept.
    pub normalized_resources: Vec<String>,
    /// Digest of the de-secreted service definition (an MCP binary, command and cwd, or URL).
    pub binding_evidence_digest: Option<Sha256Digest>,
    pub workspace_directory: Option<CanonicalDirectory>,
    /// The directories a write targets, each with the identity it had when the card was shown.
    pub target_identity: Option<DirectoryTargets>,
}

// ── canonical JSON ─────────────────────────────────────────────────────────────────────────

/// A JSON value whose encoding is fixed: keys are sorted when written.
enum Canonical {
    Null,
    Bool(bool),
    Uint(u64),
    Text(String),
    Array(Vec<Canonical>),
    Object(Vec<(&'static str, Canonical)>),
}

fn text(value: &str) -> Canonical {
    Canonical::Text(value.to_owned())
}

fn optional<T>(value: Option<T>, encode: impl FnOnce(T) -> Canonical) -> Canonical {
    value.map_or(Canonical::Null, encode)
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Escapes as `JSON.stringify` does for well-formed strings.
fn write_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if u32::from(control) < 0x20 => {
                let code = u32::from(control);
                out.push_str("\\u00");
                for shift in [4u32, 0] {
                    let nibble = usize::try_from((code >> shift) & 0xf).unwrap_or(0);
                    out.push(char::from(HEX[nibble]));
                }
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

fn write_canonical(value: &Canonical, out: &mut String) {
    match value {
        Canonical::Null => out.push_str("null"),
        Canonical::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Canonical::Uint(number) => out.push_str(&number.to_string()),
        Canonical::Text(content) => write_string(content, out),
        Canonical::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Canonical::Object(entries) => {
            let mut sorted: Vec<&(&'static str, Canonical)> = entries.iter().collect();
            sorted.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
            out.push('{');
            for (index, (key, item)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

const fn origin_text(origin: ToolOrigin) -> &'static str {
    match origin {
        ToolOrigin::Builtin => "builtin",
        ToolOrigin::BuiltinV2 => "builtin-v2",
        ToolOrigin::Plugin => "plugin",
        ToolOrigin::Mcp => "mcp",
        ToolOrigin::Host => "host",
    }
}

fn destination_entries(destination: &EgressDestination) -> Vec<(&'static str, Canonical)> {
    vec![("host", text(destination.host())), ("port", Canonical::Uint(u64::from(destination.port())))]
}

fn action_value(action: &ApprovalAction) -> Canonical {
    let mut entries: Vec<(&'static str, Canonical)> = Vec::new();
    let kind = match action {
        ApprovalAction::Read => "read",
        ApprovalAction::Write => "write",
        ApprovalAction::Shell { program } => {
            entries.push(("program", text(program)));
            "shell"
        }
        ApprovalAction::PackageInstall => "package-install",
        ApprovalAction::Outbound { destination, transport } => {
            entries.extend(destination_entries(destination));
            let carried = match transport {
                OutboundTransport::Https => "https",
                OutboundTransport::Cleartext => "cleartext",
            };
            entries.push(("transport", text(carried)));
            "outbound"
        }
        ApprovalAction::NetworkTunnel { destination } => {
            entries.extend(destination_entries(destination));
            "network-tunnel"
        }
        ApprovalAction::ComputerUse { class } => {
            entries.push(("class", text(class.as_str())));
            "computer-use"
        }
        ApprovalAction::HostCode { verified } => {
            entries.push(("verified", Canonical::Bool(*verified)));
            "host-code"
        }
        ApprovalAction::Tool => "tool",
    };
    entries.push(("kind", text(kind)));
    Canonical::Object(entries)
}

fn target_value(target: &DirectoryTargetIdentity) -> Canonical {
    // Device and inode numbers are decimal strings: a JavaScript reader keeps them exact.
    Canonical::Object(vec![
        ("requestedPath", text(&target.requested_path)),
        ("canonicalDir", text(target.canonical_dir.as_str())),
        ("deviceId", Canonical::Text(target.device_id.to_string())),
        ("inodeId", Canonical::Text(target.inode_id.to_string())),
        ("isProtectedSubpath", Canonical::Bool(target.is_protected_subpath)),
    ])
}

/// One target is written as itself and several as their list, so no two sets of targets read the same.
fn targets_value(targets: &DirectoryTargets) -> Canonical {
    match targets.as_slice() {
        [target] => target_value(target),
        targets => Canonical::Array(targets.iter().map(target_value).collect()),
    }
}

/// The canonical JSON text the fingerprint is taken over.
pub fn canonical_approval_json(facts: &ApprovalFacts) -> String {
    let value = Canonical::Object(vec![
        ("version", Canonical::Uint(FINGERPRINT_VERSION)),
        ("canonicalToolId", text(facts.canonical_tool_id.as_str())),
        ("origin", text(origin_text(facts.origin))),
        ("namespace", optional(facts.namespace.as_deref(), text)),
        ("action", action_value(&facts.action)),
        ("normalizedResources", Canonical::Array(facts.normalized_resources.iter().map(|item| text(item)).collect())),
        ("bindingEvidenceDigest", optional(facts.binding_evidence_digest, |digest| text(&digest.to_prefixed()))),
        ("workspaceDirectory", optional(facts.workspace_directory.as_ref(), |dir| text(dir.as_str()))),
        ("targetIdentity", optional(facts.target_identity.as_ref(), targets_value)),
    ]);
    let mut out = String::new();
    write_canonical(&value, &mut out);
    out
}

/// The fingerprint of the facts shown on one approval card.
pub fn canonical_permission_fingerprint(facts: &ApprovalFacts) -> PermissionFingerprint {
    PermissionFingerprint::new(Sha256Digest::hash_bytes(canonical_approval_json(facts).as_bytes()))
}

// ── path containment ───────────────────────────────────────────────────────────────────────

fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// True when `path` is `dir` or lies below it. Both are compared with `/` separators; nothing
/// is case-folded, so a doubtful comparison answers "outside".
pub(crate) fn path_within(path: &str, dir: &str) -> bool {
    let path = slashed(path);
    let dir = slashed(dir);
    if path == dir {
        return true;
    }
    let prefix = if dir.ends_with('/') { dir } else { format!("{dir}/") };
    path.starts_with(&prefix)
}

fn is_absolute(path: &str) -> bool {
    let path = slashed(path);
    if path.starts_with('/') {
        return true;
    }
    let mut chars = path.chars();
    matches!((chars.next(), chars.next(), chars.next()), (Some(drive), Some(':'), Some('/')) if drive.is_ascii_alphabetic())
}

/// Whether a resource the engine normalized lies inside the workspace.
fn resource_inside(resource: &str, workspace: Option<&CanonicalDirectory>) -> bool {
    let path = slashed(resource.trim());
    if path == ".." || path.starts_with("../") || path.starts_with('~') {
        return false;
    }
    if is_absolute(&path) {
        return workspace.is_some_and(|dir| path_within(&path, dir.as_str()));
    }
    // A relative resource is relative to the workspace; without one it cannot be placed.
    workspace.is_some() && !path.split('/').any(|segment| segment == "..")
}

fn all_inside(facts: &ApprovalFacts) -> bool {
    let workspace = facts.workspace_directory.as_ref();
    let resources = facts.normalized_resources.iter().all(|resource| resource_inside(resource, workspace));
    let targets = facts
        .target_identity
        .iter()
        .flatten()
        .all(|target| workspace.is_some_and(|dir| path_within(target.canonical_dir.as_str(), dir.as_str())));
    resources && targets
}

// ── probes (raise-only) ────────────────────────────────────────────────────────────────────

/// Folders that hold credentials, by the parts of their paths that tell them: reading them is credential probing. The
/// extension of the engine knows their files (`packages/schema/src/codepuppy-protected-files.ts`).
const CREDENTIAL_FOLDERS: [&[&str]; 8] = [
    &[".ssh"],
    &[".gnupg"],
    &[".aws"],
    &[".azure"],
    &[".kube"],
    &[".docker"],
    &[".config", "gcloud"],
    &["Library", "Keychains"],
];
/// System files that hold accounts or credentials.
const SYSTEM_CREDENTIAL_PATHS: [&str; 3] = ["/etc/passwd", "/etc/shadow", "/etc/sudoers"];
/// Path segments whose change persists code or weakens security: shell start-up files, login
/// agents, scheduled jobs and authorized keys.
const PERSISTENCE_SEGMENTS: [&str; 12] = [
    ".bashrc",
    ".zshrc",
    ".profile",
    ".zprofile",
    ".bash_profile",
    ".zshenv",
    ".gitconfig",
    "authorized_keys",
    "LaunchAgents",
    "LaunchDaemons",
    "crontab",
    "sudoers",
];

/// Whether a resource names credentials, or — for anything but a read — a place whose change
/// persists code (`.git/hooks`, `.git/config`, start-up files). Nobody opens one by a guess.
pub fn sensitive_path(resource: &str, reading: bool) -> bool {
    let path = slashed(resource);
    if SYSTEM_CREDENTIAL_PATHS.iter().any(|system| path.contains(system)) {
        return true;
    }
    let segments: Vec<&str> =
        path.split(|ch: char| ch == '/' || ch.is_whitespace() || ch == '"' || ch == '\'').collect();
    if CREDENTIAL_FOLDERS.iter().any(|folder| segments.windows(folder.len()).any(|parts| parts == *folder)) {
        return true;
    }
    if reading {
        return false;
    }
    let git_internal = segments.windows(2).any(|pair| pair[0] == ".git" && matches!(pair[1], "hooks" | "config"));
    git_internal || segments.iter().any(|segment| PERSISTENCE_SEGMENTS.contains(segment))
}

/// Programs that destroy data, raise privilege or open the network from a shell.
const HIGH_RISK_PROGRAMS: [&str; 41] = [
    // destructive
    "rm",
    "rmdir",
    "shred",
    "dd",
    "mkfs",
    "wipefs",
    "diskutil",
    "dropdb",
    "truncate",
    "kill",
    "killall",
    "pkill",
    "format",
    "del",
    "erase",
    "rd",
    "remove-item",
    "git reset",
    "git clean",
    "git filter-branch",
    "git push",
    // privilege
    "sudo",
    "su",
    "doas",
    "visudo",
    "csrutil",
    "spctl",
    // raw network from a shell
    "curl",
    "wget",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "nc",
    "ncat",
    "netcat",
    "telnet",
    "ftp",
    "socat",
    "invoke-webrequest",
    "invoke-restmethod",
];

/// The program key of a command head: basename, lower case, without `.exe`, plus the first
/// argument for two-word commands (`git push`).
fn program_keys(head: &str) -> Vec<String> {
    let mut tokens = head.split_whitespace();
    let Some(first) = tokens.next() else {
        return Vec::new();
    };
    let base = slashed(first);
    let base = base.rsplit('/').next().unwrap_or(&base).to_lowercase();
    let base = base.strip_suffix(".exe").map_or(base.clone(), str::to_owned);
    let mut keys = vec![base.clone()];
    if let Some(second) = tokens.next() {
        keys.push(format!("{base} {}", second.to_lowercase()));
    }
    keys
}

fn high_risk_program(head: &str) -> bool {
    program_keys(head).iter().any(|key| HIGH_RISK_PROGRAMS.contains(&key.as_str()) || key.starts_with("mkfs."))
}

/// Rule-based risk of the facts (#1314).
///
/// * `Low` — read or search inside the workspace.
/// * `Mid` — write inside the workspace, package install, outbound HTTPS, an opaque shell
///   command, observing the screen, verified host code, any other tool.
/// * `High` — write outside the workspace, destructive / privileged / networked shell, a
///   cleartext request or raw tunnel, driving the desktop, unverified host code, any resource
///   naming credentials, or a change to a place that persists code or weakens security.
pub fn classify_risk(facts: &ApprovalFacts) -> RiskClassification {
    use RiskClassification::{High, Low, Mid};
    let base = match &facts.action {
        ApprovalAction::Read => {
            if all_inside(facts) {
                Low
            } else {
                Mid
            }
        }
        ApprovalAction::Write => {
            if all_inside(facts) {
                Mid
            } else {
                High
            }
        }
        ApprovalAction::Shell { program } => {
            let pieces = facts.normalized_resources.iter().map(String::as_str);
            if std::iter::once(program.as_str()).chain(pieces).any(high_risk_program) { High } else { Mid }
        }
        ApprovalAction::PackageInstall | ApprovalAction::Tool => Mid,
        ApprovalAction::Outbound { transport: OutboundTransport::Https, .. } => Mid,
        ApprovalAction::Outbound { transport: OutboundTransport::Cleartext, .. } => High,
        ApprovalAction::NetworkTunnel { .. } => High,
        ApprovalAction::ComputerUse { class: ComputerUseClass::Observe } => Mid,
        ApprovalAction::ComputerUse { class: ComputerUseClass::Act | ComputerUseClass::Page } => High,
        ApprovalAction::HostCode { verified: true } => Mid,
        ApprovalAction::HostCode { verified: false } => High,
    };
    let reading = matches!(facts.action, ApprovalAction::Read);
    let target_sensitive = facts.target_identity.iter().flatten().any(|target| {
        sensitive_path(&target.requested_path, reading) || sensitive_path(target.canonical_dir.as_str(), reading)
    });
    let probed =
        if target_sensitive || facts.normalized_resources.iter().any(|resource| sensitive_path(resource, reading)) {
            High
        } else {
            Low
        };
    base.max(probed)
}

/// The request metadata key carrying the engine extension's risk classification (`packages/ext/src/policy/risk.ts`).
pub const RISK_METADATA_KEY: &str = "codepuppyRisk";

const RISK_KINDS: [&str; 14] = [
    "workspace-read",
    "workspace-write",
    "external-path",
    "network-read",
    "network-egress",
    "exfiltration",
    "credential-probing",
    "security-weakening",
    "destructive",
    "shell",
    "third-party-tool",
    "delegation",
    "session-internal",
    "unknown",
];

/// Reads the engine extension's `metadata.codepuppyRisk` classification (`readRiskClassification` of
/// `packages/ext/src/policy/risk.ts`), mapping its level (`low`, `medium`, `high`, `critical`) onto
/// [`RiskClassification`]. Missing or malformed metadata returns `None`.
pub fn risk_from_metadata(metadata: &serde_json::Value) -> Option<RiskClassification> {
    let value = metadata.get(RISK_METADATA_KEY)?.as_object()?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
        return None;
    }
    let kind = value.get("kind").and_then(serde_json::Value::as_str)?;
    if !RISK_KINDS.contains(&kind) {
        return None;
    }
    if !value.get("rules").is_some_and(serde_json::Value::is_array) {
        return None;
    }
    match value.get("level").and_then(serde_json::Value::as_str)? {
        "low" => Some(RiskClassification::Low),
        "medium" => Some(RiskClassification::Mid),
        "high" | "critical" => Some(RiskClassification::High),
        _ => None,
    }
}

/// The risk shown on an approval card: the engine extension's `metadata.codepuppyRisk` is the single
/// judge; [`classify_risk`] is used only when the request carries no valid classification (such as
/// host-held egress connections).
pub fn effective_risk(facts: &ApprovalFacts, declared: Option<RiskClassification>) -> RiskClassification {
    declared.unwrap_or_else(|| classify_risk(facts))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
