//! Workspace and project identity (design §4.2, `workspace-identity`).
//!
//! A request names a directory as the user or a server spelled it. Host directories are first
//! resolved by the adapter (`realpath`, so two symlinks to one folder converge); WSL directories
//! keep their distribution, so `/home/u/app` in Ubuntu and in Debian are never the same project.
//! The project identity is a pure digest of the file-system namespace and the folded directory.

use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, ProjectId, ServerEndpoint, ServerOwner};
use codepuppy_contracts::storage::StorageFailure;

use crate::sha256::sha256;

/// Longest accepted WSL distribution name, in bytes.
pub const MAX_DISTRO_BYTES: usize = 128;

/// Why a directory request has no identity.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
    #[error("the directory could not be resolved: {0}")]
    Unresolvable(StorageFailure),
    #[error("the directory is not a normalised absolute path")]
    NotCanonical(IdError),
    #[error("the WSL path does not name a distribution")]
    MissingDistro,
    #[error("the WSL distribution name is not usable")]
    InvalidDistro,
    #[error("the path names a different WSL distribution than its server")]
    DistroMismatch,
    #[error("an external server request does not name the server's endpoint")]
    MissingEndpoint,
}

/// Resolution the adapter performs on the host file system.
pub trait WorkspaceFsPorts: Send + Sync {
    /// The real path of an existing host directory, symlinks resolved.
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure>;
}

/// Identity options of the host volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdentityOptions {
    /// The host volume compares names case-insensitively (default macOS and Windows volumes):
    /// `/Users/A/Repo` and `/users/a/repo` are one directory there.
    pub case_insensitive: bool,
}

/// File-system namespace of a directory: the host, or one WSL distribution.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PathNamespace {
    Host,
    /// Distribution names compare case-insensitively, as Windows resolves them.
    Wsl {
        distro_key: String,
    },
}

/// A directory inside one WSL distribution.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WslLocation {
    pub distro: String,
    pub linux_path: CanonicalDirectory,
}

fn validate_distro(distro: &str) -> Result<(), IdentityError> {
    let usable = !distro.is_empty()
        && distro.len() <= MAX_DISTRO_BYTES
        && distro.trim() == distro
        && !distro.chars().any(|c| c.is_control() || c == '/' || c == '\\');
    if usable { Ok(()) } else { Err(IdentityError::InvalidDistro) }
}

/// Lexically normalises an absolute Linux path: repeated and `.` segments drop, `..` refuses.
fn linux_path(segments: &[&str]) -> Result<CanonicalDirectory, IdentityError> {
    let kept: Vec<&str> = segments.iter().copied().filter(|segment| !segment.is_empty() && *segment != ".").collect();
    CanonicalDirectory::new(format!("/{}", kept.join("/"))).map_err(IdentityError::NotCanonical)
}

/// Parses `\\wsl$\<distro>\...` or `\\wsl.localhost\<distro>\...` (either slash direction).
/// `Ok(None)` when the path is not a WSL share path at all.
pub fn parse_wsl_unc(raw: &str) -> Result<Option<WslLocation>, IdentityError> {
    let normalized = raw.trim().replace('\\', "/");
    let Some(share) = normalized.strip_prefix("//") else { return Ok(None) };
    let (host, rest) = share.split_once('/').unwrap_or((share, ""));
    if !host.eq_ignore_ascii_case("wsl$") && !host.eq_ignore_ascii_case("wsl.localhost") {
        return Ok(None);
    }
    let mut segments = rest.split('/');
    let distro = segments.next().filter(|distro| !distro.is_empty()).ok_or(IdentityError::MissingDistro)?;
    validate_distro(distro)?;
    let remaining: Vec<&str> = segments.collect();
    Ok(Some(WslLocation { distro: distro.to_owned(), linux_path: linux_path(&remaining)? }))
}

/// The host share path of a WSL directory, in the `\\wsl.localhost\<distro>\...` form.
pub fn wsl_unc_path(location: &WslLocation) -> String {
    let tail = location.linux_path.as_str().trim_start_matches('/').replace('/', "\\");
    if tail.is_empty() {
        format!("\\\\wsl.localhost\\{}", location.distro)
    } else {
        format!("\\\\wsl.localhost\\{}\\{tail}", location.distro)
    }
}

