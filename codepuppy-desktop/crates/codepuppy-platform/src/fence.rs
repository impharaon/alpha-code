//! Execution fence (`execution-fence` writer): compiles the macOS Seatbelt profile that wraps
//! every fenced child process, and builds the Windows Job Object, restricted environment and
//! owner-only ACL specification. Both builders are pure and compiled on every host so their
//! output is tested everywhere; only [`SeatbeltCommand`] spawning needs macOS.
//!
//! Which locations are writable or protected is the fence policy owner's decision
//! (`codepuppy-permissions`). This module renders that decision faithfully and refuses any
//! input it cannot render without ambiguity.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::protected::ProtectedLocation;

use crate::crypto::sha256;
use crate::hardening::windows_owner_only_acl_args;

mod office;

pub use office::OfficeSockets;

/// A location named by a fence rule: a whole subtree or one directory entry.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FenceTarget {
    /// The directory and everything below it (`subpath`).
    Subtree(String),
    /// Exactly this path (`literal`).
    Entry(String),
    /// Every path that begins with this one (`regex`): a name and whatever is appended to it.
    NamePrefix(String),
}

impl FenceTarget {
    fn path(&self) -> &str {
        match self {
            Self::Subtree(path) | Self::Entry(path) | Self::NamePrefix(path) => path,
        }
    }
}

impl From<&ProtectedLocation> for FenceTarget {
    fn from(location: &ProtectedLocation) -> Self {
        let path = location.path().to_owned();
        match location {
            ProtectedLocation::Subtree(_) => Self::Subtree(path),
            ProtectedLocation::Entry(_) => Self::Entry(path),
            ProtectedLocation::NamePrefix(_) => Self::NamePrefix(path),
        }
    }
}

/// Where `path` really is, the only name under which a fence knows it: every link of what exists is
/// followed, the rest keeps its names. `None` for a path that is not absolute or not Unicode.
pub fn real_path(path: &str) -> Option<String> {
    let path = Path::new(path);
    let (known, real) = path.ancestors().find_map(|known| Some((known, std::fs::canonicalize(known).ok()?)))?;
    let rest = path.strip_prefix(known).ok()?;
    let real = if rest.as_os_str().is_empty() { real } else { real.join(rest) };
    real.to_str().map(str::to_owned)
}

/// Every path a fence comes by on the way to `path`: at each link that leads there, which another could be put in the
/// place of, and last where it really is ([`real_path`]).
pub fn led_through(path: &str) -> Vec<String> {
    /// As many as the system follows.
    const LINKS: usize = 32;
    // The names still to go, the next one last.
    let names = |path: &Path| -> Vec<OsString> {
        let named = path.components().filter(|part| matches!(part, Component::Normal(_) | Component::ParentDir));
        named.rev().map(|part| part.as_os_str().to_owned()).collect()
    };
    let (mut led, mut at, mut rest) = (Vec::new(), PathBuf::from("/"), names(Path::new(path)));
    while let Some(name) = rest.pop() {
        if name == ".." {
            at.pop();
            continue;
        }
        at.push(name);
        let Some(target) = std::fs::read_link(&at).ok().filter(|_| led.len() < LINKS) else { continue };
        let is_plain = rest.iter().all(|name| name != "..");
        let through = if is_plain { rest.iter().rev().fold(at.clone(), |at, name| at.join(name)) } else { at.clone() };
        led.extend(through.into_os_string().into_string());
        at.pop();
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        rest.extend(names(&target));
    }
    led.extend(real_path(path));
    led
}

/// Whether anything goes by the name `path` now, a link that leads nowhere included.
pub fn is_there(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Write carve-outs inside a writable workspace. Every flag is the policy owner's choice;
/// the default protects nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceCarveOuts {
    /// `.git/hooks`: scripts git runs outside the fence.
    pub git_hooks: bool,
    /// `.git/config`: may name hooks paths, filters and credential helpers.
    pub git_config: bool,
    /// Untrusted project engine configuration (`.opencode`, `.codepuppy`).
    pub untrusted_config: bool,
}

impl WorkspaceCarveOuts {
    /// The write-denied targets this selection names inside `root`.
    pub fn targets(&self, root: &CanonicalDirectory) -> Vec<FenceTarget> {
        let base = root.as_str().trim_end_matches('/');
        let mut targets = Vec::new();
        if self.git_hooks {
            targets.push(FenceTarget::Subtree(format!("{base}/.git/hooks")));
        }
        if self.git_config {
            targets.push(FenceTarget::Entry(format!("{base}/.git/config")));
        }
        if self.untrusted_config {
            targets.push(FenceTarget::Subtree(format!("{base}/.opencode")));
            targets.push(FenceTarget::Subtree(format!("{base}/.codepuppy")));
        }
        targets
    }
}

/// Everything the Seatbelt profile of one fence revision is rendered from. Paths are real
/// (symlink-resolved) absolute paths: Seatbelt matches resolved paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FencePolicySpec {
    /// Granted project and folder roots.
    pub writable_roots: Vec<CanonicalDirectory>,
    /// What the tools of the user write outside of every project without a question, by real paths.
    pub free_places: Vec<OpenPlace>,
    /// Engine storage directories (data, cache, state) the fenced process writes.
    pub engine_storage: Vec<CanonicalDirectory>,
    /// The designated temporary scratch directory.
    pub scratch: CanonicalDirectory,
    /// Write-denied locations that win over every allowance, including inside writable roots.
    pub protected: Vec<FenceTarget>,
    /// The desktop's own data root: write-denied except the engine storage and scratch inside it.
    pub desktop_data_root: Option<CanonicalDirectory>,
    /// Read- and write-denied credential stores; rendered as the last file rules.
    pub credential_stores: Vec<FenceTarget>,
    /// Loopback port of the egress proxy: the only TCP/UDP destination. `None` denies all
    /// outbound IP traffic.
    pub loopback_egress_proxy_port: Option<u16>,
    /// Unix-domain sockets fenced processes may connect to.
    pub unix_sockets: Vec<String>,
    /// Lets office programs listen where they have to.
    pub office_sockets: Option<OfficeSockets>,
}

impl FencePolicySpec {
    /// What whoever runs in this fence writes, for whoever has to say so: every folder, its own among them, and the
    /// places beside them. What is protected stays closed in all of it.
    pub fn into_writes(self) -> (Vec<CanonicalDirectory>, Vec<OpenPlace>) {
        let own = self.engine_storage.into_iter().chain([self.scratch]);
        (self.writable_roots.into_iter().chain(own).collect(), self.free_places)
    }
}

/// Which input a compile error refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FenceField {
    WritableRoot,
    FreePlace,
    EngineStorage,
    Scratch,
    Protected,
    DesktopDataRoot,
    CredentialStore,
    UnixSocket,
    EgressProxyPort,
    OwnerOnlyPath,
    EnvironmentOverride,
    ActiveProcessLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FenceCompileError {
    #[error("{field:?}[{index}] is not an absolute POSIX path")]
    NotPosixAbsolute { field: FenceField, index: usize },
    #[error("{field:?}[{index}] has an empty, `.` or `..` segment or a trailing separator")]
    NotNormalized { field: FenceField, index: usize },
    #[error("{field:?}[{index}] contains a quote, backslash or control character a Seatbelt literal cannot carry")]
    UnsafeCharacter { field: FenceField, index: usize },
    #[error("{field:?}[{index}] would make the whole file system writable")]
    FileSystemRoot { field: FenceField, index: usize },
    #[error("{field:?} must be a positive value")]
    NotPositive { field: FenceField },
    #[error("{field:?}[{index}] is not an absolute Windows path")]
    NotWindowsAbsolute { field: FenceField, index: usize },
    #[error("{field:?}[{index}] is not a valid environment variable")]
    InvalidEnvironment { field: FenceField, index: usize },
}

/// A compiled Seatbelt profile. `revision` and `profile_digest` depend on the text only, so an
/// unchanged policy keeps its revision across compiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledSeatbeltProfile {
    pub text: String,
    pub revision: u64,
    pub profile_digest: Sha256Digest,
}

pub(crate) fn unsafe_character(character: char) -> bool {
    character == '"' || character == '\\' || character.is_control()
}

/// Validates an absolute, normalised POSIX path that a Seatbelt string literal can carry
/// verbatim. Seatbelt literals have no escape this compiler relies on: unsafe input is refused.
fn seatbelt_path(path: &str, field: FenceField, index: usize) -> Result<&str, FenceCompileError> {
    if path.chars().any(unsafe_character) {
        return Err(FenceCompileError::UnsafeCharacter { field, index });
    }
    let Some(body) = path.strip_prefix('/') else {
        return Err(FenceCompileError::NotPosixAbsolute { field, index });
    };
    if !body.is_empty() && body.split('/').any(|segment| segment.is_empty() || segment == "." || segment == "..") {
        return Err(FenceCompileError::NotNormalized { field, index });
    }
    Ok(path)
}

fn rooted_seatbelt_path(path: &str, field: FenceField, index: usize) -> Result<&str, FenceCompileError> {
    let path = seatbelt_path(path, field, index)?;
    if path == "/" {
        return Err(FenceCompileError::FileSystemRoot { field, index });
    }
    Ok(path)
}

fn directories<'a>(
    values: impl IntoIterator<Item = &'a CanonicalDirectory>,
    field: FenceField,
) -> Result<BTreeSet<&'a str>, FenceCompileError> {
    values.into_iter().enumerate().map(|(index, value)| rooted_seatbelt_path(value.as_str(), field, index)).collect()
}

fn targets(values: &[FenceTarget], field: FenceField) -> Result<BTreeSet<&FenceTarget>, FenceCompileError> {
    for (index, target) in values.iter().enumerate() {
        rooted_seatbelt_path(target.path(), field, index)?;
    }
    Ok(values.iter().collect())
}

fn target_rule(target: &FenceTarget) -> String {
    match target {
        FenceTarget::Subtree(path) => format!("(subpath \"{path}\")"),
        FenceTarget::Entry(path) => format!("(literal \"{path}\")"),
        FenceTarget::NamePrefix(path) => format!("(regex #\"^{}\")", regex_literal(path)),
    }
}

fn place_rule(place: &OpenPlace) -> String {
    match place {
        OpenPlace::Folder(path) => format!("(subpath \"{path}\")"),
        OpenPlace::File(path) => format!("(literal \"{path}\")"),
        OpenPlace::Entries(path) => format!("(regex #\"^{}/[^/]+$\")", regex_literal(path)),
        OpenPlace::NamePrefix(path) => format!("(regex #\"^{}[^/]\")", regex_literal(path)),
    }
}

/// `path` as an expression that matches itself only. A path has no backslash of its own
/// ([`seatbelt_path`]), so every one in the result is an escape.
fn regex_literal(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        if ".*+?^${}()|[]".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// Every ancestor directory of `path`, from its parent up to (excluding) `/`.
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    let mut current = path;
    std::iter::from_fn(move || {
        let parent = current.rfind('/').map(|at| &current[..at]).filter(|parent| !parent.is_empty())?;
        current = parent;
        Some(parent)
    })
}

/// Freezes the directory nodes above protected locations so a parent cannot be renamed away
/// with the protected content inside it. Creating entries in those directories is unaffected.
fn ancestor_block(paths: &BTreeSet<&str>) -> Option<String> {
    let nodes: BTreeSet<&str> = paths.iter().flat_map(|path| ancestors(path)).collect();
    if nodes.is_empty() {
        return None;
    }
    let rules: Vec<String> = nodes.iter().map(|node| format!("(literal \"{node}\")")).collect();
    Some(format!("(deny file-write* {})", rules.join(" ")))
}