/// The path of the folder the user `typed`, `~` for their `home` included. One that begins nowhere names no folder:
/// where the application itself runs is nothing the user sees.
pub fn typed_directory(typed: &str, home: Option<&Path>) -> Result<String, IdentityError> {
    let below_home = typed.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
    let path = match below_home.zip(home) {
        Some((rest, home)) => home.join(rest.trim_start_matches(['/', '\\'])).to_string_lossy().into_owned(),
        None => typed.to_owned(),
    };
    let is_absolute = Path::new(&path).is_absolute();
    if is_absolute { Ok(path) } else { Err(IdentityError::Unresolvable(StorageFailure::NotAFile)) }
}

/// A directory request as a server or the user spelled it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryRequest {
    /// The server the workspace opens on.
    pub owner: ServerOwner,
    /// The server's endpoint; an external server is told apart from another only by it.
    pub endpoint: Option<ServerEndpoint>,
    pub raw: String,
}

/// The server a workspace is open on, compared the way connections are: every managed server is
/// one target, external servers differ by endpoint, and WSL servers by distribution name with its
/// letter case folded (Windows resolves `Ubuntu` and `ubuntu` to one distribution).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerTarget {
    Managed,
    External(ServerEndpoint),
    Wsl { distro_key: String },
}

impl ServerTarget {
    fn of(owner: &ServerOwner, endpoint: Option<&ServerEndpoint>) -> Result<ServerTarget, IdentityError> {
        Ok(match owner {
            ServerOwner::Managed => ServerTarget::Managed,
            ServerOwner::External => ServerTarget::External(endpoint.cloned().ok_or(IdentityError::MissingEndpoint)?),
            ServerOwner::Wsl { distro } => ServerTarget::Wsl { distro_key: distro.to_ascii_lowercase() },
        })
    }
}

/// The comparison key of a resolved directory: namespace plus folded path.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DirectoryKey {
    pub namespace: PathNamespace,
    pub folded: String,
}

/// A resolved directory with everything identity needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceLocation {
    /// The server as the request spelled it, kept for display.
    pub owner: ServerOwner,
    /// The server as workspaces are told apart.
    pub server: ServerTarget,
    /// The directory as resolved, original letter case kept for display.
    pub directory: CanonicalDirectory,
    pub key: DirectoryKey,
}

impl DirectoryKey {
    /// `directory` of this computer, whose volume compares names as `options` say.
    fn of_host(directory: &CanonicalDirectory, options: IdentityOptions) -> Self {
        let slashed = directory.as_str().replace('\\', "/");
        let folded = if options.case_insensitive { slashed.to_lowercase() } else { slashed };
        Self { namespace: PathNamespace::Host, folded }
    }

    fn project_id(&self) -> Result<ProjectId, IdentityError> {
        let mut input = String::from("codepuppy-project\u{0}");
        match &self.namespace {
            PathNamespace::Host => input.push_str("host\u{0}"),
            PathNamespace::Wsl { distro_key } => {
                input.push_str("wsl\u{0}");
                input.push_str(distro_key);
                input.push('\u{0}');
            }
        }
        input.push_str(&self.folded);
        ProjectId::new(format!("prj_{}", sha256(input.as_bytes()).to_hex())).map_err(IdentityError::NotCanonical)
    }
}

impl WorkspaceLocation {
    /// Deterministic project identity: the same folder on the same file system is one project
    /// whichever server opens it; the same path in two distributions is two projects.
    pub fn project_id(&self) -> Result<ProjectId, IdentityError> {
        self.key.project_id()
    }
}

/// The project in `folder` of this computer, named by its real path: the one of a chat that works in it.
pub fn project_of_folder(folder: &CanonicalDirectory) -> Result<ProjectId, IdentityError> {
    DirectoryKey::of_host(folder, IdentityOptions::default()).project_id()
}