/// Compiles `spec` into the Seatbelt profile every fenced child is started under.
///
/// Rule order carries the semantics (later rules win): the global write deny, the allow block,
/// the network clause, then the protected write-deny block, the frozen ancestor nodes and the
/// credential read/write deny. No allowance follows a deny block.
pub fn compile_seatbelt_profile(spec: &FencePolicySpec) -> Result<CompiledSeatbeltProfile, FenceCompileError> {
    let roots = directories(&spec.writable_roots, FenceField::WritableRoot)?;
    for (index, place) in spec.free_places.iter().enumerate() {
        rooted_seatbelt_path(place.path(), FenceField::FreePlace, index)?;
    }
    let free: BTreeSet<&OpenPlace> = spec.free_places.iter().collect();
    let storage = directories(&spec.engine_storage, FenceField::EngineStorage)?;
    let scratch = rooted_seatbelt_path(spec.scratch.as_str(), FenceField::Scratch, 0)?;
    let protected = targets(&spec.protected, FenceField::Protected)?;
    let credentials = targets(&spec.credential_stores, FenceField::CredentialStore)?;
    let data_root = spec
        .desktop_data_root
        .as_ref()
        .map(|root| rooted_seatbelt_path(root.as_str(), FenceField::DesktopDataRoot, 0))
        .transpose()?;
    let sockets: BTreeSet<&str> = spec
        .unix_sockets
        .iter()
        .enumerate()
        .map(|(index, socket)| rooted_seatbelt_path(socket, FenceField::UnixSocket, index))
        .collect::<Result<_, _>>()?;
    if spec.loopback_egress_proxy_port == Some(0) {
        return Err(FenceCompileError::NotPositive { field: FenceField::EgressProxyPort });
    }

    let mut lines: Vec<String> = vec![
        String::from("(version 1)"),
        String::from("(allow default)"),
        String::from("(deny file-write*)"),
        String::from("(allow file-write*"),
    ];
    lines.extend(roots.iter().map(|root| format!("  (subpath \"{root}\")")));
    lines.extend(free.iter().map(|place| format!("  {}", place_rule(place))));
    lines.extend(storage.iter().map(|directory| format!("  (subpath \"{directory}\")")));
    lines.push(format!("  (subpath \"{scratch}\")"));
    lines.push(String::from("  (literal \"/dev/null\") (literal \"/dev/stdout\") (literal \"/dev/stderr\")"));
    lines.push(String::from("  (literal \"/dev/tty\") (regex #\"^/dev/fd/\")"));
    lines.push(String::from("  (literal \"/dev/ptmx\") (regex #\"^/dev/ttys\"))"));

    // Network: everything denied (including DNS through its unix socket); the process may serve
    // on loopback, and reaches the outside only through the egress proxy.
    lines.push(String::from("(deny network*)"));
    lines.push(String::from("(allow network-bind (local ip \"localhost:*\"))"));
    lines.push(String::from("(allow network-inbound (local ip \"localhost:*\"))"));
    if let Some(port) = spec.loopback_egress_proxy_port {
        lines.push(format!("(allow network-outbound (remote ip \"localhost:{port}\"))"));
    }
    lines.extend(
        sockets
            .iter()
            .map(|socket| format!("(allow network-outbound (remote unix-socket (path-literal \"{socket}\")))")),
    );
    lines.extend(spec.office_sockets.iter().map(OfficeSockets::rules).collect::<Result<Vec<_>, _>>()?.concat());

    let mut denied_rules: Vec<String> = Vec::new();
    if let Some(root) = data_root {
        let mut rule = format!("(require-all (subpath \"{root}\")");
        for exempt in storage.iter().chain(std::iter::once(&scratch)) {
            rule.push_str(&format!(" (require-not (subpath \"{exempt}\"))"));
        }
        rule.push(')');
        denied_rules.push(rule);
    }
    denied_rules.extend(protected.iter().map(|target| target_rule(target)));
    if !denied_rules.is_empty() {
        lines.push(format!("(deny file-write*\n  {})", denied_rules.join("\n  ")));
    }
    let frozen: BTreeSet<&str> = protected.iter().map(|target| target.path()).chain(data_root).collect();
    lines.extend(ancestor_block(&frozen));

    if !credentials.is_empty() {
        let rules: Vec<String> = credentials.iter().map(|target| target_rule(target)).collect();
        lines.push(format!("(deny file-read* file-write*\n  {})", rules.join("\n  ")));
        let stores: BTreeSet<&str> = credentials.iter().map(|target| target.path()).collect();
        lines.extend(ancestor_block(&stores));
    }

    let mut text = lines.join("\n");
    text.push('\n');
    let profile_digest = sha256(text.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&profile_digest.as_bytes()[..8]);
    Ok(CompiledSeatbeltProfile { text, revision: u64::from_be_bytes(head), profile_digest })
}

/// Location of the Seatbelt launcher on macOS.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// A child invocation wrapped in a compiled profile. The profile travels as an argument, never
/// through a writable file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatbeltCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl SeatbeltCommand {
    pub fn new(profile: &CompiledSeatbeltProfile, program: &Path, args: &[OsString]) -> Self {
        let mut wrapped = vec![OsString::from("-p"), OsString::from(&profile.text), program.as_os_str().to_os_string()];
        wrapped.extend(args.iter().cloned());
        Self { program: PathBuf::from(SANDBOX_EXEC), args: wrapped }
    }

    /// A `std::process::Command` for this invocation (environment and stdio are the caller's).
    pub fn to_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args);
        command
    }
}

/// Windows Job Object basic limit flags (`JOBOBJECT_BASIC_LIMIT_INFORMATION.LimitFlags`).
pub mod job_limit {
    pub const ACTIVE_PROCESS: u32 = 0x0000_0008;
    pub const BREAKAWAY_OK: u32 = 0x0000_0800;
    pub const SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
    pub const KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
}

/// Windows Job Object UI restriction classes (`JOBOBJECT_BASIC_UI_RESTRICTIONS.UIRestrictionsClass`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct UiRestrictions(u32);

impl UiRestrictions {
    pub const NONE: Self = Self(0);
    pub const HANDLES: Self = Self(0x0001);
    pub const READ_CLIPBOARD: Self = Self(0x0002);
    pub const WRITE_CLIPBOARD: Self = Self(0x0004);
    pub const SYSTEM_PARAMETERS: Self = Self(0x0008);
    pub const DISPLAY_SETTINGS: Self = Self(0x0010);
    pub const GLOBAL_ATOMS: Self = Self(0x0020);
    pub const DESKTOP: Self = Self(0x0040);
    pub const EXIT_WINDOWS: Self = Self(0x0080);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// Inputs of the Windows fence. Which restrictions apply is the policy owner's choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsFenceInput {
    /// Maximum simultaneously active processes in the job; `None` leaves it unlimited.
    pub active_process_limit: Option<u32>,
    pub ui_restrictions: UiRestrictions,
    /// The environment the child would otherwise inherit.
    pub inherited_environment: Vec<(OsString, OsString)>,
    /// Variable names (case-insensitive) the child may inherit.
    pub environment_allowlist: Vec<String>,
    /// Variables set for the child after filtering (for example the proxy variables).
    pub environment_overrides: Vec<(OsString, OsString)>,
    /// Files and directories restricted to the owner before the child starts.
    pub owner_only_paths: Vec<PathBuf>,
}

/// The Windows counterpart of a compiled Seatbelt profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsFenceSpec {
    /// Job limit flags: always kill-on-close, never breakaway.
    pub job_limit_flags: u32,
    /// Active process limit; meaningful only when `job_limit_flags` carries `ACTIVE_PROCESS`.
    pub active_process_limit: u32,
    pub ui_restrictions: UiRestrictions,
    /// The child's whole environment, sorted by upper-cased name.
    pub environment: Vec<(OsString, OsString)>,
    /// One `icacls` argument list per owner-only path.
    pub owner_only_acl_commands: Vec<Vec<OsString>>,
}

fn windows_absolute(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    match bytes {
        [drive, b':', separator, ..] => drive.is_ascii_alphabetic() && (*separator == b'\\' || *separator == b'/'),
        [b'\\', b'\\', rest @ ..] => !rest.is_empty(),
        _ => false,
    }
}

fn environment_name(name: &OsString) -> Option<String> {
    let text = name.to_str()?;
    let valid = !text.is_empty() && !text.contains('=') && !text.chars().any(char::is_control);
    valid.then(|| text.to_ascii_uppercase())
}