fn wsl_location(owner_distro: &str, location: WslLocation) -> WorkspaceLocation {
    let folded = location.linux_path.as_str().to_owned();
    WorkspaceLocation {
        owner: ServerOwner::Wsl { distro: owner_distro.to_owned() },
        server: ServerTarget::Wsl { distro_key: owner_distro.to_ascii_lowercase() },
        key: DirectoryKey { namespace: PathNamespace::Wsl { distro_key: owner_distro.to_ascii_lowercase() }, folded },
        directory: location.linux_path,
    }
}

/// Resolves a request into its identity. Host paths go through the adapter's `realpath`; WSL
/// paths are normalised lexically inside their distribution.
pub fn resolve_location<P: WorkspaceFsPorts + ?Sized>(
    ports: &P,
    request: &DirectoryRequest,
    options: IdentityOptions,
) -> Result<WorkspaceLocation, IdentityError> {
    if let Some(location) = parse_wsl_unc(&request.raw)? {
        return match &request.owner {
            ServerOwner::Wsl { distro } if !distro.eq_ignore_ascii_case(&location.distro) => {
                Err(IdentityError::DistroMismatch)
            }
            ServerOwner::Wsl { distro } => Ok(wsl_location(distro, location)),
            ServerOwner::Managed | ServerOwner::External => {
                let distro = location.distro.clone();
                Ok(wsl_location(&distro, location))
            }
        };
    }
    match &request.owner {
        ServerOwner::Wsl { distro } => {
            validate_distro(distro)?;
            let raw = request.raw.trim();
            if !raw.starts_with('/') {
                return Err(IdentityError::NotCanonical(IdError::Malformed));
            }
            let segments: Vec<&str> = raw.split('/').collect();
            if segments.contains(&"..") {
                return Err(IdentityError::NotCanonical(IdError::Malformed));
            }
            let linux_path = linux_path(&segments)?;
            Ok(wsl_location(distro, WslLocation { distro: distro.clone(), linux_path }))
        }
        ServerOwner::Managed | ServerOwner::External => {
            let server = ServerTarget::of(&request.owner, request.endpoint.as_ref())?;
            let directory = ports.resolve_realpath(&request.raw).map_err(IdentityError::Unresolvable)?;
            let key = DirectoryKey::of_host(&directory, options);
            Ok(WorkspaceLocation { owner: request.owner.clone(), server, directory, key })
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;

    /// Host file system with symlinks: `resolve_realpath` follows them.
    struct Links(BTreeMap<&'static str, &'static str>);

    impl WorkspaceFsPorts for Links {
        fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
            let target = self.0.get(raw).copied().ok_or(StorageFailure::NotAFile)?;
            CanonicalDirectory::new(target).map_err(|_| StorageFailure::Other)
        }
    }

    fn host() -> Links {
        Links(BTreeMap::from([
            ("/Users/a/repo", "/Users/a/repo"),
            ("/Users/a/link-to-repo", "/Users/a/repo"),
            ("/users/A/REPO", "/users/A/REPO"),
            ("/tmp/elsewhere", "/private/tmp/elsewhere"),
        ]))
    }

    fn request(owner: ServerOwner, raw: &str) -> DirectoryRequest {
        let endpoint = (owner == ServerOwner::External).then(|| ServerEndpoint::new("http://10.0.0.5:4096").unwrap());
        DirectoryRequest { owner, endpoint, raw: raw.to_owned() }
    }

    fn ubuntu() -> ServerOwner {
        ServerOwner::Wsl { distro: String::from("Ubuntu") }
    }

    #[test]
    fn a_typed_folder_begins_at_a_root_or_at_the_home_of_the_user() {
        // This folder begins at a root on every system the crate is built on.
        let home = Path::new(env!("CARGO_MANIFEST_DIR"));
        let typed = |path| typed_directory(path, Some(home)).ok().map(PathBuf::from);
        assert_eq!(typed(env!("CARGO_MANIFEST_DIR")), Some(home.to_owned()));
        assert_eq!(typed("~/repo"), Some(home.join("repo")));
        assert_eq!(typed("~"), Some(home.to_owned()));
        for nowhere in ["repo", "./repo", "~other/repo", ""] {
            let unnamed = Err(IdentityError::Unresolvable(StorageFailure::NotAFile));
            assert_eq!(typed_directory(nowhere, Some(home)), unnamed, "{nowhere:?}");
        }
        assert_eq!(typed_directory("~/repo", None).ok(), None, "nobody knows whose home that is");
    }

    #[test]
    fn symlinks_converge_on_one_project_through_realpath() {
        let options = IdentityOptions::default();
        let direct = resolve_location(&host(), &request(ServerOwner::Managed, "/Users/a/repo"), options).unwrap();
        let linked =
            resolve_location(&host(), &request(ServerOwner::Managed, "/Users/a/link-to-repo"), options).unwrap();
        assert_eq!(linked.directory.as_str(), "/Users/a/repo");
        assert_eq!(direct.key, linked.key);
        assert_eq!(direct.project_id().unwrap(), linked.project_id().unwrap());
        assert_eq!(project_of_folder(&linked.directory).unwrap(), direct.project_id().unwrap());
        let missing = resolve_location(&host(), &request(ServerOwner::Managed, "/nope"), options);
        assert_eq!(missing, Err(IdentityError::Unresolvable(StorageFailure::NotAFile)));
    }

    #[test]
    fn case_folding_applies_only_to_case_insensitive_host_volumes() {
        let upper = request(ServerOwner::Managed, "/users/A/REPO");
        let lower = request(ServerOwner::Managed, "/Users/a/repo");
        let sensitive = IdentityOptions { case_insensitive: false };
        let insensitive = IdentityOptions { case_insensitive: true };
        let pid =
            |req: &DirectoryRequest, options| resolve_location(&host(), req, options).unwrap().project_id().unwrap();
        assert_ne!(pid(&upper, sensitive), pid(&lower, sensitive));
        assert_eq!(pid(&upper, insensitive), pid(&lower, insensitive));
        let kept = resolve_location(&host(), &upper, insensitive).unwrap();
        assert_eq!(kept.directory.as_str(), "/users/A/REPO", "display keeps the resolved case");
    }

    #[test]
    fn the_same_linux_path_in_two_distributions_is_two_projects() {
        let options = IdentityOptions { case_insensitive: true };
        let in_ubuntu = resolve_location(&host(), &request(ubuntu(), "/home/u/app"), options).unwrap();
        let debian = ServerOwner::Wsl { distro: String::from("Debian") };
        let in_debian = resolve_location(&host(), &request(debian, "/home/u/app"), options).unwrap();
        assert_eq!(in_ubuntu.directory, in_debian.directory);
        assert_ne!(in_ubuntu.key, in_debian.key);
        assert_ne!(in_ubuntu.project_id().unwrap(), in_debian.project_id().unwrap());
        let host_path = resolve_location(
            &Links(BTreeMap::from([("/home/u/app", "/home/u/app")])),
            &request(ServerOwner::Managed, "/home/u/app"),
            options,
        )
        .unwrap();
        assert_ne!(host_path.project_id().unwrap(), in_ubuntu.project_id().unwrap(), "host is its own namespace");
        let upper_case = resolve_location(&host(), &request(ubuntu(), "/home/U/app"), options).unwrap();
        assert_ne!(upper_case.key, in_ubuntu.key, "Linux paths stay case-sensitive");
    }

    #[test]
    fn wsl_share_paths_map_to_their_distribution_and_back() {
        for raw in [
            "\\\\wsl$\\Ubuntu\\home\\u\\app",
            "\\\\wsl.localhost\\Ubuntu\\home\\u\\app\\",
            "//WSL.LOCALHOST/Ubuntu/home//u/./app",
        ] {
            let location = parse_wsl_unc(raw).unwrap().unwrap();
            assert_eq!(location.distro, "Ubuntu", "{raw}");
            assert_eq!(location.linux_path.as_str(), "/home/u/app", "{raw}");
            assert_eq!(wsl_unc_path(&location), "\\\\wsl.localhost\\Ubuntu\\home\\u\\app");
        }
        let root = parse_wsl_unc("\\\\wsl$\\Debian").unwrap().unwrap();
        assert_eq!(root.linux_path.as_str(), "/");
        assert_eq!(wsl_unc_path(&root), "\\\\wsl.localhost\\Debian");
        assert_eq!(parse_wsl_unc("/Users/a/repo"), Ok(None));
        assert_eq!(parse_wsl_unc("\\\\server\\share\\x"), Ok(None));
        assert_eq!(parse_wsl_unc("\\\\wsl$\\"), Err(IdentityError::MissingDistro));
        assert_eq!(parse_wsl_unc("\\\\wsl$\\Ubu\u{7}ntu\\x"), Err(IdentityError::InvalidDistro));
        assert!(matches!(parse_wsl_unc("\\\\wsl$\\Ubuntu\\home\\..\\etc"), Err(IdentityError::NotCanonical(_))));
    }

    #[test]
    fn a_share_path_opened_on_a_host_server_still_belongs_to_its_distribution() {
        let options = IdentityOptions::default();
        let via_share =
            resolve_location(&host(), &request(ServerOwner::Managed, "\\\\wsl$\\Ubuntu\\home\\u\\app"), options)
                .unwrap();
        let via_wsl = resolve_location(&host(), &request(ubuntu(), "/home/u/app"), options).unwrap();
        assert_eq!(via_share.owner, ubuntu());
        assert_eq!(via_share.key, via_wsl.key);
        let lower = ServerOwner::Wsl { distro: String::from("ubuntu") };
        let same = resolve_location(&host(), &request(lower, "\\\\wsl$\\Ubuntu\\home\\u\\app"), options).unwrap();
        assert_eq!(same.project_id().unwrap(), via_wsl.project_id().unwrap(), "distro names fold their case");
        let debian = ServerOwner::Wsl { distro: String::from("Debian") };
        let crossed = resolve_location(&host(), &request(debian, "\\\\wsl$\\Ubuntu\\home\\u\\app"), options);
        assert_eq!(crossed, Err(IdentityError::DistroMismatch));
    }

    #[test]
    fn wsl_requests_must_be_absolute_and_free_of_parent_segments() {
        let options = IdentityOptions::default();
        for raw in ["home/u/app", "/home/u/../etc", ""] {
            assert!(
                matches!(
                    resolve_location(&host(), &request(ubuntu(), raw), options),
                    Err(IdentityError::NotCanonical(_))
                ),
                "{raw}"
            );
        }
        let blank = ServerOwner::Wsl { distro: String::new() };
        assert_eq!(resolve_location(&host(), &request(blank, "/x"), options), Err(IdentityError::InvalidDistro));
    }

    #[test]
    fn servers_are_told_apart_by_endpoint_and_by_folded_distribution_name() {
        let options = IdentityOptions::default();
        let external = |endpoint: Option<&str>| DirectoryRequest {
            owner: ServerOwner::External,
            endpoint: endpoint.map(|endpoint| ServerEndpoint::new(endpoint).unwrap()),
            raw: String::from("/Users/a/repo"),
        };
        let first = resolve_location(&host(), &external(Some("http://10.0.0.5:4096")), options).unwrap();
        let second = resolve_location(&host(), &external(Some("http://10.0.0.6:4096")), options).unwrap();
        assert_ne!(first.server, second.server);
        assert_eq!(first.key, second.key, "the directory is the same");
        assert_eq!(resolve_location(&host(), &external(None), options), Err(IdentityError::MissingEndpoint));
        let upper = resolve_location(&host(), &request(ubuntu(), "/home/u/app"), options).unwrap();
        let lower = resolve_location(
            &host(),
            &request(ServerOwner::Wsl { distro: String::from("ubuntu") }, "/home/u/app"),
            options,
        )
        .unwrap();
        assert_eq!(upper.server, lower.server);
        assert_eq!(upper.owner, ubuntu(), "the spelling the request used is kept");
    }

    #[test]
    fn project_ids_are_full_digests_in_a_stable_form() {
        let location =
            resolve_location(&host(), &request(ServerOwner::External, "/tmp/elsewhere"), IdentityOptions::default())
                .unwrap();
        let id = location.project_id().unwrap();
        let hex = id.as_str().strip_prefix("prj_").unwrap();
        assert_eq!(hex.len(), 64);
        assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
        assert_eq!(id, location.project_id().unwrap());
    }
}