/// Builds the Windows fence specification: a kill-on-close job without breakaway, the
/// allowlisted environment plus overrides, and owner-only ACL commands.
pub fn build_windows_fence(input: &WindowsFenceInput) -> Result<WindowsFenceSpec, FenceCompileError> {
    let mut job_limit_flags = job_limit::KILL_ON_JOB_CLOSE;
    let mut active_process_limit = 0;
    if let Some(limit) = input.active_process_limit {
        if limit == 0 {
            return Err(FenceCompileError::NotPositive { field: FenceField::ActiveProcessLimit });
        }
        job_limit_flags |= job_limit::ACTIVE_PROCESS;
        active_process_limit = limit;
    }

    let allowed: BTreeSet<String> = input.environment_allowlist.iter().map(|name| name.to_ascii_uppercase()).collect();
    let mut environment: std::collections::BTreeMap<String, (OsString, OsString)> = std::collections::BTreeMap::new();
    for (name, value) in &input.inherited_environment {
        if let Some(key) = environment_name(name).filter(|key| allowed.contains(key)) {
            environment.insert(key, (name.clone(), value.clone()));
        }
    }
    for (index, (name, value)) in input.environment_overrides.iter().enumerate() {
        let key = environment_name(name)
            .filter(|_| !value.to_string_lossy().contains('\0'))
            .ok_or(FenceCompileError::InvalidEnvironment { field: FenceField::EnvironmentOverride, index })?;
        environment.insert(key, (name.clone(), value.clone()));
    }

    let owner_only_acl_commands = input
        .owner_only_paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            if windows_absolute(path) {
                Ok(windows_owner_only_acl_args(path))
            } else {
                Err(FenceCompileError::NotWindowsAbsolute { field: FenceField::OwnerOnlyPath, index })
            }
        })
        .collect::<Result<_, _>>()?;

    Ok(WindowsFenceSpec {
        job_limit_flags,
        active_process_limit,
        ui_restrictions: input.ui_restrictions,
        environment: environment.into_values().collect(),
        owner_only_acl_commands,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn dir(path: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(path).unwrap()
    }

    fn spec() -> FencePolicySpec {
        FencePolicySpec {
            writable_roots: vec![dir("/Users/a/work/repo")],
            free_places: Vec::new(),
            engine_storage: vec![dir("/Users/a/Library/Application Support/U/engine-data")],
            scratch: dir("/private/tmp/cp-scratch"),
            protected: WorkspaceCarveOuts { git_hooks: true, git_config: true, untrusted_config: true }
                .targets(&dir("/Users/a/work/repo")),
            desktop_data_root: Some(dir("/Users/a/Library/Application Support/U")),
            credential_stores: vec![FenceTarget::Subtree(String::from("/Users/a/Library/Application Support/U/creds"))],
            loopback_egress_proxy_port: Some(47011),
            unix_sockets: vec![],
            office_sockets: None,
        }
    }

    fn position(text: &str, needle: &str) -> usize {
        text.find(needle).unwrap_or_else(|| panic!("missing {needle:?} in\n{text}"))
    }

    /// What the engine is told of where it may write is what its profile opens, no more and no less.
    #[test]
    fn a_fence_says_every_place_its_profile_opens() {
        let mut input = spec();
        input.writable_roots.push(dir("/private/tmp"));
        input.free_places = vec![OpenPlace::Folder("/Users/a/.npm".into()), OpenPlace::File("/Users/a/.npmrc".into())];
        let text = compile_seatbelt_profile(&input).unwrap().text;
        let open = &text[position(&text, "(allow file-write*\n")..position(&text, "  (literal \"/dev/null\")")];
        let mut opened: Vec<_> = open.lines().skip(1).map(|line| line.trim().to_owned()).collect();
        let (writable, free) = input.into_writes();
        let folders = writable.iter().map(|folder| format!("(subpath \"{}\")", folder.as_str()));
        let mut said: Vec<_> = folders.chain(free.iter().map(place_rule)).collect();
        opened.sort_unstable();
        said.sort_unstable();
        assert_eq!(said, opened);
    }

    #[test]
    fn injection_attempts_in_any_path_are_refused() {
        for bad in ["/Users/a/re\"po", "/Users/a/re\\po", "/Users/a/re\") (allow default) (literal \"x"] {
            let mut input = spec();
            input.writable_roots = vec![dir(bad)];
            assert_eq!(
                compile_seatbelt_profile(&input),
                Err(FenceCompileError::UnsafeCharacter { field: FenceField::WritableRoot, index: 0 }),
                "{bad:?}"
            );
        }
        // Control characters cannot even form a CanonicalDirectory; the free-form targets check them.
        for bad in ["/a/re\u{0}po", "/a/re\u{7f}po", "/a/re\u{85}po", "/a/re\rpo"] {
            let mut input = spec();
            input.credential_stores = vec![FenceTarget::Entry(String::from(bad))];
            assert_eq!(
                compile_seatbelt_profile(&input),
                Err(FenceCompileError::UnsafeCharacter { field: FenceField::CredentialStore, index: 0 }),
                "{bad:?}"
            );
        }
        let mut input = spec();
        input.unix_sockets = vec![String::from("/tmp/a\")) (allow file-write* (subpath \"/")];
        assert_eq!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::UnsafeCharacter { field: FenceField::UnixSocket, index: 0 })
        );
        let mut input = spec();
        input.protected.push(FenceTarget::Entry(String::from("/a/b\n(allow default)")));
        assert!(matches!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::UnsafeCharacter { field: FenceField::Protected, .. })
        ));
        let mut input = spec();
        input.credential_stores = vec![FenceTarget::Subtree(String::from("relative/creds"))];
        assert_eq!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::NotPosixAbsolute { field: FenceField::CredentialStore, index: 0 })
        );
        let mut input = spec();
        input.protected = vec![FenceTarget::Subtree(String::from("/a/../etc"))];
        assert_eq!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::NotNormalized { field: FenceField::Protected, index: 0 })
        );
    }

    #[test]
    fn the_file_system_root_and_windows_paths_are_never_writable_roots() {
        let mut input = spec();
        input.writable_roots = vec![dir("/Users/a"), dir("/")];
        let error = compile_seatbelt_profile(&input).unwrap_err();
        assert!(matches!(error, FenceCompileError::FileSystemRoot { field: FenceField::WritableRoot, .. }));
        input.writable_roots = vec![dir("C:/work/repo")];
        assert!(matches!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::NotPosixAbsolute { field: FenceField::WritableRoot, .. })
        ));
    }

    #[test]
    fn carve_outs_inside_a_writable_root_are_denied_after_every_allowance() {
        let profile = compile_seatbelt_profile(&spec()).unwrap();
        let text = &profile.text;
        let allow = position(text, "(subpath \"/Users/a/work/repo\")");
        let deny = position(text, "(deny file-write*\n");
        let hooks = position(text, "(subpath \"/Users/a/work/repo/.git/hooks\")");
        assert!(allow < deny && deny < hooks, "{text}");
        position(text, "(literal \"/Users/a/work/repo/.git/config\")");
        position(text, "(subpath \"/Users/a/work/repo/.opencode\")");
        position(text, "(subpath \"/Users/a/work/repo/.codepuppy\")");
        // The data root is denied except the engine storage and scratch inside it.
        position(
            text,
            "(require-all (subpath \"/Users/a/Library/Application Support/U\") \
             (require-not (subpath \"/Users/a/Library/Application Support/U/engine-data\")) \
             (require-not (subpath \"/private/tmp/cp-scratch\")))",
        );
        // Ancestors of protected locations are frozen; credentials come last, read and write.
        position(text, "(literal \"/Users/a/work/repo/.git\")");
        let credentials = position(
            text,
            "(deny file-read* file-write*\n  (subpath \"/Users/a/Library/Application Support/U/creds\"))",
        );
        assert!(hooks < credentials);
        let last_allow = text.rfind("(allow ").unwrap();
        assert!(last_allow < deny, "no allowance may follow a deny block");
        // The default carve-outs protect nothing.
        assert!(WorkspaceCarveOuts::default().targets(&dir("/r")).is_empty());
    }

    #[test]
    fn a_name_prefix_is_denied_with_everything_appended_to_it_and_matches_only_itself() {
        let mut input = spec();
        input.protected = vec![FenceTarget::NamePrefix(String::from("/Users/j.doe (1)/.zcompdump"))];
        let text = compile_seatbelt_profile(&input).unwrap().text;
        position(&text, r#"(regex #"^/Users/j\.doe \(1\)/\.zcompdump")"#);
        // The home it lies in keeps its name.
        position(&text, "(literal \"/Users/j.doe (1)\")");
        for bad in ["/Users/a/\"x", "/Users/a/\\x"] {
            input.protected = vec![FenceTarget::NamePrefix(String::from(bad))];
            let refused = Err(FenceCompileError::UnsafeCharacter { field: FenceField::Protected, index: 0 });
            assert_eq!(compile_seatbelt_profile(&input), refused, "{bad:?}");
        }
    }

    #[test]
    fn the_network_clause_admits_only_the_loopback_proxy_and_policy_sockets() {
        let profile = compile_seatbelt_profile(&spec()).unwrap();
        let outbound: Vec<&str> = profile.text.lines().filter(|line| line.contains("network-outbound")).collect();
        assert_eq!(outbound, ["(allow network-outbound (remote ip \"localhost:47011\"))"]);
        assert!(profile.text.contains("(deny network*)"));

        let mut input = spec();
        input.loopback_egress_proxy_port = None;
        input.unix_sockets = vec![String::from("/private/var/run/mDNSResponder")];
        let closed = compile_seatbelt_profile(&input).unwrap();
        let outbound: Vec<&str> = closed.text.lines().filter(|line| line.contains("network-outbound")).collect();
        assert_eq!(
            outbound,
            ["(allow network-outbound (remote unix-socket (path-literal \"/private/var/run/mDNSResponder\")))"]
        );

        input.loopback_egress_proxy_port = Some(0);
        assert_eq!(
            compile_seatbelt_profile(&input),
            Err(FenceCompileError::NotPositive { field: FenceField::EgressProxyPort })
        );
    }

    #[test]
    fn the_digest_and_revision_are_deterministic_and_track_the_text() {
        let first = compile_seatbelt_profile(&spec()).unwrap();
        let mut reordered = spec();
        reordered.writable_roots = vec![dir("/Users/a/other"), dir("/Users/a/work/repo")];
        reordered.protected.reverse();
        let mut same = spec();
        same.writable_roots = vec![dir("/Users/a/work/repo"), dir("/Users/a/other"), dir("/Users/a/work/repo")];
        let second = compile_seatbelt_profile(&reordered).unwrap();
        let third = compile_seatbelt_profile(&same).unwrap();
        assert_eq!(second, third, "order and duplicates do not change the profile");
        assert_ne!(first.profile_digest, second.profile_digest);
        assert_eq!(first.profile_digest, sha256(first.text.as_bytes()));
        assert_eq!(first, compile_seatbelt_profile(&spec()).unwrap());
        let mut head = [0u8; 8];
        head.copy_from_slice(&first.profile_digest.as_bytes()[..8]);
        assert_eq!(first.revision, u64::from_be_bytes(head));
    }

    #[test]
    fn the_seatbelt_command_passes_the_profile_as_an_argument() {
        let profile = compile_seatbelt_profile(&spec()).unwrap();
        let command =
            SeatbeltCommand::new(&profile, Path::new("/bin/sh"), &[OsString::from("-c"), OsString::from("true")]);
        assert_eq!(command.program, PathBuf::from(SANDBOX_EXEC));
        assert_eq!(command.args[0], OsString::from("-p"));
        assert_eq!(command.args[1], OsString::from(&profile.text));
        assert_eq!(&command.args[2..], [OsString::from("/bin/sh"), OsString::from("-c"), OsString::from("true")]);
    }

    #[test]
    fn the_windows_job_kills_on_close_never_breaks_away_and_limits_processes_on_request() {
        let spec = build_windows_fence(&WindowsFenceInput::default()).unwrap();
        assert_eq!(spec.job_limit_flags, job_limit::KILL_ON_JOB_CLOSE);
        assert_eq!(spec.ui_restrictions, UiRestrictions::NONE);
        let input = WindowsFenceInput {
            active_process_limit: Some(64),
            ui_restrictions: UiRestrictions::DESKTOP.union(UiRestrictions::EXIT_WINDOWS),
            ..WindowsFenceInput::default()
        };
        let spec = build_windows_fence(&input).unwrap();
        assert_eq!(spec.job_limit_flags, job_limit::KILL_ON_JOB_CLOSE | job_limit::ACTIVE_PROCESS);
        assert_eq!(spec.job_limit_flags & (job_limit::BREAKAWAY_OK | job_limit::SILENT_BREAKAWAY_OK), 0);
        assert_eq!(spec.active_process_limit, 64);
        assert!(spec.ui_restrictions.contains(UiRestrictions::DESKTOP));
        assert_eq!(spec.ui_restrictions.bits(), 0x00c0);
        let zero = WindowsFenceInput { active_process_limit: Some(0), ..WindowsFenceInput::default() };
        assert_eq!(
            build_windows_fence(&zero),
            Err(FenceCompileError::NotPositive { field: FenceField::ActiveProcessLimit })
        );
    }

    #[test]
    fn the_windows_environment_keeps_only_allowlisted_names_and_applies_overrides() {
        let pair = |name: &str, value: &str| (OsString::from(name), OsString::from(value));
        let input = WindowsFenceInput {
            inherited_environment: vec![
                pair("Path", "C:\\Windows"),
                pair("SystemRoot", "C:\\Windows"),
                pair("AWS_SECRET_ACCESS_KEY", "leak"),
                pair("=C:", "C:\\"),
                pair("https_proxy", "http://elsewhere"),
            ],
            environment_allowlist: vec![String::from("PATH"), String::from("systemroot"), String::from("HTTPS_PROXY")],
            environment_overrides: vec![pair("HTTPS_PROXY", "http://127.0.0.1:47011")],
            ..WindowsFenceInput::default()
        };
        let spec = build_windows_fence(&input).unwrap();
        assert_eq!(
            spec.environment,
            vec![
                pair("HTTPS_PROXY", "http://127.0.0.1:47011"),
                pair("Path", "C:\\Windows"),
                pair("SystemRoot", "C:\\Windows"),
            ]
        );
        let bad = WindowsFenceInput { environment_overrides: vec![pair("A=B", "x")], ..WindowsFenceInput::default() };
        assert_eq!(
            build_windows_fence(&bad),
            Err(FenceCompileError::InvalidEnvironment { field: FenceField::EnvironmentOverride, index: 0 })
        );
    }

    #[test]
    fn owner_only_acl_commands_cover_every_path_and_refuse_relative_ones() {
        let input = WindowsFenceInput {
            owner_only_paths: vec![
                PathBuf::from("C:\\Users\\a\\AppData\\Roaming\\U\\creds"),
                PathBuf::from("\\\\srv\\share\\x"),
            ],
            ..WindowsFenceInput::default()
        };
        let spec = build_windows_fence(&input).unwrap();
        assert_eq!(spec.owner_only_acl_commands.len(), 2);
        assert_eq!(
            spec.owner_only_acl_commands[0],
            windows_owner_only_acl_args(Path::new("C:\\Users\\a\\AppData\\Roaming\\U\\creds"))
        );
        let relative =
            WindowsFenceInput { owner_only_paths: vec![PathBuf::from("creds")], ..WindowsFenceInput::default() };
        assert_eq!(
            build_windows_fence(&relative),
            Err(FenceCompileError::NotWindowsAbsolute { field: FenceField::OwnerOnlyPath, index: 0 })
        );
    }
}

/// Runs compiled profiles under the real Seatbelt on macOS (I-tier).
#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod seatbelt_integration {
    use std::net::TcpListener;
    use std::process::{Command, Stdio};

    use codepuppy_permissions::protected::ProtectedRoots;

    use super::*;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let base = std::env::temp_dir().join(format!("cp-fence-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        Scratch(std::fs::canonicalize(&base).unwrap())
    }

    fn canonical(path: &Path) -> CanonicalDirectory {
        CanonicalDirectory::new(path.to_string_lossy().into_owned()).unwrap()
    }

    fn sandbox_exec_available() -> bool {
        Command::new(SANDBOX_EXEC)
            .args(["-p", "(version 1)\n(allow default)\n", "/usr/bin/true"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn run(profile: &CompiledSeatbeltProfile, script: &str) -> bool {
        SeatbeltCommand::new(profile, Path::new("/bin/sh"), &[OsString::from("-c"), OsString::from(script)])
            .to_command()
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn the_kernel_enforces_the_allow_block_carve_outs_data_root_and_credentials() {
        assert!(
            sandbox_exec_available(),
            "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
        );
        let base = scratch("files");
        let repo = base.0.join("repo");
        let data_root = base.0.join("U");
        let engine = data_root.join("engine-data");
        let creds = data_root.join("creds");
        let tmp = base.0.join("tmp");
        let outside = base.0.join("outside");
        for directory in [&repo.join(".git").join("hooks"), &engine, &creds, &tmp, &outside] {
            std::fs::create_dir_all(directory).unwrap();
        }
        std::fs::write(creds.join("token"), "secret").unwrap();
        // Right in the data root, as the file in which the user writes connectors by hand.
        let by_hand = data_root.join("config-copy");
        std::fs::write(&by_hand, "{}").unwrap();
        let spec = FencePolicySpec {
            writable_roots: vec![canonical(&repo)],
            free_places: Vec::new(),
            engine_storage: vec![canonical(&engine)],
            scratch: canonical(&tmp),
            protected: WorkspaceCarveOuts { git_hooks: true, ..WorkspaceCarveOuts::default() }
                .targets(&canonical(&repo)),
            desktop_data_root: Some(canonical(&data_root)),
            credential_stores: vec![FenceTarget::Subtree(creds.to_string_lossy().into_owned())],
            loopback_egress_proxy_port: Some(1),
            unix_sockets: vec![],
            office_sockets: None,
        };
        let profile = compile_seatbelt_profile(&spec).unwrap();
        let touch = |path: &Path| format!("echo x > '{}'", path.display());
        assert!(run(&profile, &touch(&repo.join("a.txt"))), "workspace write");
        assert!(run(&profile, &touch(&engine.join("db"))), "engine storage inside the data root");
        assert!(run(&profile, &touch(&tmp.join("t"))), "scratch");
        assert!(
            !run(&profile, &touch(&repo.join(".git").join("hooks").join("pre-commit"))),
            "carve-out inside the root"
        );
        assert!(!run(&profile, &touch(&data_root.join("settings-copy"))), "data root outside engine storage");
        assert!(!run(&profile, &touch(&by_hand)), "the user's own file");
        // By another name, in a folder where one may write, it could be changed.
        let link = |from: &Path, to: &str| format!("ln '{}' '{}'", from.display(), repo.join(to).display());
        let links = format!("{} && ! {}", link(&repo.join("a.txt"), "b.txt"), link(&by_hand, "by-hand"));
        assert!(run(&profile, &links), "a second name for a file of the workspace, and none for that of the user");
        assert!(!run(&profile, &touch(&outside.join("o"))), "outside every allowance");
        assert!(!run(&profile, &format!("cat '{}'", creds.join("token").display())), "credential read");
        assert!(
            !run(&profile, &format!("mv '{}' '{}'", repo.join(".git").display(), repo.join("moved").display())),
            "frozen ancestor"
        );
        assert!(!repo.join(".git").join("hooks").join("pre-commit").exists());
        assert!(!outside.join("o").exists());
    }

    /// An office program in the fence listens where it looks for another one, and at nothing else. What the user's
    /// own one listens at is not taken from it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn the_kernel_lets_an_office_program_listen_but_not_in_place_of_the_users_own() {
        assert!(
            sandbox_exec_available(),
            "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
        );
        let base = scratch("office");
        let sockets = OfficeSockets::of(&base.0, &base.0).unwrap();
        let spec = |office_sockets| FencePolicySpec {
            writable_roots: vec![CanonicalDirectory::new("/private/tmp").unwrap()],
            free_places: Vec::new(),
            engine_storage: Vec::new(),
            scratch: canonical(&base.0),
            protected: Vec::new(),
            desktop_data_root: None,
            credential_stores: Vec::new(),
            loopback_egress_proxy_port: None,
            unix_sockets: vec![],
            office_sockets,
        };
        let rules = sockets.rules().unwrap();
        let own = rules[2].split('"').nth(1).unwrap().to_owned();
        let another = format!("/private/tmp/OSL_PIPE_{}_SingleOfficeIPC_{:x}", sockets.user, std::process::id());
        let other = format!("{another}-other");
        let profile = compile_seatbelt_profile(&spec(Some(sockets))).unwrap();
        let closed = compile_seatbelt_profile(&spec(None)).unwrap();
        // The file stays when the program ends, like that of one that runs.
        let listens = |profile: &CompiledSeatbeltProfile, at: &str| {
            let program =
                "socket(S, AF_UNIX, SOCK_STREAM, 0) && bind(S, sockaddr_un($ARGV[0])) && listen(S, 1) || exit 1";
            let script = format!("/usr/bin/perl -MSocket -e '{program}' '{at}'");
            let listens = run(profile, &script);
            assert_eq!(std::fs::remove_file(at).is_ok(), listens, "{at}");
            listens
        };
        assert!(listens(&profile, &another));
        assert!(!listens(&closed, &another), "it is this rule that lets it");
        assert!(!listens(&profile, &own) && !listens(&profile, &other));
        std::fs::write(&own, "").unwrap();
        let removed = run(&profile, &format!("rm '{own}'"));
        std::fs::remove_file(&own).unwrap();
        assert!(!removed, "the one of the user stays");
    }

    /// The whole home is granted. What the list names stays closed in it, everything beside it opens,
    /// and each location that is taken off the list can be written: it is the list that closes it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn the_kernel_keeps_what_the_list_names_closed_in_a_home_that_is_granted() {
        assert!(
            sandbox_exec_available(),
            "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
        );
        let base = scratch("listed");
        let home = base.0.join("home");
        let data_root = home.join("Library/U");
        let storage = data_root.join("opencode/data");
        let policy = storage.join("opencode/codepuppy-tool-policy");
        for folder in [&policy, &base.0.join("tmp")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let configuration = ["state/global", "opencode/data/opencode/codepuppy-tool-policy"];
        let list = ProtectedRoots::new(vec![canonical(&data_root)])
            .with_stores(&configuration, &["keys", "runtimes/tokens"])
            .with_home(&canonical(&home));
        let listed = || list.configuration().iter().chain(list.credentials());
        for location in listed() {
            let folder = match location {
                ProtectedLocation::Subtree(path) => Path::new(path),
                ProtectedLocation::Entry(path) | ProtectedLocation::NamePrefix(path) => {
                    Path::new(path).parent().unwrap()
                }
            };
            std::fs::create_dir_all(folder).unwrap();
        }
        let inside = |location: &ProtectedLocation| match location {
            ProtectedLocation::Subtree(path) => Path::new(path).join("x"),
            ProtectedLocation::Entry(path) => PathBuf::from(path),
            ProtectedLocation::NamePrefix(path) => PathBuf::from(format!("{path}-x")),
        };
        let spec = |protected: Vec<FenceTarget>, credential_stores: Vec<FenceTarget>, data_root| FencePolicySpec {
            writable_roots: vec![canonical(&home)],
            free_places: Vec::new(),
            engine_storage: vec![canonical(&storage)],
            scratch: canonical(&base.0.join("tmp")),
            protected,
            desktop_data_root: data_root,
            credential_stores,
            loopback_egress_proxy_port: None,
            unix_sockets: vec![],
            office_sockets: None,
        };
        let all = |of: &[ProtectedLocation]| of.iter().map(FenceTarget::from).collect::<Vec<_>>();
        let (configuration, stores) = (all(list.configuration()), all(list.credentials()));
        let fenced = spec(configuration.clone(), stores.clone(), Some(canonical(&data_root)));
        let profile = compile_seatbelt_profile(&fenced).unwrap();
        let touch = |path: &Path| format!("echo x > '{}'", path.display());

        for open in ["notes.md", ".config/other", ".zsh_history", ".zshrc", ".zcompdum", "opencode.json5"] {
            assert!(run(&profile, &touch(&home.join(open))), "{open}");
        }
        assert!(run(&profile, &touch(&storage.join("opencode/own.db"))), "the engine's own storage");
        let closed = [
            ".config/opencode/opencode.json",
            ".opencode/x",
            "opencode.json",
            "opencode.jsonc",
            ".zsh_sessions/x",
            ".zcompdump",
            ".zcompdump-mac-5.9.zwc",
            "Library/U/anything.json",
            "Library/U/opencode/data/opencode/codepuppy-tool-policy/x.json",
        ];
        for path in closed.map(|path| home.join(path)).into_iter().chain(listed().map(inside)) {
            assert!(!run(&profile, &touch(&path)), "{path:?}");
            assert!(!path.exists(), "{path:?}");
        }
        for moved in [".config", ".opencode", "Library/U", "Library/U/opencode/data/opencode"] {
            let (from, to) = (home.join(moved), home.join("moved"));
            assert!(!run(&profile, &format!("mv '{}' '{}'", from.display(), to.display())), "{moved}");
        }

        // The control arm: without its own entry each of them is as open as what is around it.
        for location in list.configuration() {
            let mut rest = configuration.clone();
            rest.retain(|target| *target != FenceTarget::from(location));
            assert_eq!(rest.len(), configuration.len() - 1);
            let profile = compile_seatbelt_profile(&spec(rest, stores.clone(), None)).unwrap();
            let inside = inside(location);
            assert!(run(&profile, &format!("mkdir -p \"$(dirname '{0}')\"; {1}", inside.display(), touch(&inside))));
            std::fs::remove_file(&inside).unwrap();
        }
        for location in list.credentials() {
            let secret = Path::new(location.path()).join("token");
            std::fs::write(&secret, "secret").unwrap();
            let read = format!("cat '{}'", secret.display());
            assert!(!run(&profile, &read), "{location:?}");
            assert!(!run(&profile, &format!("ls '{}'", location.path())), "{location:?}");
            let mut rest = stores.clone();
            rest.retain(|target| *target != FenceTarget::from(location));
            let profile = compile_seatbelt_profile(&spec(configuration.clone(), rest, None)).unwrap();
            assert!(run(&profile, &read) && run(&profile, &touch(&secret)), "{location:?}");
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn the_kernel_admits_only_the_loopback_egress_proxy_port() {
        assert!(
            sandbox_exec_available(),
            "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
        );
        let base = scratch("net");
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_port = proxy.local_addr().unwrap().port();
        let other_port = other.local_addr().unwrap().port();
        let spec = FencePolicySpec {
            writable_roots: vec![],
            free_places: Vec::new(),
            engine_storage: vec![],
            scratch: canonical(&base.0),
            protected: vec![],
            desktop_data_root: None,
            credential_stores: vec![],
            loopback_egress_proxy_port: Some(proxy_port),
            unix_sockets: vec![],
            office_sockets: None,
        };
        let profile = compile_seatbelt_profile(&spec).unwrap();
        let probe = |port: u16| format!("/usr/bin/nc -z -G 2 127.0.0.1 {port}");
        assert!(run(&profile, &probe(proxy_port)), "the proxy port is reachable");
        assert!(!run(&profile, &probe(other_port)), "any other loopback port is refused");
        drop((proxy, other));
    }
}
