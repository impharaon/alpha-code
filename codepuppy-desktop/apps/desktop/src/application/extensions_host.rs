//! The extensions host: the extensions ledger (`packages.db`), its startup recovery, the one runtime
//! projection every channel reads, the engine's `ExtensionRuntimeSnapshotV1` (AC-14), and the
//! host-code supervisor's quarantine. Page presses change it on the host's background worker; pages
//! and snapshots read the [`ExtensionsView`] it hands out, so drawing never waits for the ledger.
//!
//! - An install is admitted before the ledger is touched: the extensions domain runs its definition
//!   through the `PluginPackageV2` validator and derives the ledger row (digest, components,
//!   grants) from the validated definition rather than taking it from the caller. This host
//!   only carries the ledger's types to it and back.
//! - Switching a package on or off is the extensions domain's command: the domain checks it against
//!   the installed packages and commits through its ledger port, which the ledger itself provides.
//! - Every ledger change runs as one committed transaction; the runtime snapshot is derived from the
//!   committed rows by the ledger and published before the transaction is finished, so a crash
//!   between the two is replayed by the next startup's recovery and never leaves the engine reading
//!   uncommitted rows. A ledger that cannot be read publishes nothing: the last good snapshot and
//!   the last rows read stay.
//! - A quarantine is a ledger change too: it survives a restart and keeps the package's host code
//!   out of the snapshot until the user lets it back in.
//! - What takes the network, another process or many files is split in three: this host says what is
//!   needed ([`CatalogFetch`], [`PackageFetch`], [`PendingAuthorization`], [`ConnectionTest`]), that part
//!   runs without holding this host, and its outcome is checked here again before it is committed.
//! - Whether an install goes on is [`decide_install`]'s answer, when it is asked for and when it is
//!   committed. The page and a chat that ask for one package get one install.
//! - What an engine asks for in a chat waits here for the user: an install ([`RequestedInstall`]) and the
//!   consent to a skill of a connector ([`SkillConsents`]). Neither is written before they agree.
//! - The credentials of the installed packages are read here and nowhere else, each only as its own
//!   package names it and where that package keeps them ([`PackageCredentials`]).
//! - Which packages may run is decided in one place, by the projection the pages show: the connectors an engine
//!   is told of, what it is told when one turns and the credentials it gets are all those of that set.
//! - A connector's authorization is a committed ledger row. Whether an instance of it runs is the
//!   resource registry's business: reclaiming an idle one never touches the row (ADR-059#runtime).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, ContentDigest, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId,
    ProjectId, ReleaseChannel, WindowId, WorkspaceId,
};
use codepuppy_contracts::layout::{DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{
    LeaseOwner, MutationFailure, Redacted, RevisionToken, Sha256Digest, UtcTimestamp,
};
use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope, RuntimeState,
};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_engine::configuration::{ConfigurationUse, HandOver, InEffect};
use codepuppy_engine::sidecar_wire::{
    HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeError, HostCodeLoadFailure, HostCodeOutcome,
    HostCodeSettleReply, HostCodeSettleRequest, HubInstallRef, HubInstallRefusal, HubInstallRequest,
    HubInstallSubjectReply, HubInstallSubjectRequest, HubReasonCode, HubRowScope, HubStateReason, HubStateWord,
    HubStatusItem, HubStatusReply, HubStatusRequest, HubView, HubViewReply, HubViewRequest, HubViewRow,
    InstallSubjectFailure, InstallSubjectRef, InstallSubjectScope, JsonDocument, NativeFileSyncFailure,
    NativeFileSyncReply, ProjectConfigSections, ProjectConfigViewReply, RemoteSkill, RemoteSkillRef, RemoteSkillScope,
    SkillConsentAction, SkillConsentCommand, SkillConsentFailure, SkillConsentReply, SkillResources, StatusObservation,
    WireBytes,
};
pub use codepuppy_extensions::admission::InstallRefusal;
use codepuppy_extensions::admission::{
    self, ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY, LedgerEntryKind,
    PackageAdmissionInput,
};
use codepuppy_extensions::archive::{ArchiveRefusal, read_package_archive};
use codepuppy_extensions::builtin::{BuiltinEdit, BuiltinPolicy};
use codepuppy_extensions::catalog::{CatalogPackage, CatalogRefusal, PluginCatalog};
use codepuppy_extensions::catalog_trust::{
    BUILTIN_CATALOG_KEY, CatalogAdvisoriesV1, CatalogCandidate, CatalogStorePort, CatalogTrustError, CatalogTrustState,
    CatalogTrustV1, CoherentCatalogSet, SignatureVerifierPort, SignedDocument, TrustRoot, version_less,
};
use codepuppy_extensions::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectionRecordV1, ConnectionRefusal,
    ConnectorAuthorizerPort, outstanding,
};
use codepuppy_extensions::conversion::local::LocalFileRefusal;
use codepuppy_extensions::conversion::{ConversionNotice, ConversionRefusal, ConvertedPlugin, verify_files};
use codepuppy_extensions::definition::{
    ConnectorDefinition, ConnectorEndpoint, ConnectorNeeds, LoginNeed, PackageDefinition, connector_definitions,
};
use codepuppy_extensions::governance::{
    ConnectorHealth, ExtensionRuntimeProjection, HeldPackage, InstallConsent, InstallDecision, InstallInputs,
    InstallSubject, LedgerCommit as RowCommit, McpSkillConsentState, PackageRuntimeInputs, PackageRuntimeState,
    ProjectTrustState, decide_install, project_runtime,
};
use codepuppy_extensions::host_code::{self, HostCodeRefusal, HostCodeRuntime, LOAD_SHIM};
use codepuppy_extensions::kept_catalog::{self, KeptCatalog};
use codepuppy_extensions::package_validator::ArchiveNode;
use codepuppy_extensions::probe::{INITIALIZE_HEADERS, ProbeAnswer, initialize_request, read_initialize_answer};
use codepuppy_extensions::settings::{Setting, SettingKind, SettingRefusal, read_entered, settings};
pub use codepuppy_extensions::skill_consent::AskedSkill;
use codepuppy_extensions::skill_consent::{
    AnswerRefused, SeenSkill, SkillConsent, SkillConsentLedger, SkillConsents, SkillContent, SkillFile, SkillKey,
    SkillScope,
};
use codepuppy_extensions::supervisor::{
    BeginAttempt, CrashReport, HostCodeSupervisor, QuarantineState, SupervisorError, SupervisorEvent, SupervisorPolicy,
    TripReason,
};
use codepuppy_extensions::{Command as ExtensionsCommand, DomainError, InstalledPackage, apply_command};
use codepuppy_platform::network::cloud::clip::project_clip;
use codepuppy_platform::{
    HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, HttpVerb, LoopbackHttpClient, TransportFailure,
    make_executable, resolve_contained_file,
};
use codepuppy_preview::PreviewReadError;
use codepuppy_storage::packages_db::{
    ChannelStateRecord, ChannelTarget, ComponentRecord, ConnectionRecord, ConsentScope, DesiredState, GrantRecord,
    HostCodeAttemptRecord, HostCodePhase, HostCodeQuarantine, HostCodeTripReason, LedgerComponentKind, LedgerPackage,
    LedgerScope, Materialization, PackageConfig, PackageInstall, PackageKey, ProjectTrustRecord, SkillConsentKey,
    TrustDecision,
};
use codepuppy_storage::{
    CommittedTx, EngineStorageInput, ExtensionRuntimeSnapshotStore, ExtensionRuntimeSnapshotV1, HostCodeBinding,
    LedgerCommit, PackagesDb, PackagesDbError, RuntimeEntry, RuntimePackage, RuntimeScope, RuntimeSnapshotInputs, TxOp,
    classify, read_raw, relative_path, resolve_data_layout, resolve_engine_storage_paths, write_durable,
};
use feature_customization::{ConnectorTransport, OptionKind, OptionRow, OptionValue};
use serde_json::{Map, Value, json};

use crate::composition::PlatformWriteHardening;
use crate::runtime::resource_registry::{DataRootKey, KeyBase, KeyPart, ScopeField};
use crate::runtime::{
    AcquireError, AcquireRequest, ResourceDriver, ResourceKey, ResourceKind, ResourceRegistry, RuntimeDiagnostics,
    StartContext, StartFailure, StopReport, ThreadExecutor,
};

mod preinstalled;

/// Version of the project trust prompt this host asks; older answers are not carried.
const TRUST_PROMPT_VERSION: u32 = 1;

/// The global packages this app seeds (`packages/ext/resources/catalog-v2/preinstall-seed.json`).
/// Installing one marks its row as the seed does, so removing it leaves the tombstone.
const PREINSTALL_SEED: [&str; 5] =
    ["package:computer-use", "package:core-skills", "package:dev-kit", "package:office", "package:video"];

/// How long one signed catalog document may take, and how large each kind may be
/// (`packages/ui-mac/src/main/catalog-channels.ts`).
const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(8);
const DOCUMENT_CAP: usize = 512 * 1024;
const SIGNATURE_CAP: usize = 8 * 1024;
const CATALOG_CAP: usize = 2 * 1024 * 1024;

/// How long a connector may take to answer a test, and an instance of it to start first.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const START_WAIT_MS: u32 = 30_000;

/// Where the media service of the app keeps the parts it cuts out of videos, below the folder the
/// connectors run from (`packages/ui-mac/src/main/connector-launchers.ts`).
const VIDEO_CUTS: &str = "first-party-cache/video";

/// The largest file read as the credential of a package.
const CREDENTIAL_CAP: u64 = 64 * 1024;

/// Why a Customization Center action did not take effect. Every case leaves the ledger as it was.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomizationError {
    #[error("the extensions ledger could not be opened")]
    LedgerUnavailable(PackagesDbError),
    #[error(transparent)]
    Ledger(#[from] PackagesDbError),
    #[error("the runtime snapshot could not be published")]
    SnapshotUnpublished,
    #[error("the package was refused before the ledger was touched")]
    Refused(InstallRefusal),
    #[error(transparent)]
    Supervisor(#[from] SupervisorError),
    #[error(transparent)]
    Domain(#[from] DomainError),
    /// This build was composed without the service the action needs; nothing was attempted.
    #[error("no {0} is connected")]
    NotConnected(&'static str),
    #[error("the address cannot be asked")]
    AddressRefused,
    #[error("the address could not be reached")]
    Unreachable(TransportFailure),
    #[error("the address answered {0}")]
    Answered(u16),
    #[error("the answer is not the size it must have")]
    WrongSize,
    #[error("the download is not the published file")]
    WrongContent,
    #[error("the published catalog is not trusted")]
    CatalogUntrusted(CatalogTrustError),
    #[error("the published catalog cannot be read")]
    CatalogUnreadable(CatalogRefusal),
    #[error("the catalog does not offer this package")]
    NotOffered,
    #[error("the package was withdrawn from the catalog")]
    Withdrawn,
    #[error("what the user agreed to is not what is waiting")]
    ConsentChanged,
    #[error("the engine no longer waits for this install")]
    RequestGone,
    #[error("the package archive was refused")]
    Archive(ArchiveRefusal),
    #[error("the converted plugin was refused")]
    Import(ConversionRefusal),
    #[error("the file to import cannot be read")]
    ImportUnread(PreviewReadError),
    #[error(transparent)]
    ImportUnfit(LocalFileRefusal),
    #[error(transparent)]
    Setting(SettingRefusal),
    #[error("the package's code cannot be prepared on this computer")]
    HostCode(HostCodeRefusal),
    #[error("the package files could not be written")]
    FilesUnwritten(MutationFailure<StorageFailure>),
    #[error("the connector needs a key the user has not entered yet")]
    SecretsMissing,
    #[error("the connector waits for the user's authorization")]
    AwaitsAuthorization,
    #[error("nothing about the connector waits for an authorization")]
    NothingToAuthorize,
    #[error(transparent)]
    Authorization(#[from] AuthorizationFailure),
    #[error(transparent)]
    ConnectionRecord(#[from] ConnectionRefusal),
    #[error("the connector cannot be tested from here")]
    Untestable,
}

/// What startup recovery found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerRecovery {
    /// Interrupted transactions rolled back; none of their rows ever became visible.
    pub aborted: usize,
    /// Committed transactions whose runtime snapshot was republished and then finished.
    pub republished: usize,
}

/// What the engine adapter reported about one connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorFacts {
    pub transport: ConnectorTransport,
    pub health: ConnectorHealth,
}

/// What keeps an installed package that is on from working, as the released client tells them apart
/// (`extension-status-projection.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageTrouble {
    NeedsKey,
    NeedsSignIn,
    /// Its host code failed again and again and is not started any more.
    Paused,
    /// It is signed in, and its connector does not answer.
    Disconnected,
    Failed,
}

/// One installed package as pages and readers see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageView {
    pub package: LedgerPackage,
    /// The effective state every channel shows.
    pub state: PackageRuntimeState,
    /// Why it does not work, when it is on and does not.
    pub trouble: Option<PackageTrouble>,
    /// What the engine adapter last reported, or a test found, when the package is a connector.
    pub connector: Option<ConnectorFacts>,
    /// How the package's connector is reached, as its definition says.
    pub transport: Option<ConnectorTransport>,
    /// The engine that runs could not load it as it is now.
    pub failed_to_load: bool,
    /// Whether the supervisor holds the package's host code in quarantine.
    pub quarantined: bool,
    /// Whether the project of a project-scoped package has not answered the trust prompt yet.
    pub awaits_project_trust: bool,
    /// The options its definition declares, with what they are set to.
    pub options: Vec<OptionRow>,
    /// The version the catalog has of it that is newer than this one.
    pub update: Option<String>,
    /// The catalog it came from does not offer it any more. It goes on as it is.
    pub is_withdrawn: bool,
}

impl PackageView {
    /// Whether what it waits for first is a key and not a sign-in.
    pub const fn needs_key(&self) -> bool {
        matches!(self.trouble, Some(PackageTrouble::NeedsKey))
    }
}

/// An install a window was asked to agree to. Agreeing covers exactly `definition`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentView {
    pub key: PackageKey,
    pub definition: Arc<PackageDefinition>,
    /// What did not survive the conversion of an external plugin.
    pub notices: Vec<ConversionNotice>,
}

/// An install an engine asked for in a chat, which waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestedView {
    /// The engine's own name for it.
    pub request: String,
    pub definition: Arc<PackageDefinition>,
    /// The project it is for; `None` for all of them.
    pub directory: Option<CanonicalDirectory>,
}

/// What [`ExtensionsHost::look`] found. A later look has a higher number.
#[derive(Default)]
pub(super) struct ExtensionsLook {
    pub(super) number: u64,
    pub(super) view: ExtensionsView,
}

/// A copy of the extensions state for reading: pages read it while a change may be running on the
/// host's background worker. A ledger that cannot be read shows the rows last read, or none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionsView {
    /// Committed packages, in install order.
    pub packages: Vec<PackageView>,
    /// What the last verified catalog offers beyond the installed packages, in catalog order.
    pub catalog: Vec<Arc<CatalogPackage>>,
    /// The packages of the last verified catalog in its order, installed ones among them; `None` without one.
    pub shelf: Option<Vec<PackageId>>,
    /// The windows that were asked to agree to an install.
    pub consents: BTreeMap<WindowId, ConsentView>,
    /// What engines asked to install, the oldest first.
    pub requested: Vec<RequestedView>,
    /// The skills of connectors that wait for the user's consent.
    pub skills: Vec<AskedSkill>,
    /// From when the user's own configuration counts as it is stored.
    pub configuration: InEffect,
    /// The connectors that went on or off since the engine that runs was told.
    pub turned: Vec<ConnectorTurn>,
    /// What the user changed about the abilities the engine brings itself.
    pub builtin: BuiltinPolicy,
    /// The engine that runs could not load what changed last, and works by what was there before.
    pub is_not_loaded: bool,
    /// The ledger cannot be read: the packages are those read last, or none.
    pub is_unreadable: bool,
}

impl ExtensionsView {
    /// The effective state of one package, as every reader shows it.
    pub fn state_of(&self, id: &PackageId, scope: &InstallScope) -> Option<PackageRuntimeState> {
        self.packages
            .iter()
            .find(|row| &row.package.key.id == id && &row.package.key.scope == scope)
            .map(|row| row.state)
    }
}

// ── services ─────────────────────────────────────────────────────────────────────────────────

/// Where the signed catalog is published, the keys that vouch for it and what checks a signature.
#[derive(Clone)]
pub struct CatalogSource {
    base: String,
    roots: Vec<TrustRoot>,
    verifier: Arc<dyn SignatureVerifierPort>,
    /// The publication the app came with.
    shipped: Option<&'static [u8]>,
}

impl CatalogSource {
    /// The catalog below `base`, trusted through `roots`. `None` for an address that is never asked.
    pub fn new(base: &str, roots: Vec<TrustRoot>, verifier: Arc<dyn SignatureVerifierPort>) -> Option<Self> {
        HttpUrl::parse(base).ok()?;
        Some(Self { base: base.trim_end_matches('/').to_owned(), roots, verifier, shipped: None })
    }

    /// The catalog the web origin `origin` publishes, under the key this app ships.
    pub fn published(origin: &str, verifier: Arc<dyn SignatureVerifierPort>) -> Option<Self> {
        let root = TrustRoot::from_spki_base64(BUILTIN_CATALOG_KEY)?;
        Self::new(&format!("{}/catalog/v2", origin.trim_end_matches('/')), vec![root], verifier)
    }

    /// With the publication `file`, which is offered until a newer one is here.
    pub const fn shipping(mut self, file: &'static [u8]) -> Self {
        self.shipped = Some(file);
        self
    }
}

/// What a connector that runs on this computer is started from.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectorLaunch {
    /// The committed package: its roots, options and credential references.
    pub package: RuntimePackage,
    pub connector: ConnectorDefinition,
    /// The values of the package's credentials, by the id of the need each is for.
    pub credentials: BTreeMap<String, Redacted<String>>,
    /// The project folder it works in, when a window has one open.
    pub directory: Option<CanonicalDirectory>,
}

impl ConnectorLaunch {
    /// The entry of the package that declares it.
    pub fn entry(&self) -> Option<&RuntimeEntry> {
        entry_of(&self.package, &self.connector)
    }

    /// The project its package is installed for; `None` for one that applies everywhere.
    pub fn project(&self) -> Option<CanonicalDirectory> {
        project_of(&self.package)
    }

    /// What says that it went on, for [`ConnectorLauncher::follow`].
    pub fn turned_on(&self) -> Option<ConnectorTurn> {
        turned_on(&self.package, &self.connector)
    }
}

fn entry_of<'a>(package: &'a RuntimePackage, connector: &ConnectorDefinition) -> Option<&'a RuntimeEntry> {
    let id = |entry: &RuntimeEntry| entry.entry.get("id").and_then(Value::as_str) == Some(&connector.entry_id);
    package.entries.iter().find(|entry| id(entry))
}

/// Whether a package that is installed for `project` applies in `folder`; without one it applies everywhere.
pub fn applies(project: Option<&CanonicalDirectory>, folder: &CanonicalDirectory) -> bool {
    project.is_none_or(|project| Path::new(folder.as_str()).starts_with(project.as_str()))
}

fn project_of(package: &RuntimePackage) -> Option<CanonicalDirectory> {
    match &package.scope {
        RuntimeScope::Global => None,
        RuntimeScope::Project { project_path, .. } => CanonicalDirectory::new(project_path.as_str()).ok(),
    }
}

/// A connector whose package was switched on or off, set to something else, removed, or taken out of use
/// because its code broke. Its name and its project tell it from every other one: the ledger takes no second
/// connector of that name for the same project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorTurn {
    /// What the engine calls it.
    pub name: String,
    /// The project its package is installed for; `None` for one that applies everywhere.
    pub project: Option<CanonicalDirectory>,
    /// Stands for everything it is started from, which it is told anew when that changes.
    pub setup: Sha256Digest,
    pub is_on: bool,
}

impl ConnectorTurn {
    /// Whether `other` is about the same connector.
    pub fn is_about(&self, other: &Self) -> bool {
        (&self.name, &self.project) == (&other.name, &other.project)
    }
}

/// A file of a project that a window shows, as it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownFile {
    pub window: WindowId,
    pub project: CanonicalDirectory,
    /// Its path below `project`.
    pub path: String,
    pub content: Sha256Digest,
}

/// One running instance of a connector.
pub trait ConnectorInstance: Send + Sync {
    /// Whether it answers the MCP handshake now. Runs off the frame.
    fn answers(&self) -> bool;
    /// Ends it within `within_ms` and says whether it is gone.
    fn stop(&self, within_ms: u32) -> StopReport;
}

/// Starts connectors that run on this computer (a process, an app's bridge, a container) inside the
/// one sandboxed execution host (ADR-040#host-code). This host never starts a process itself.
pub trait ConnectorLauncher: Send + Sync {
    /// Runs off the frame. A start `context.cancel` withdraws ends as a clean failure.
    fn launch(
        &self,
        launch: &ConnectorLaunch,
        context: &StartContext,
    ) -> Result<Arc<dyn ConnectorInstance>, StartFailure>;

    /// Has whatever runs connectors by itself follow `turned`: a call or a question to the user that is
    /// under way in one that went off ends there, once, and one that went on is run where its package
    /// applies. `on` are all that are on now. Runs off the frame and starts nothing for it. Hands back those
    /// that are not settled everywhere, to be told of again; a folder that fails holds up no other.
    fn follow(&self, _turned: &[ConnectorTurn], _on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
        Vec::new()
    }

    /// Has whatever runs the packages load them again, with `builtin` as what the user changed about its own
    /// abilities. Where the code of a package `is_new`, only another in its place does. Returns the number
    /// [`ExtensionsHost::engine_loaded`] hears once it did, or `None` when nothing runs that has loaded any. Waits
    /// for nothing.
    fn load_packages(&self, _builtin: Map<String, Value>, _is_new: bool) -> Option<u64> {
        None
    }

    /// Hands the user's own configuration, as it is stored now, to whatever runs the packages, with `builtin`
    /// as in [`Self::load_packages`], which has it loaded.
    fn hand_over_configuration(&self, _builtin: Map<String, Value>) -> HandOver {
        HandOver::NoneRuns
    }

    /// Whether what runs in `folder` under the name of `turn` is that connector, and not one of the user's own
    /// or of another package. Waits for nothing.
    fn runs(&self, turn: &ConnectorTurn, folder: &CanonicalDirectory) -> bool {
        applies(turn.project.as_ref(), folder)
    }

    /// Whatever runs connectors by itself has just opened `folders` and knows none of `on` there yet. Hands back
    /// those it could not tell whether they may run there, to be told of again as with [`Self::follow`].
    fn opened(&self, _folders: &[CanonicalDirectory], _on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
        Vec::new()
    }

    /// Work is about to begin in `folder`, where whatever runs connectors by itself may have been told of `on`
    /// or not: it has only just started, opened the folder or still to hear of a change. Returns when it was, or
    /// when it could not be; the work begins either way, and [`Self::follow`] and [`Self::opened`] come as ever.
    fn prepare(&self, _folder: &CanonicalDirectory, _on: &[ConnectorLaunch]) {}
}

/// A start failed because the connector's service wants the user to sign in.
pub const CONNECTOR_NEEDS_SIGN_IN: &str = "connector-needs-sign-in";
/// A start failed before the connector could show anything: what runs it cannot be asked, or does
/// not have it yet.
pub const CONNECTOR_OUT_OF_REACH: &str = "connector-out-of-reach";

/// The sign-ins with the services of connectors, of which one at a time waits for the user.
pub trait ConnectorSignIns: ConnectorAuthorizerPort {
    /// The turn of a sign-in the user just asked for. One of an earlier turn ends as cancelled, so
    /// that a page the user closed holds nothing up.
    fn take_turn(&self) -> u64 {
        0
    }

    fn authorize_in_turn(
        &self,
        _turn: u64,
        request: &AuthorizationRequest,
    ) -> Result<AuthorizedAccount, AuthorizationFailure> {
        self.authorize(request)
    }
}

/// What the Customization Center needs from outside this process. A service that is absent makes its
/// actions refuse by name.
#[derive(Clone)]
pub struct CustomizationServices {
    pub http: Arc<dyn HttpExchangePort>,
    pub catalog: Option<CatalogSource>,
    pub authorizer: Option<Arc<dyn ConnectorSignIns>>,
    pub launcher: Option<Arc<dyn ConnectorLauncher>>,
    /// The folder of the packages this app comes with.
    pub preinstalled: Option<PathBuf>,
}

impl Default for CustomizationServices {
    /// Connectors on this computer's loopback can be tested; nothing else is connected.
    fn default() -> Self {
        Self {
            http: Arc::new(LoopbackHttpClient::default()),
            catalog: None,
            authorizer: None,
            launcher: None,
            preinstalled: None,
        }
    }
}

type Instances = ResourceRegistry<Arc<dyn ConnectorInstance>>;
type Launches = Arc<Mutex<HashMap<ResourceKey, ConnectorLaunch>>>;

/// The connector instances this process runs: one per connector, project and authorization, shared
/// by whoever uses it and reclaimed by the resource registry when nobody does.
#[derive(Clone)]
pub struct ConnectorRuntime {
    registry: Instances,
    launches: Launches,
    ids: Arc<dyn IdMintPort>,
}

struct LaunchDriver {
    launcher: Arc<dyn ConnectorLauncher>,
    launches: Launches,
}

impl ResourceDriver<Arc<dyn ConnectorInstance>> for LaunchDriver {
    fn start_instance(&self, context: &StartContext) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let launch = lock(&self.launches).get(&context.key).cloned();
        let launch = launch.ok_or_else(|| StartFailure::clean("connector-unknown"))?;
        self.launcher.launch(&launch, context)
    }

    fn stop_instance(&self, handle: &Arc<dyn ConnectorInstance>, within_ms: u32) -> StopReport {
        handle.stop(within_ms)
    }

    fn disconnect_instance(&self, _handle: &Arc<dyn ConnectorInstance>) {
        // Every instance here was started by this process, so there is none to merely let go of.
    }
}

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ConnectorRuntime {
    pub fn new(
        launcher: Arc<dyn ConnectorLauncher>,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> Self {
        let registry = Instances::new(clock, Arc::clone(&ids), Arc::new(ThreadExecutor), diagnostics);
        let launches = Launches::default();
        for kind in [ResourceKind::Connection, ResourceKind::Container] {
            let driver = LaunchDriver { launcher: Arc::clone(&launcher), launches: Arc::clone(&launches) };
            registry.register_driver(kind, Arc::new(driver));
        }
        Self { registry, launches, ids }
    }

    /// Asks the one instance of `key` whether it answers, starting it when none runs. Several who
    /// ask at once share one start.
    fn test(&self, LaunchedConnector { key, launch }: &LaunchedConnector, window: WindowId) -> Verdict {
        lock(&self.launches).insert(key.clone(), ConnectorLaunch::clone(launch));
        let Ok(trigger) = self.ids.mint_request_id() else { return Verdict::Unknown };
        let activation = ActivationRecord::new(
            ActivationPolicy::OnDemand,
            ActivationReason::UserAction,
            LifecycleScope::Window,
            trigger,
            &launch.package.package_id,
        );
        let Ok(activation) = activation else { return Verdict::Unknown };
        let owner = LeaseOwner::Window { id: window };
        let request = AcquireRequest { key: key.clone(), owner, activation, wait_ms: START_WAIT_MS };
        let leased = match self.registry.acquire_blocking(request) {
            Ok(leased) => leased,
            // The request ended before the connector could show anything.
            Err(AcquireError::ShuttingDown | AcquireError::Cancelled | AcquireError::Fenced) => {
                return Verdict::Unknown;
            }
            Err(AcquireError::StartFailed(failure)) if failure.code.as_str() == CONNECTOR_OUT_OF_REACH => {
                return Verdict::Unknown;
            }
            Err(AcquireError::StartFailed(failure)) if failure.code.as_str() == CONNECTOR_NEEDS_SIGN_IN => {
                return Verdict::NeedsAuth;
            }
            Err(_) => return Verdict::Failed,
        };
        let answers = leased.handle.answers();
        if !answers {
            // It is stopped and the next use starts another one.
            self.registry.report_fault(key, leased.lease.generation).ok();
        }
        self.registry.release(key, &leased.lease).ok();
        if answers { Verdict::Healthy } else { Verdict::Failed }
    }

    fn runs(&self, key: &ResourceKey) -> bool {
        self.registry.view(key).is_some_and(|slot| slot.state() == RuntimeState::Ready)
    }

    /// Stops the instances whose launch `ended` picks: what they were started from is no longer in
    /// force.
    fn retire(&self, ended: impl Fn(&ConnectorLaunch) -> bool) {
        let keys: Vec<ResourceKey> =
            lock(&self.launches).iter().filter(|(_, launch)| ended(launch)).map(|(key, _)| key.clone()).collect();
        for key in keys {
            if let Some(slot) = self.registry.view(&key) {
                self.registry.retire(&key, slot.generation);
            }
        }
    }
}

// ── what runs without holding the host ───────────────────────────────────────────────────────

fn answered(response: HttpResponse, cap: usize) -> Result<Vec<u8>, CustomizationError> {
    if response.status != 200 {
        return Err(CustomizationError::Answered(response.status));
    }
    if response.body.len() > cap {
        return Err(CustomizationError::WrongSize);
    }
    Ok(response.body)
}

fn download(
    http: &dyn HttpExchangePort,
    url: &str,
    timeout: Duration,
    cap: usize,
) -> Result<Vec<u8>, CustomizationError> {
    let url = HttpUrl::parse(url).map_err(|_| CustomizationError::AddressRefused)?;
    let request = HttpRequest::new(HttpVerb::Get, url, timeout);
    answered(http.exchange(&request).map_err(CustomizationError::Unreachable)?, cap)
}

/// One catalog refresh on its way: what to ask, and the trust in force when it started.
pub struct CatalogFetch {
    http: Arc<dyn HttpExchangePort>,
    source: CatalogSource,
    trust: CatalogTrustState,
}

impl CatalogFetch {
    fn document(&self, url: &str, signature: &str, cap: usize) -> Result<SignedDocument, CustomizationError> {
        let body = download(self.http.as_ref(), url, DOCUMENT_TIMEOUT, cap)?;
        let signature = download(self.http.as_ref(), signature, DOCUMENT_TIMEOUT, SIGNATURE_CAP)?;
        let signature = String::from_utf8(signature).unwrap_or_default();
        // A signature that is not one can never verify: name it as what it is.
        SignedDocument::published(body, &signature).ok_or(CustomizationError::WrongContent)
    }

    /// Fetches one coherent publication. The payload is asked for only at the address the verified
    /// channel document names.
    pub fn run(&self, clock: &dyn ClockPort) -> Result<CatalogCandidate, CustomizationError> {
        let channel = |name: &str| {
            let url = format!("{}/channels/{name}.json", self.source.base);
            self.document(&url, &format!("{url}.sig"), DOCUMENT_CAP)
        };
        let mut candidate = CatalogCandidate {
            channel: ReleaseChannel::Stable,
            trust: Some(channel("trust")?),
            snapshot: channel("snapshot")?,
            advisories: channel("advisories")?,
            metadata: channel("stable")?,
            payload: SignedDocument { body: Vec::new(), signature_hex: String::new() },
        };
        let target = self
            .trust
            .target(&candidate, clock, self.source.verifier.as_ref())
            .map_err(CustomizationError::CatalogUntrusted)?;
        candidate.payload = self.document(&target.url, &target.sig_url, CATALOG_CAP)?;
        Ok(candidate)
    }
}

type Files = BTreeMap<String, Vec<u8>>;

/// Files of a package, with the folder they are unpacked into.
struct Tree<'a> {
    root: PathBuf,
    files: &'a Files,
    /// Those of them that can be run.
    programs: BTreeSet<&'a str>,
}

/// A package a verified catalog offers, with the publication that vouches for it.
#[derive(Clone)]
struct Offer {
    package: Arc<CatalogPackage>,
    set: Arc<CoherentCatalogSet>,
}

/// Where the files of a package come from.
enum PackageSource {
    Catalog(Offer),
    /// The user picked a file; they are what it was converted to.
    Import(Files),
}

/// What an install was agreed to as. It goes with the install through every step of it.
struct InstallOrder {
    scope: LedgerScope,
    consent: InstallConsent,
    /// How often the user had removed the package when they agreed.
    removals: u32,
    answer: InstallAnswer,
}

/// An install the user agreed to whose files are still to be fetched, checked and unpacked.
pub struct PackageFetch {
    http: Arc<dyn HttpExchangePort>,
    definition: Arc<PackageDefinition>,
    source: PackageSource,
    /// Where the trees of the packages and of their code are kept.
    packages: PathBuf,
    runtime: PathBuf,
    order: InstallOrder,
}

/// A package whose files are here, checked and unpacked, and which nothing of is installed yet.
pub struct PackageFiles {
    definition: Arc<PackageDefinition>,
    files: Files,
    /// The tree its code runs from and what the consent to that code is bound to.
    code: Option<(HostCodeRuntime, String)>,
    /// The publication it was taken from; `None` for an import.
    set: Option<Arc<CoherentCatalogSet>>,
    order: InstallOrder,
}

/// Fetches the ZIP the signed catalog names and reads exactly the files its definition lists.
fn fetch_files(http: &dyn HttpExchangePort, package: &CatalogPackage) -> Result<Files, CustomizationError> {
    let Some(payload) = &package.payload else { return Ok(Files::new()) };
    // 64 KiB a second, between half a minute and five (`package-asset-fetch`).
    let timeout = Duration::from_secs((payload.bytes / (64 * 1024)).clamp(30, 300));
    let size = usize::try_from(payload.bytes).map_err(|_| CustomizationError::WrongSize)?;
    let zip = download(http, &payload.url, timeout, size)?;
    if zip.len() != size {
        return Err(CustomizationError::WrongSize);
    }
    if Sha256Digest::hash_bytes(&zip) != payload.sha256 {
        return Err(CustomizationError::WrongContent);
    }
    read_package_archive(&zip, &package.definition.tree).map_err(CustomizationError::Archive)
}

/// The files of `definition`, when all of them were unpacked into `root` before.
fn unpacked(root: &Path, definition: &PackageDefinition) -> Option<Files> {
    let listed = definition.tree.iter().filter(|entry| matches!(entry.node, ArchiveNode::File { .. }));
    let read = |path: &String| match read_raw(&root.join(path)) {
        Ok(RawReadOutcome::Bytes(content)) => Some((path.clone(), content)),
        Ok(RawReadOutcome::Missing) | Err(_) => None,
    };
    let files = listed.map(|entry| read(&entry.path)).collect::<Option<Files>>()?;
    verify_files(definition, &files).is_ok().then_some(files)
}

/// The files of `definition`, whose bytes come from `source`, and the tree its code runs from.
type CheckedFiles = (Files, Option<(HostCodeRuntime, String)>);

fn checked_files(
    http: &dyn HttpExchangePort,
    definition: &PackageDefinition,
    source: PackageSource,
    packages: &Path,
) -> Result<CheckedFiles, CustomizationError> {
    let files = match source {
        PackageSource::Import(files) => files,
        PackageSource::Catalog(Offer { package, .. }) => {
            let here = unpacked(&packages.join(definition.content.digest().to_hex()), definition);
            here.map_or_else(|| fetch_files(http, &package), Ok)?
        }
    };
    verify_files(definition, &files).map_err(CustomizationError::Import)?;
    if !definition.host_code {
        return Ok((files, None));
    }
    let value: Value = serde_json::from_str(&definition.json)
        .map_err(|_| CustomizationError::Refused(InstallRefusal::Unreadable("definition")))?;
    let source = host_code::source_key(&value).ok_or(HostCodeRefusal::SourceUnknown);
    let runtime = source.and_then(|source| Ok((host_code::prepare_runtime(&value, &files)?, source)));
    Ok((files, Some(runtime.map_err(CustomizationError::HostCode)?)))
}

impl PackageFetch {
    /// Runs off the frame and without the extensions host, however long it takes. Nothing it leaves behind is
    /// installed: the ledger names it once it is committed, and sweeps it away otherwise.
    pub fn run(self) -> Result<PackageFiles, CustomizationError> {
        let Self { http, definition, source, packages, runtime, order } = self;
        let set = match &source {
            PackageSource::Import(_) => None,
            PackageSource::Catalog(offer) => Some(Arc::clone(&offer.set)),
        };
        let (files, code) = match checked_files(http.as_ref(), &definition, source, &packages) {
            Ok(checked) => checked,
            Err(error) => {
                order.answer.failed(&error);
                return Err(error);
            }
        };
        let package = PackageFiles { definition, files, code, set, order };
        // The commit finds them there. It puts back what a sweep took meanwhile, and says so if it cannot.
        package.trees(&packages, &runtime).iter().try_for_each(write_tree).ok();
        Ok(package)
    }
}

impl PackageFiles {
    /// The trees of the package, each with the folder it is unpacked into.
    fn trees(&self, packages: &Path, runtime: &Path) -> Vec<Tree<'_>> {
        let can_run = |node: &ArchiveNode| matches!(node, ArchiveNode::File { mode, .. } if mode & 0o111 != 0);
        let own = Tree {
            root: packages.join(self.definition.content.digest().to_hex()),
            files: &self.files,
            programs: self.definition.tree.iter().filter(|e| can_run(&e.node)).map(|e| e.path.as_str()).collect(),
        };
        let code = self.code.iter().map(|(code, _)| Tree {
            root: runtime.join(code.digest.digest().to_hex()),
            files: &code.files,
            // The engine loads it; nothing of it is run.
            programs: BTreeSet::new(),
        });
        [own].into_iter().chain(code).collect()
    }
}

/// How an asked-for install goes on.
pub enum InstallStep {
    /// The window shows what it has to agree to first.
    AwaitsConsent,
    /// It is installed as it was asked for.
    IsThere,
    /// Somebody else began the same install, whose end is the end of this one too.
    OnItsWay(AwaitedInstall),
    Fetch(Box<PackageFetch>),
}

// ── one install of a package at a time ───────────────────────────────────────────────────────

/// How an install ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallEnd {
    Installed,
    Failed(CustomizationError),
    /// Nothing came of it, and nothing went wrong: the user declined it, or whom it was for has gone.
    Dropped,
}

/// The end of one install; `None` until it is there.
#[derive(Debug, Default)]
struct Settlement {
    end: Mutex<Option<InstallEnd>>,
    settled: Condvar,
}

impl Settlement {
    fn settle(&self, end: InstallEnd) {
        lock(&self.end).get_or_insert(end);
        self.settled.notify_all();
    }
}

/// The one answer to everybody who waits for an install. There is one for each subject from the first
/// question or press about it, and it goes with the install through every step: whoever drops it on the
/// way, for whatever reason, has answered that nothing was installed.
#[derive(Debug, Default)]
struct InstallAnswer(Arc<Settlement>);

impl InstallAnswer {
    fn installed(self) {
        self.0.settle(InstallEnd::Installed);
    }

    fn failed(self, error: &CustomizationError) {
        self.0.settle(InstallEnd::Failed(error.clone()));
    }

    fn awaited(&self) -> AwaitedInstall {
        AwaitedInstall(Arc::clone(&self.0))
    }
}

impl Drop for InstallAnswer {
    fn drop(&mut self) {
        self.0.settle(InstallEnd::Dropped);
    }
}

/// The side of whoever waits for an install, an engine or a page.
#[derive(Clone, Debug)]
pub struct AwaitedInstall(Arc<Settlement>);

impl AwaitedInstall {
    /// One of what is installed already.
    fn is_there() -> Self {
        let answer = InstallAnswer::default();
        let awaited = answer.awaited();
        answer.installed();
        awaited
    }

    /// How it ended; `None` while it is on its way.
    pub fn end(&self) -> Option<InstallEnd> {
        lock(&self.0.end).clone()
    }

    /// Whether it was installed, as soon as that is decided. `None` when it is not by the end of `within`,
    /// or by the time `worth_it` says no.
    pub fn wait(&self, within: Duration, worth_it: impl Fn() -> bool) -> Option<bool> {
        const LOOK: Duration = Duration::from_millis(50);
        let since = Instant::now();
        let mut end = lock(&self.0.end);
        while end.is_none() && since.elapsed() < within && worth_it() {
            let left = within.saturating_sub(since.elapsed()).min(LOOK);
            end = self.0.settled.wait_timeout(end, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        end.as_ref().map(|end| *end == InstallEnd::Installed)
    }
}

/// An install whose files are on their way or being committed.
struct RunningInstall {
    subject: InstallSubject,
    /// Whom it is for. It ends with them, so nobody who comes after them waits for it.
    account: AccountEpoch,
    install: AwaitedInstall,
}

/// An install an engine asked for in a chat. It is pinned to what the catalog offered then.
struct RequestedInstall {
    request: String,
    offer: Offer,
    subject: InstallSubject,
    answer: InstallAnswer,
}

// ── the credentials of the packages ──────────────────────────────────────────────────────────

/// One credential of an installed package, under the path that package names it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCredential {
    pub path: String,
    /// The package that is given it, by the name of the folder its credentials are in.
    pub package: String,
    pub value: Redacted<String>,
}

type Moved = Box<dyn Fn() + Send + Sync>;

/// The credentials of the installed packages as they were last read. Whoever starts engines reads them
/// from here, on any thread and without waiting for the ledger.
#[derive(Default)]
pub struct PackageCredentials {
    held: Mutex<Vec<PackageCredential>>,
    moved: OnceLock<Moved>,
}

impl PackageCredentials {
    pub fn held(&self) -> Vec<PackageCredential> {
        lock(&self.held).clone()
    }

    /// Calls `moved` whenever there is one more, one less or another one. It must not wait: whoever
    /// changed the packages does.
    pub fn watch(&self, moved: impl Fn() + Send + Sync + 'static) {
        self.moved.set(Box::new(moved)).ok();
    }

    fn keep(&self, now: Vec<PackageCredential>) {
        let changed = std::mem::replace(&mut *lock(&self.held), now.clone()) != now;
        if let Some(moved) = self.moved.get().filter(|_| changed) {
            moved();
        }
    }
}

/// `packageKey` of `packages/ext/host/shared/package-key.ts`: the folder a package's own data is in.
fn package_folder(key: &PackageKey) -> String {
    let scope = match key.scope {
        InstallScope::Global => "global",
        InstallScope::Project { .. } => "project",
    };
    let named = format!("{scope}\n{}\n{}", scope_key(&key.scope), key.id.as_str());
    let mut folder = Sha256Digest::hash_bytes(named.as_bytes()).to_hex();
    folder.truncate(32);
    folder
}

/// Reads the credential `reference` names for the package of `key`, whose credentials are below `store`.
///
/// Only the package's own file counts, spelled as it is there: a path that leaves the folder and comes
/// back, one that is relative or has something to expand, one through a link and one in other letters
/// name nothing here, and what they lead to is not opened.
fn own_credential(store: &Path, key: &PackageKey, reference: &str) -> Option<PackageCredential> {
    let path = reference.strip_prefix("{file:")?.strip_suffix('}')?;
    let package = package_folder(key);
    let own = store.join(&package);
    let below = Path::new(path).strip_prefix(&own).ok()?;
    let plain = |part: Component<'_>| matches!(part, Component::Normal(_));
    let spelled: PathBuf = own.components().chain(below.components()).collect();
    if !below.components().all(plain) || spelled.to_str() != Some(path) {
        return None;
    }
    let inside = Path::new(&package).join(below);
    // The store itself may be reached through a link of the system; nothing in it may.
    let found = resolve_contained_file(store, &inside).ok()?;
    if found.file != found.root.join(&inside) {
        return None;
    }
    let bytes = project_clip(store, inside.to_str()?, CREDENTIAL_CAP).ok()??;
    let value = Redacted::new(String::from_utf8(bytes).ok()?);
    Some(PackageCredential { path: path.to_owned(), package, value })
}

/// A connector's sign-in, ready to be asked of the user.
pub struct PendingAuthorization {
    authorizer: Arc<dyn ConnectorSignIns>,
    turn: u64,
    key: PackageKey,
    request: AuthorizationRequest,
}

/// A sign-in the user finished.
pub struct GrantedAuthorization {
    key: PackageKey,
    request: AuthorizationRequest,
    account: AuthorizedAccount,
}

impl PendingAuthorization {
    /// Waits for the user.
    pub fn run(self) -> Result<GrantedAuthorization, CustomizationError> {
        let account = self.authorizer.authorize_in_turn(self.turn, &self.request)?;
        Ok(GrantedAuthorization { key: self.key, request: self.request, account })
    }
}

/// What a connection test ended in, for the package it asked about.
pub struct TestOutcome {
    key: PackageKey,
    verdict: Verdict,
    /// The instances that answered.
    instances: Vec<ResourceKey>,
}

/// What a connection test found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Healthy,
    Failed,
    /// It is there and does not take the authorization this app holds, or asks for one.
    NeedsAuth,
    /// Nothing here can tell; the connector is neither called healthy nor failed.
    Unknown,
}

enum Probe {
    Http {
        url: HttpUrl,
        account: Option<AuthorizedAccount>,
        sends_credentials: bool,
        /// Who runs it, for a server that wants a credential only that one has.
        run_by: Option<LaunchedConnector>,
    },
    Instance(LaunchedConnector),
    /// Nothing here can ask this one.
    OutOfReach,
}

/// A connector and the one instance of it.
struct LaunchedConnector {
    key: ResourceKey,
    launch: Box<ConnectorLaunch>,
}

/// One connection test on its way.
pub struct ConnectionTest {
    http: Arc<dyn HttpExchangePort>,
    authorizer: Option<Arc<dyn ConnectorSignIns>>,
    runtime: Option<ConnectorRuntime>,
    window: WindowId,
    key: PackageKey,
    probes: Vec<Probe>,
}

impl ConnectionTest {
    fn ask(&self, probe: &Probe) -> Verdict {
        match (probe, &self.runtime) {
            (Probe::Http { url, account, sends_credentials, run_by }, runtime) => {
                match (self.ask_server(url, account.as_ref(), *sends_credentials), run_by, runtime) {
                    (Verdict::Unknown, Some(connector), Some(runtime)) => runtime.test(connector, self.window),
                    (verdict, ..) => verdict,
                }
            }
            (Probe::Instance(connector), Some(runtime)) => runtime.test(connector, self.window),
            (Probe::Instance(_), None) | (Probe::OutOfReach, _) => Verdict::Unknown,
        }
    }

    fn ask_server(&self, url: &HttpUrl, account: Option<&AuthorizedAccount>, sends_credentials: bool) -> Verdict {
        let body = initialize_request(env!("CARGO_PKG_VERSION"));
        let request = HttpRequest::new(HttpVerb::Post, url.clone(), PROBE_TIMEOUT).body(body);
        let request = INITIALIZE_HEADERS.iter().try_fold(request, |request, (name, value)| request.header(name, value));
        let bearer: Option<Redacted<String>> = account.and_then(|account| self.authorizer.as_ref()?.bearer(account));
        let signed = bearer.is_some();
        let request = request.and_then(|request| match bearer {
            Some(token) => request.bearer(token),
            None => Ok(request),
        });
        let Ok(request) = request else { return Verdict::Unknown };
        let Ok(response) = self.http.exchange(&request) else { return Verdict::Failed };
        match read_initialize_answer(response.status, response.header("content-type"), &response.body) {
            ProbeAnswer::Answers => Verdict::Healthy,
            ProbeAnswer::NotServing => Verdict::Failed,
            // Without the credential the connector really sends, being asked for one says nothing.
            ProbeAnswer::AsksForCredentials if signed || !sends_credentials => Verdict::NeedsAuth,
            ProbeAnswer::AsksForCredentials => Verdict::Unknown,
        }
    }

    /// Asks every connector of the package. One that fails decides before one that waits, and one
    /// nobody can tell about keeps the package from being called healthy.
    pub fn run(self) -> TestOutcome {
        let verdicts: Vec<Verdict> = self.probes.iter().map(|probe| self.ask(probe)).collect();
        let verdict = [Verdict::Failed, Verdict::NeedsAuth, Verdict::Unknown]
            .into_iter()
            .find(|verdict| verdicts.contains(verdict))
            .unwrap_or(if verdicts.is_empty() { Verdict::Unknown } else { Verdict::Healthy });
        let instances = self
            .probes
            .into_iter()
            .zip(verdicts)
            .filter(|(_, verdict)| *verdict == Verdict::Healthy)
            .filter_map(|(probe, _)| match probe {
                Probe::Instance(connector) => Some(connector.key),
                Probe::Http { .. } | Probe::OutOfReach => None,
            })
            .collect();
        TestOutcome { key: self.key, verdict, instances }
    }
}

// ── the host ─────────────────────────────────────────────────────────────────────────────────

/// What waits for one window's consent.
struct PendingConsent {
    definition: Arc<PackageDefinition>,
    notices: Vec<ConversionNotice>,
    scope: LedgerScope,
    source: PackageSource,
    answer: InstallAnswer,
}

impl PendingConsent {
    fn subject(&self) -> InstallSubject {
        subject_of(&self.definition, project_in(&self.scope))
    }
}

/// The catalog this host last verified. The trust in it outlives a failed refresh.
#[derive(Default)]
struct CatalogShelf {
    trust: Option<CatalogTrustState>,
    /// The publication `packages` are of.
    set: Option<Arc<CoherentCatalogSet>>,
    packages: Vec<Arc<CatalogPackage>>,
}

impl CatalogShelf {
    fn offer(&self, id: &str) -> Option<Offer> {
        let package = self.packages.iter().find(|package| package.definition.id.as_str() == id)?;
        Some(Offer { package: Arc::clone(package), set: Arc::clone(self.set.as_ref()?) })
    }
}

/// The one project an install for `scope` is about; `None` for all of them.
const fn project_in(scope: &LedgerScope) -> Option<&CanonicalDirectory> {
    match scope {
        LedgerScope::Global => None,
        LedgerScope::Project { path, .. } => Some(path),
    }
}

fn subject_of(definition: &PackageDefinition, project: Option<&CanonicalDirectory>) -> InstallSubject {
    InstallSubject { id: definition.id.clone(), digest: definition.digest, project: project.cloned() }
}

/// Where the packages of the data root live.
struct PackageRoots {
    /// The engine data home the snapshot names as every package's plugin data root.
    plugin_data: PathBuf,
    packages: PathBuf,
    runtime: PathBuf,
    /// What the packages keep of the user's keys.
    credentials: PathBuf,
    video_cuts: PathBuf,
    /// The publication of the last refresh.
    catalog: PathBuf,
    data_root: PathBuf,
}

/// Where the extensions ledger of the data root stands.
enum Ledger {
    /// Nobody has installed into this data root yet: no rows, nothing to recover.
    NotCreated,
    Open(Box<PackagesDb>),
    /// The ledger exists but could not be opened, recovered or first read; it is reported, never
    /// treated as empty or recreated over.
    Unavailable(PackagesDbError),
}

/// The extensions ledger of one data root and what gates each package.
pub struct ExtensionsHost {
    ledger: Ledger,
    create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError> + Send>,
    snapshot: ExtensionRuntimeSnapshotStore,
    /// `None` when the snapshot store lies outside a data root layout, and then nothing is published.
    roots: Option<PackageRoots>,
    /// Whether the engines that run work by the user's own configuration, which they load with the packages.
    configuration: ConfigurationUse,
    supervisor: HostCodeSupervisor,
    /// Quarantines the supervisor tripped that the ledger has not recorded yet; retried before the
    /// next change so a crashing package never stays live in the snapshot by accident.
    unsaved: Vec<HostCodeQuarantine>,
    /// The latest time this host was told, for changes asked for without one.
    last_seen: UtcTimestamp,
    /// The packages an engine that runs works by an earlier content of, by the number of the change that
    /// [asked it](ConnectorLauncher::load_packages) to load them again.
    unloaded: HashMap<PackageKey, u64>,
    /// The last change an engine that runs could not load.
    not_loaded: Option<u64>,
    /// Those that changed so in the ledger and are not published yet; `None` when nothing did.
    to_load: Option<ToLoad>,
    connectors: BTreeMap<PackageId, ConnectorFacts>,
    /// Health the engine adapter reported, apart from what a test here found since.
    reported: BTreeMap<PackageId, ConnectorHealth>,
    /// The instances that answered a test of a package, which the shown health depends on.
    instances: BTreeMap<PackageId, Vec<ResourceKey>>,
    services: CustomizationServices,
    runtime: Option<ConnectorRuntime>,
    shelf: CatalogShelf,
    consents: BTreeMap<WindowId, PendingConsent>,
    /// What engines asked to install, the oldest first. One subject is in here, in [`Self::consents`] or in
    /// [`Self::running`], and only once.
    requested: Vec<RequestedInstall>,
    running: Vec<RunningInstall>,
    /// How often the user removed each package since this host is here.
    removals: HashMap<PackageKey, u32>,
    skills: SkillConsents,
    /// The skills that wait for the user, as the ledger had it when that last changed.
    asked_skills: Vec<AskedSkill>,
    /// The packages that may run, by the projection every channel reads.
    usable: HashSet<PackageKey>,
    /// Their connectors.
    on: Vec<ConnectorTurn>,
    /// Those that turned and no engine was told of yet.
    turned: Vec<ConnectorTurn>,
    /// Those an engine was told of and did not follow everywhere.
    left: Vec<ConnectorTurn>,
    /// The package the user was last asked to sign in for.
    signing_in: Option<PackageKey>,
    /// The files the windows showed when they were last looked at.
    shown: Vec<ShownFile>,
    credentials: Arc<PackageCredentials>,
    /// Host-code attempts the engine asked for, as the ledger last recorded them.
    attempts: HashMap<HostCodeAttemptId, HostCodeAttemptRecord>,
    /// The committed rows and their runtime snapshot as last read after a recovery or a commit.
    /// Pages and projections read this copy, so drawing a frame never queries the database (R5).
    committed: Committed,
    recovery: LedgerRecovery,
    /// The packages of this app that could not be installed, each with the reason.
    not_preinstalled: Vec<(String, CustomizationError)>,
    /// How many manifests [`Self::read_committed`] read so far.
    manifest_scans: Cell<u64>,
    /// How often [`Self::look`] was asked.
    looks: u64,
}

/// Committed package rows, the trust decisions of their projects and the runtime snapshot the
/// ledger derives from them.
#[derive(Clone, Debug, Default)]
struct Committed {
    packages: Vec<LedgerPackage>,
    trust: BTreeMap<ProjectId, TrustDecision>,
    /// Packages whose host code the user granted for their installed definition.
    host_code_granted: HashSet<PackageKey>,
    /// Connector authorizations, with the installed package each row names. It names none once that
    /// package was removed.
    connections: Vec<(Option<PackageKey>, ConnectionRecordV1)>,
    snapshot: Option<ExtensionRuntimeSnapshotV1>,
    builtin: BuiltinPolicy,
}

impl Committed {
    /// The code of the packages that an engine which starts now runs, by its package and entry. One that runs has
    /// what it started with (`hostCodeDefinitions` of the released client).
    fn host_code(&self) -> HashMap<(PackageKey, &str), &HostCodeBinding> {
        let is_trusted = |key: &PackageKey| match &key.scope {
            InstallScope::Global => true,
            InstallScope::Project { project_id } => self.trust.get(project_id) == Some(&TrustDecision::Trusted),
        };
        let packages = self.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        let packages = packages.filter_map(|package| Some((key_of(package)?, package)));
        let packages = packages.filter(|(key, _)| self.host_code_granted.contains(key) && is_trusted(key));
        let entries = packages.flat_map(|(key, package)| {
            let live = package.entries.iter().filter(|entry| entry.live());
            live.filter_map(move |entry| {
                let id = entry.entry.get("id").and_then(Value::as_str).unwrap_or_default();
                Some(((key.clone(), id), entry.host_code.as_ref()?))
            })
        });
        entries.collect()
    }
}

/// What an engine that runs has to take up of a change.
#[derive(Debug, Default)]
struct ToLoad {
    /// The packages that count for it as they were until it did.
    packages: HashSet<PackageKey>,
    /// It is the code of one of them, which an engine takes only as it starts.
    is_code: bool,
}

/// Whether a package that was `was` and is `now` has an engine that runs load its configuration again.
fn loads_again(was: Option<&LedgerPackage>, now: Option<&LedgerPackage>) -> bool {
    let content = |package: Option<&LedgerPackage>| package.map(content_of);
    let parts = |package: Option<&LedgerPackage>, kind| -> BTreeSet<String> {
        let on = package.filter(|package| package.enabled).into_iter().flat_map(|package| &package.components);
        on.filter(|part| part.enabled && part.kind == kind).map(|part| part.entry_id.clone()).collect()
    };
    let of = |kind| (parts(was, kind), parts(now, kind));
    let is_changed = content(was) != content(now);
    let is_due = |(had, has): (BTreeSet<String>, BTreeSet<String>)| had != has || is_changed && !has.is_empty();
    is_due(of(LedgerComponentKind::Cloud)) || is_due(of(LedgerComponentKind::Skill))
}

/// The ledger key of a package as the runtime snapshot names it.
fn key_of(package: &RuntimePackage) -> Option<PackageKey> {
    let scope = match &package.scope {
        RuntimeScope::Global => InstallScope::Global,
        RuntimeScope::Project { scope_key, .. } => {
            InstallScope::Project { project_id: ProjectId::new(scope_key.clone()).ok()? }
        }
    };
    Some(PackageKey { id: PackageId::new(package.package_id.clone()).ok()?, scope })
}

/// `scopeKey` of a package key: the project's, or empty for a global one.
fn scope_key(scope: &InstallScope) -> &str {
    match scope {
        InstallScope::Global => "",
        InstallScope::Project { project_id } => project_id.as_str(),
    }
}

/// The connectors `package` contributes and the user did not switch off.
fn connectors_of(package: &RuntimePackage) -> Vec<ConnectorDefinition> {
    let entries: Vec<Value> =
        package.entries.iter().filter(|entry| entry.enabled).map(|entry| entry.entry.clone()).collect();
    connector_definitions(&entries, &package.secrets)
}

/// The connector of `package` as whoever runs it is told of a change.
fn turned_on(package: &RuntimePackage, connector: &ConnectorDefinition) -> Option<ConnectorTurn> {
    let entry = entry_of(package, connector)?;
    // A credential that was replaced is in another file.
    let set = json!([package.package_root, entry.entry, package.options, package.secret_refs, package.mcp_versions]);
    Some(ConnectorTurn {
        name: entry.host_name.clone()?,
        project: project_of(package),
        setup: Sha256Digest::hash_bytes(set.to_string().as_bytes()),
        is_on: true,
    })
}

/// What the user can set for `package`, each as the engine reads it: what the user set, or else the
/// package's default. The value of a sensitive one stays where it is.
fn options_of(package: &RuntimePackage) -> Vec<OptionRow> {
    let default = |key: &str| package.option_defs.as_ref()?.get(key)?.get("default");
    let row = |setting: Setting| {
        let value = if setting.is_sensitive() {
            let is_set = setting.secret().is_some_and(|id| package.secret_refs.contains_key(id));
            if is_set { OptionValue::Hidden } else { OptionValue::Unset }
        } else {
            match setting.option().and_then(|key| package.options.get(key).or_else(|| default(key))) {
                None => OptionValue::Unset,
                Some(Value::String(text)) => OptionValue::Shown(text.clone()),
                Some(value) => OptionValue::Shown(value.to_string()),
            }
        };
        OptionRow {
            value,
            sensitive: setting.is_sensitive(),
            kind: match setting.kind {
                SettingKind::Text => OptionKind::Text,
                SettingKind::Number => OptionKind::Number,
                SettingKind::Switch => OptionKind::Switch,
            },
            key: setting.key,
            title: setting.title,
            help: setting.help,
            required: setting.required,
            draft: None,
        }
    };
    settings(package.option_defs.as_ref(), &package.secrets).into_iter().map(row).collect()
}

/// Whether `package` has a language service for `file`. It goes by the ending of the name, as the engine's
/// own choice of a service does.
fn speaks(package: &RuntimePackage, file: &ShownFile) -> bool {
    let ending = Path::new(&file.path).extension().map(|ending| format!(".{}", ending.to_string_lossy()));
    applies(project_of(package).as_ref(), &file.project)
        && ending.is_some_and(|ending| {
            let mut services = package.entries.iter().filter(|entry| entry.live() && entry.entry["kind"] == "lsp");
            services.any(|entry| entry.entry["server"]["extensionToLanguage"].get(&ending).is_some())
        })
}

const fn transport_of(endpoint: &ConnectorEndpoint) -> ConnectorTransport {
    match endpoint {
        ConnectorEndpoint::Http { .. } => ConnectorTransport::Http,
        ConnectorEndpoint::Stdio { .. } => ConnectorTransport::Stdio,
        ConnectorEndpoint::LocalApp { .. } => ConnectorTransport::LocalAppBundle,
        ConnectorEndpoint::Container { .. } => ConnectorTransport::DockerContainer,
    }
}

/// Writes the files of a tree, whose folder is named by the digest of what it holds: one that is already there with
/// the same content is left alone. Admission proved every path relative and contained.
fn write_tree(Tree { root, files, programs }: &Tree<'_>) -> Result<(), CustomizationError> {
    for (path, content) in *files {
        let target = root.join(path);
        if !matches!(read_raw(&target), Ok(RawReadOutcome::Bytes(held)) if held == *content) {
            write_durable(&target, content, Confidentiality::Ordinary, &PlatformWriteHardening)
                .map_err(CustomizationError::FilesUnwritten)?;
        }
        if programs.contains(path.as_str()) {
            make_executable(&target).map_err(|error| unwritten(classify(&error)))?;
        }
    }
    Ok(())
}

const fn unwritten(failure: StorageFailure) -> CustomizationError {
    CustomizationError::FilesUnwritten(MutationFailure::definite(failure))
}

/// Puts the text of every live skill where `snapshot` tells the engine to find it, before the engine
/// is told. The files beside it stay in the package, where the extension has the model read them. A package
/// whose files are not there contributes nothing to read and is left as it is.
fn project_skills(snapshot: &ExtensionRuntimeSnapshotV1) -> Result<(), CustomizationError> {
    let text = |entry: &RuntimeEntry, field: &str| entry.entry.get(field).and_then(Value::as_str).map(str::to_owned);
    let sources = snapshot.packages.iter().flat_map(|package| {
        let live = package.entries.iter().filter(|entry| entry.live());
        let skills = live.filter(|entry| text(entry, "kind").as_deref() == Some("skill"));
        skills.map(|entry| text(entry, "sourcePath").map(|path| Path::new(&package.package_root).join(path)))
    });
    // The snapshot lists one directory for each live skill, in this same order.
    for (source, projected) in sources.zip(&snapshot.enabled_skill_dirs) {
        let Some(source) = source else { continue };
        let Ok(RawReadOutcome::Bytes(content)) = read_raw(&source) else { continue };
        let files = BTreeMap::from([(String::from("SKILL.md"), content)]);
        write_tree(&Tree { root: PathBuf::from(&projected.dir), files: &files, programs: BTreeSet::new() })?;
    }
    Ok(())
}

fn content_of(package: &LedgerPackage) -> ContentDigest {
    package.content.unwrap_or_else(|| ContentDigest::new(package.manifest_digest))
}

/// The places of the data root `snapshot` belongs to, in the storage the desktop composes (isolated
/// under the data root).
fn package_roots(snapshot: &ExtensionRuntimeSnapshotStore) -> Option<PackageRoots> {
    let relative = Path::new(relative_path(LayoutKey::RuntimeSnapshot));
    let path = snapshot.path();
    if !path.ends_with(relative) {
        return None;
    }
    let root = path.ancestors().nth(relative.components().count())?;
    let layout = DataRootLayout { channel: crate::BUILD_CHANNEL, root: DataRoot::new(root.to_path_buf()).ok()? };
    let layout = resolve_data_layout(&layout).ok()?;
    let input = EngineStorageInput {
        layout: &layout,
        roots: &EngineStorageRoots::IsolatedUnderDataRoot,
        database_override: None,
    };
    let paths = resolve_engine_storage_paths(&input).ok()?;
    Some(PackageRoots {
        plugin_data: paths.data_home,
        packages: layout.path(LayoutKey::Packages).to_path_buf(),
        runtime: layout.path(LayoutKey::Runtime).to_path_buf(),
        credentials: layout.path(LayoutKey::PackageSecrets).to_path_buf(),
        video_cuts: layout.path(LayoutKey::ConnectorRuntime).join(VIDEO_CUTS),
        catalog: layout.path(LayoutKey::CatalogChannels).to_path_buf(),
        data_root: root.to_path_buf(),
    })
}

/// The ledger's name for a supervisor trip.
const fn ledger_reason(reason: TripReason) -> HostCodeTripReason {
    match reason {
        TripReason::ImportCrash => HostCodeTripReason::LoadFailed,
        TripReason::HandshakeTimeout => HostCodeTripReason::StartupStall,
        TripReason::HeartbeatStall => HostCodeTripReason::HeartbeatLost,
        TripReason::UncaughtException | TripReason::SidecarUnexpectedExit | TripReason::RepeatedCrashThreshold => {
            HostCodeTripReason::EngineExit
        }
    }
}

/// The supervisor's name for a trip the ledger recorded.
const fn supervisor_reason(reason: HostCodeTripReason) -> TripReason {
    match reason {
        HostCodeTripReason::LoadFailed | HostCodeTripReason::IncompleteStart | HostCodeTripReason::ReservedId => {
            TripReason::ImportCrash
        }
        HostCodeTripReason::StartupStall => TripReason::HandshakeTimeout,
        HostCodeTripReason::HeartbeatLost => TripReason::HeartbeatStall,
        HostCodeTripReason::EngineExit => TripReason::SidecarUnexpectedExit,
    }
}

impl ExtensionsHost {
    /// Opens the ledger's runtime view: interrupted transactions are rolled back, quarantines the
    /// ledger recorded are restored, and every committed transaction republishes the runtime
    /// snapshot before it is finished. A ledger that could not be opened stays reported; nothing
    /// pretends it is empty.
    pub fn open(
        ledger: crate::composition::PackagesLedger,
        snapshot: ExtensionRuntimeSnapshotStore,
        generation: EngineGeneration,
        clock: &dyn ClockPort,
    ) -> Self {
        let mut supervisor = HostCodeSupervisor::new(SupervisorPolicy::default());
        supervisor.engine_started(generation, clock);
        let crate::composition::PackagesLedger { existing, create } = ledger;
        let ledger = match existing {
            Ok(Some(db)) => Ledger::Open(Box::new(db)),
            Ok(None) => Ledger::NotCreated,
            Err(error) => Ledger::Unavailable(error),
        };
        let roots = package_roots(&snapshot);
        let now = clock.now_utc();
        let mut host = Self {
            ledger,
            create,
            snapshot,
            roots,
            configuration: ConfigurationUse::default(),
            supervisor,
            unsaved: Vec::new(),
            manifest_scans: Cell::new(0),
            looks: 0,
            last_seen: now,
            unloaded: HashMap::new(),
            not_loaded: None,
            to_load: None,
            connectors: BTreeMap::new(),
            reported: BTreeMap::new(),
            instances: BTreeMap::new(),
            services: CustomizationServices::default(),
            runtime: None,
            shelf: CatalogShelf::default(),
            consents: BTreeMap::new(),
            requested: Vec::new(),
            running: Vec::new(),
            removals: HashMap::new(),
            skills: SkillConsents::default(),
            asked_skills: Vec::new(),
            usable: HashSet::new(),
            on: Vec::new(),
            turned: Vec::new(),
            left: Vec::new(),
            signing_in: None,
            shown: Vec::new(),
            credentials: Arc::default(),
            attempts: HashMap::new(),
            committed: Committed::default(),
            recovery: LedgerRecovery::default(),
            not_preinstalled: Vec::new(),
        };
        host.recover(now, true);
        host
    }

    fn observe(&mut self, at: UtcTimestamp) {
        if at > self.last_seen {
            self.last_seen = at;
        }
    }

    /// Reads the committed rows and the runtime snapshot they derive.
    fn read_committed(&self, db: &PackagesDb) -> Result<Committed, PackagesDbError> {
        let packages = db.installed_packages()?;
        self.manifest_scans.set(self.manifest_scans.get() + packages.len() as u64);
        let mut trust = BTreeMap::new();
        for package in &packages {
            if let InstallScope::Project { project_id } = &package.key.scope
                && let Some(record) = db.project_trust(project_id)?
            {
                trust.insert(project_id.clone(), record.decision);
            }
        }
        // A store outside any data root layout has no engine data home to name.
        let plugin_data = &self.roots.as_ref().ok_or(PackagesDbError::InvalidInput)?.plugin_data;
        let unavailable = HashSet::new();
        let snapshot = db.runtime_snapshot(&RuntimeSnapshotInputs {
            plugin_data,
            // Only per-platform trees depend on the host, and admission refuses them.
            platform: None,
            trust_prompt_version: TRUST_PROMPT_VERSION,
            unavailable_entries: &unavailable,
        })?;
        let mut host_code_granted = HashSet::new();
        for package in
            snapshot.packages.iter().filter(|package| package.grants.iter().any(|grant| grant == HOST_CODE_CAPABILITY))
        {
            host_code_granted.insert(key_of(package).ok_or(PackagesDbError::Integrity)?);
        }
        // A record this build cannot read authorizes nothing; it stays in the ledger as it is.
        let connections = db
            .connections()?
            .into_iter()
            .filter_map(|row| Some((row.package, ConnectionRecordV1::read(&row.record_json).ok()?)))
            .collect();
        let builtin = db.builtin_policy()?.and_then(|document| serde_json::from_str(&document).ok());
        let builtin = builtin.unwrap_or_default();
        Ok(Committed { packages, trust, host_code_granted, connections, snapshot: Some(snapshot), builtin })
    }

    /// Reads the committed rows again. A ledger that cannot be read is reported and the rows read
    /// before stay: a read failure is never shown, or published, as an empty ledger.
    fn reload(&mut self) -> Result<(), CustomizationError> {
        let Ledger::Open(db) = &self.ledger else { return Ok(()) };
        let committed = self.read_committed(db)?;
        let before = std::mem::replace(&mut self.committed, committed);
        self.note_to_load(&before);
        self.note_turned();
        Ok(())
    }

    /// Notes what an engine that runs takes up only by loading its configuration again: another content of a
    /// skill it has, and whatever a cloud part says. Other code of a package it takes only in another engine. The
    /// rest of a change its extension follows by itself (`ledgerDelta` of the released client).
    fn note_to_load(&mut self, before: &Committed) {
        let was = |key: &PackageKey| before.packages.iter().find(|row| row.key == *key);
        let packages = &self.committed.packages;
        let changed = packages.iter().filter(|is| loads_again(was(&is.key), Some(is)));
        let mut changed: HashSet<_> = changed.map(|package| package.key.clone()).collect();
        let mut gone = before.packages.iter().filter(|was| packages.iter().all(|is| is.key != was.key));
        let is_less = gone.any(|was| loads_again(Some(was), None));

        let (had, has) = (before.host_code(), self.committed.host_code());
        let codes = had.keys().chain(has.keys()).filter(|code| had.get(code) != has.get(code));
        let codes: HashSet<_> = codes.map(|(key, _)| key.clone()).collect();
        let is_code = !codes.is_empty();
        changed.extend(codes.into_iter().filter(|key| packages.iter().any(|package| package.key == *key)));
        if is_code || is_less || !changed.is_empty() {
            let noted = self.to_load.get_or_insert_default();
            noted.packages.extend(changed);
            noted.is_code |= is_code;
        }
    }

    /// Has the engines that run load what is noted, now that it is published.
    fn load_noted(&mut self) {
        let Some(ToLoad { packages, is_code }) = self.to_load.take() else { return };
        let builtin = self.committed.builtin.engine_config();
        match self.services.launcher.as_ref().and_then(|launcher| launcher.load_packages(builtin, is_code)) {
            Some(change) => self.unloaded.extend(packages.into_iter().map(|package| (package, change))),
            None => {
                self.unloaded.clear();
                self.not_loaded = None;
            }
        }
    }

    /// Has the engines that run load the user's own configuration, where it says something else by now.
    pub fn follow_configuration(&mut self) {
        let Some(launcher) = self.services.launcher.clone() else { return };
        let builtin = self.committed.builtin.engine_config();
        if self.configuration.handed(launcher.hand_over_configuration(builtin.clone())) {
            // It is no other code of a package, so the engine that runs can load it.
            self.configuration.asked(launcher.load_packages(builtin, false));
        }
    }

    /// Decides anew which packages may run, and hands out their credentials. Returns the connectors that were on.
    fn decide_usable(&mut self) -> Vec<ConnectorTurn> {
        // What was last seen of a connector takes it from nobody: only by running it is it seen to ask for a
        // sign-in, and that sign-in is made through it.
        let rows: Vec<_> = self.committed.packages.iter().map(|package| self.inputs(package, None)).collect();
        let projection = project_runtime(&rows);
        let keys = projection.runtime_packages().into_iter();
        self.usable = keys.map(|package| PackageKey { id: package.id.clone(), scope: package.scope.clone() }).collect();
        self.keep_credentials();
        let on = self.connectors_on().filter_map(|(package, connector)| turned_on(package, &connector)).collect();
        std::mem::replace(&mut self.on, on)
    }

    /// The packages that may run, as the engine sees them.
    fn in_use(&self) -> impl Iterator<Item = &RuntimePackage> {
        let packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        packages.filter(|package| key_of(package).is_some_and(|key| self.usable.contains(&key)))
    }

    /// The connectors that may run, each with its package.
    fn connectors_on(&self) -> impl Iterator<Item = (&RuntimePackage, ConnectorDefinition)> {
        self.in_use().flat_map(|package| connectors_of(package).into_iter().map(move |connector| (package, connector)))
    }

    /// Notes which connectors are on now that were not before, and the other way round. Of one that turned more
    /// than once only the last counts.
    fn note_turned(&mut self) {
        let before = self.decide_usable();
        let off = before.iter().filter(|was| !self.on.iter().any(|is| is.is_about(was)));
        let off = off.map(|was| ConnectorTurn { is_on: false, ..was.clone() });
        let on = self.on.iter().filter(|is| !before.contains(is)).cloned();
        for turn in off.chain(on).collect::<Vec<_>>() {
            for earlier in [&mut self.turned, &mut self.left] {
                earlier.retain(|earlier| !earlier.is_about(&turn));
            }
            self.turned.push(turn);
        }
    }

    /// The connectors that turned, if any did, and what tells the engine of them. They are on their way once
    /// [`Self::told_turned`] says so; what comes back of them, or never went, is for [`Self::tell_again`].
    pub fn turned(&self) -> Option<(Vec<ConnectorTurn>, impl FnOnce() -> Vec<ConnectorTurn> + Send + 'static)> {
        let launcher = self.services.launcher.clone();
        let (turned, on) = (self.turned.clone(), self.launches());
        let told = turned.clone();
        let tell = move || launcher.map_or_else(Vec::new, |launcher| launcher.follow(&told, &on));
        (!turned.is_empty()).then_some((turned, tell))
    }

    /// What has the connectors that are on run in the `folders` the engine has just opened. What comes back of
    /// them is for [`Self::tell_again`].
    pub fn opened_in(&self, folders: Vec<CanonicalDirectory>) -> impl FnOnce() -> Vec<ConnectorTurn> + Send + 'static {
        let (launcher, on) = (self.services.launcher.clone(), self.launches());
        move || launcher.map_or_else(Vec::new, |launcher| launcher.opened(&folders, &on))
    }

    /// The connectors that are on, with what each is started from.
    pub fn launches(&self) -> Vec<ConnectorLaunch> {
        self.connectors_on().map(|(package, connector)| self.launch_of(package, connector, None)).collect()
    }

    /// The programs of the user the installed `package` says it needs.
    pub fn programs_needed_by(&self, package: &RuntimePackage) -> Vec<String> {
        let read = |key| self.existing().ok()??.programs_needed_by(&key).ok();
        key_of(package).and_then(read).unwrap_or_default()
    }

    fn launch_of(
        &self,
        package: &RuntimePackage,
        connector: ConnectorDefinition,
        directory: Option<CanonicalDirectory>,
    ) -> ConnectorLaunch {
        let held = self.credentials.held();
        let value = |reference: &str| {
            let path = reference.strip_prefix("{file:")?.strip_suffix('}')?;
            held.iter().find(|credential| credential.path == path).map(|credential| credential.value.clone())
        };
        let refs = package.secret_refs.iter();
        let credentials = refs.filter_map(|(id, reference)| Some((id.clone(), value(reference)?))).collect();
        ConnectorLaunch { package: package.clone(), connector, credentials, directory }
    }

    pub fn told_turned(&mut self) {
        self.turned.clear();
    }

    /// Keeps `left`, which the engine did not follow everywhere, until [`Self::turned_again`].
    pub fn tell_again(&mut self, left: Vec<ConnectorTurn>) {
        self.left.extend(left);
    }

    /// Has the engine told once more of what is [left](Self::tell_again), unless it turned again meanwhile.
    /// Returns whether there is anything to tell.
    pub fn turned_again(&mut self) -> bool {
        for turn in std::mem::take(&mut self.left) {
            let now = self.on.iter().find(|is| is.is_about(&turn));
            let still_is = if turn.is_on { now == Some(&turn) } else { now.is_none() };
            if still_is && !self.turned.iter().any(|later| later.is_about(&turn)) {
                self.turned.push(turn);
            }
        }
        !self.turned.is_empty()
    }

    /// Whether what waits for the user in `folder` under the name of `turn` waits in that connector. Where
    /// nobody knows the folder, it does as long as no other one of that name is on.
    pub fn waits_in(&self, turn: &ConnectorTurn, folder: Option<&CanonicalDirectory>) -> bool {
        match (folder, &self.services.launcher) {
            (Some(folder), Some(launcher)) => launcher.runs(turn, folder),
            (Some(folder), None) => applies(turn.project.as_ref(), folder),
            (None, _) => !self.on.iter().any(|is| is.name == turn.name),
        }
    }

    /// Of the files the windows show `now`, those opened since the last look that a language service the user
    /// has switched on is for. Switching one on opens nothing: it waits for the next file.
    pub fn opened(&self, now: &[ShownFile]) -> Vec<ShownFile> {
        let packages = self.committed.snapshot.as_ref().map_or(&[][..], |snapshot| &snapshot.packages);
        let opened = now.iter().filter(|file| !self.shown.contains(file));
        opened.filter(|file| packages.iter().any(|package| speaks(package, file))).cloned().collect()
    }

    /// The windows were looked at, and whoever has to know was told.
    pub fn saw(&mut self, shown: Vec<ShownFile>) {
        self.shown = shown;
    }

    /// Hands out the credentials of the packages that may run, as they are now.
    fn keep_credentials(&self) {
        let Some(roots) = &self.roots else { return };
        let live = self.in_use().filter(|package| package.entries.iter().any(RuntimeEntry::live));
        let held = live.filter_map(|package| Some((key_of(package)?, package))).flat_map(|(key, package)| {
            let own = package.secret_refs.values();
            own.filter_map(|reference| own_credential(&roots.credentials, &key, reference)).collect::<Vec<_>>()
        });
        // One file may serve two needs of its package; the table an engine gets names it once.
        let by_path: BTreeMap<String, PackageCredential> = held.map(|held| (held.path.clone(), held)).collect();
        self.credentials.keep(by_path.into_values().collect());
    }

    /// The credentials of the packages, for whoever starts engines. They stay the same ones when the
    /// ledger is opened again.
    pub fn package_credentials(&self) -> Arc<PackageCredentials> {
        Arc::clone(&self.credentials)
    }

    /// Rolls back interrupted transactions and republishes-then-finishes committed ones. The
    /// startup pass also restores recorded quarantines and republishes the snapshot from the
    /// recovered ledger first.
    fn recover(&mut self, now: UtcTimestamp, startup: bool) {
        let report = match &self.ledger {
            Ledger::Open(db) => db.recover_incomplete_transactions(now),
            Ledger::NotCreated | Ledger::Unavailable(_) => return,
        };
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                self.ledger = Ledger::Unavailable(error);
                return;
            }
        };
        self.recovery.aborted += report.aborted.len();
        let first_read = match &self.ledger {
            Ledger::Open(db) => self.read_committed(db).and_then(|committed| {
                let quarantined = if startup { db.load_quarantined_packages()? } else { Vec::new() };
                Ok((committed, quarantined))
            }),
            Ledger::NotCreated | Ledger::Unavailable(_) => return,
        };
        let (committed, quarantined) = match first_read {
            Ok(read) => read,
            Err(error) => {
                // Nothing was read before to keep: the ledger is reported, never shown as empty.
                self.ledger = Ledger::Unavailable(error);
                return;
            }
        };
        self.committed = committed;
        if startup {
            let restored = quarantined.into_iter().map(|quarantined| {
                let state = QuarantineState::Tripped {
                    reason: supervisor_reason(quarantined.reason),
                    tripped_at: quarantined.tripped_at,
                    attempts: quarantined.crash_count,
                };
                (quarantined.package.id, state)
            });
            self.supervisor = std::mem::take(&mut self.supervisor).with_quarantines(restored);
            self.publish(report.proof()).ok();
        }
        // An engine that starts later is told of all of them.
        self.decide_usable();
        for committed in report.pending {
            if self.publish(committed.proof()).is_ok()
                && let Ledger::Open(db) = &self.ledger
                && db.finish(committed, now).is_ok()
            {
                self.recovery.republished += 1;
            }
        }
    }

    pub const fn recovery(&self) -> LedgerRecovery {
        self.recovery
    }

    /// How many package manifests were read from the ledger so far.
    pub const fn manifest_scans(&self) -> u64 {
        self.manifest_scans.get()
    }

    /// The open ledger, or `None` when this data root has none yet.
    fn existing(&self) -> Result<Option<&PackagesDb>, CustomizationError> {
        match &self.ledger {
            Ledger::Open(db) => Ok(Some(db)),
            Ledger::NotCreated => Ok(None),
            Ledger::Unavailable(error) => Err(CustomizationError::LedgerUnavailable(*error)),
        }
    }

    /// The ledger a change writes to, created (and recovered) on the first change.
    fn db(&mut self, at: UtcTimestamp) -> Result<&PackagesDb, CustomizationError> {
        if matches!(self.ledger, Ledger::NotCreated) {
            self.ledger = match (self.create)() {
                Ok(db) => Ledger::Open(Box::new(db)),
                Err(error) => return Err(CustomizationError::LedgerUnavailable(error)),
            };
            self.recover(at, false);
        }
        match &self.ledger {
            Ledger::Open(db) => Ok(db),
            Ledger::NotCreated => Err(CustomizationError::SnapshotUnpublished),
            Ledger::Unavailable(error) => Err(CustomizationError::LedgerUnavailable(*error)),
        }
    }

    pub fn is_tombstoned(&self, id: &PackageId) -> Result<bool, CustomizationError> {
        Ok(self.existing()?.map(|db| db.is_tombstoned(id)).transpose()?.unwrap_or(false))
    }

    /// Writes a consistent copy of the open ledger into the backups folder of its data root and says
    /// where it is, or `None` when this data root has no ledger yet.
    pub fn back_up(&self, at: UtcTimestamp) -> Result<Option<PathBuf>, CustomizationError> {
        Ok(self.existing()?.map(|db| db.backup(at)).transpose()?)
    }

    fn trust_of(&self, package: &LedgerPackage) -> ProjectTrustState {
        let InstallScope::Project { project_id } = &package.key.scope else { return ProjectTrustState::NotRequired };
        match self.committed.trust.get(project_id) {
            Some(TrustDecision::Trusted) => ProjectTrustState::Trusted,
            Some(_) => ProjectTrustState::Denied,
            None => ProjectTrustState::Undecided,
        }
    }

    /// What the package's validated definition asks the user to consent to: running host code. It
    /// waits until the user granted it for the installed definition.
    fn consent_of(&self, package: &LedgerPackage) -> McpSkillConsentState {
        let host_code = package.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin);
        match (host_code, self.committed.host_code_granted.contains(&package.key)) {
            (false, _) => McpSkillConsentState::NotRequired,
            (true, true) => McpSkillConsentState::Granted,
            (true, false) => McpSkillConsentState::Pending,
        }
    }

    /// What decides the state of `package`, of whose connector `seen` is the last that was seen.
    fn inputs(&self, package: &LedgerPackage, seen: Option<ConnectorFacts>) -> PackageRuntimeInputs {
        let has_connector = package.components.iter().any(|component| component.kind == LedgerComponentKind::Mcp);
        let connector = if !has_connector {
            ConnectorHealth::NotApplicable
        } else if !self.unmet(&package.key).is_empty() {
            // The ledger's own answer: whether an instance runs has no part in it.
            ConnectorHealth::NeedsAuth
        } else {
            seen.map_or(ConnectorHealth::Starting, |facts| facts.health)
        };
        PackageRuntimeInputs {
            package: InstalledPackage {
                id: package.key.id.clone(),
                scope: package.key.scope.clone(),
                content: content_of(package),
                enabled: package.enabled,
            },
            commit: RowCommit::Committed,
            trust: self.trust_of(package),
            consent: self.consent_of(package),
            quarantine: self.supervisor.quarantine_state(&package.key.id),
            connector,
            loaded: (!self.unloaded.contains_key(&package.key)).then(|| content_of(package)),
        }
    }

    /// The one runtime projection every channel reads, over the committed rows as last read.
    fn projection(&self) -> ExtensionRuntimeProjection {
        let rows = self.committed.packages.iter();
        let rows = rows.map(|package| self.inputs(package, self.connector_facts(&package.key.id)));
        project_runtime(&rows.collect::<Vec<_>>())
    }

    /// [`Self::view`] with its place among all of them: looks reach the pages over lanes and may arrive in
    /// another order than they were taken in.
    pub(super) fn look(&mut self) -> ExtensionsLook {
        self.looks += 1;
        ExtensionsLook { number: self.looks, view: self.view() }
    }

    /// A copy of the committed packages and their states for reading.
    pub fn view(&self) -> ExtensionsView {
        let projection = self.projection();
        let packages = self.committed.packages.iter().map(|package| {
            let state = projection
                .packages
                .iter()
                .find(|row| row.package.id == package.key.id && row.package.scope == package.key.scope)
                .map_or(PackageRuntimeState::Disabled, |row| row.state);
            let connector = self.connector_facts(&package.key.id);
            let transport = self
                .runtime_package(&package.key)
                .and_then(|package| connectors_of(package).first().map(|connector| transport_of(&connector.endpoint)));
            let quarantine = self.supervisor.quarantine_state(&package.key.id);
            PackageView {
                state,
                trouble: self.trouble(&package.key, state, connector),
                connector,
                transport,
                failed_to_load: self.failed_to_load(&package.key),
                quarantined: matches!(quarantine, QuarantineState::Tripped { .. }),
                awaits_project_trust: self.trust_of(package) == ProjectTrustState::Undecided,
                options: self.runtime_package(&package.key).map(options_of).unwrap_or_default(),
                update: self.update_of(package),
                is_withdrawn: self.is_withdrawn(package),
                package: package.clone(),
            }
        });
        let consents = self.consents.iter().map(|(window, waiting)| {
            let key = PackageKey { id: waiting.definition.id.clone(), scope: waiting.scope.install_scope() };
            let definition = Arc::clone(&waiting.definition);
            (*window, ConsentView { key, definition, notices: waiting.notices.clone() })
        });
        let requested = self.requested.iter().map(|asked| RequestedView {
            request: asked.request.clone(),
            definition: Arc::new(asked.offer.package.definition.clone()),
            directory: asked.subject.project.clone(),
        });
        ExtensionsView {
            packages: packages.collect(),
            catalog: self.offered(),
            shelf: self
                .shelf
                .set
                .as_ref()
                .map(|_| self.shelf.packages.iter().map(|offer| offer.definition.id.clone()).collect()),
            consents: consents.collect(),
            requested: requested.collect(),
            skills: self.asked_skills.clone(),
            configuration: self.configuration.in_effect(),
            turned: self.turned.clone(),
            builtin: self.committed.builtin.clone(),
            is_not_loaded: self.not_loaded.is_some(),
            is_unreadable: matches!(self.ledger, Ledger::Unavailable(_)),
        }
    }

    /// Writes the runtime snapshot the ledger derived from the rows last read, which `proof` shows
    /// are committed.
    fn publish(&self, proof: &LedgerCommit) -> Result<(), CustomizationError> {
        let snapshot = self.committed.snapshot.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let Ledger::Open(db) = &self.ledger else { return Err(CustomizationError::SnapshotUnpublished) };
        project_skills(snapshot)?;
        self.snapshot.publish_typed(proof, snapshot).map_err(|_| CustomizationError::SnapshotUnpublished)?;
        // What cannot be removed now is with the next change.
        db.sweep_skills(snapshot);
        Ok(())
    }

    /// Says to the engine that starts that nothing is installed, where there is no ledger: nothing was published
    /// then, and without any snapshot it runs none of the connectors of the user's own configuration either.
    pub fn tell_nothing_installed(&self) {
        if matches!(self.ledger, Ledger::NotCreated) {
            // A folder it cannot be written to takes the configuration of the engine no more either, which ends
            // that start.
            self.snapshot.publish_nothing_installed().ok();
        }
    }

    /// Republishes from `committed` and finishes it. A read or publication that fails leaves the
    /// transaction committed and the last good snapshot in place: the next startup's recovery
    /// republishes it.
    fn settle(&mut self, committed: CommittedTx, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.reload()?;
        self.publish(committed.proof())?;
        self.load_noted();
        self.db(at)?.finish(committed, at)?;
        Ok(())
    }

    /// Records the quarantines the ledger does not hold yet, republishing after each.
    fn save_quarantines(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        while let Some(quarantine) = self.unsaved.first().cloned() {
            let committed = self.db(at)?.record_host_code_quarantine_tx(&quarantine)?;
            self.unsaved.remove(0);
            self.settle(committed, at)?;
        }
        Ok(())
    }

    /// Installs (or updates) one package in a single transaction. The package is admitted first:
    /// its definition must pass `PluginPackageV2` admission and the row is derived from it, so a
    /// refused package never reaches, or creates, the ledger.
    pub fn install(&mut self, install: &PackageInstall, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.install_with(install, &[], at)
    }

    /// [`Self::install`] of a package with its files, which are written in the same transaction as far as
    /// they are not there: until it commits no row names them, and the next recovery removes what a crash
    /// left behind.
    fn install_with(
        &mut self,
        install: &PackageInstall,
        trees: &[Tree<'_>],
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        let mut record = admit(install).map_err(CustomizationError::Refused)?;
        self.save_quarantines(at).ok();
        let key = PackageKey { id: record.package_id.clone(), scope: record.scope.install_scope() };
        if let Some(previous) = self.committed.packages.iter().find(|row| row.key == key) {
            // An update keeps the components the user switched; host code follows its consent.
            for component in record.components.iter_mut().filter(|own| own.kind != LedgerComponentKind::HostPlugin) {
                if let Some(held) = previous.components.iter().find(|held| held.entry_id == component.entry_id) {
                    component.enabled = held.enabled;
                }
            }
        }
        let db = self.db(at)?;
        let prepared = db.begin(TxOp::Install, at)?;
        let written = trees.iter().try_for_each(write_tree);
        let committed = match written.and_then(|()| Ok(db.install_package_tx(&prepared, &record, at)?)) {
            Ok(committed) => committed,
            Err(error) => {
                // The prepared entry is rolled back; nothing it would have written is visible.
                db.abort(&prepared, at).ok();
                return Err(error);
            }
        };
        // The new rows carry no trip: the replaced version's quarantine no longer applies.
        self.supervisor.package_upgraded(&record.package_id);
        self.forget_connector(&record.package_id);
        self.settle(committed, at)
    }

    /// Switches a package on or off. The extensions domain decides the command against the
    /// ledger's own rows and commits it through the ledger; what that commit still owes the engine
    /// is handed out by the ledger's recovery and published here at once.
    pub fn set_enabled(&mut self, key: &PackageKey, enabled: bool, at: UtcTimestamp) -> Result<(), CustomizationError> {
        let command = ExtensionsCommand::SetEnabled { id: key.id.clone(), scope: key.scope.clone(), enabled };
        self.switch(key, command, enabled, at)
    }

    /// Switches one component of a package on or off, by its id in the definition. One that goes on takes its
    /// package with it.
    pub fn set_component_enabled(
        &mut self,
        key: &PackageKey,
        entry: String,
        enabled: bool,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        let (id, scope) = (key.id.clone(), key.scope.clone());
        self.switch(key, ExtensionsCommand::SetComponentEnabled { id, scope, entry, enabled }, enabled, at)
    }

    fn switch(
        &mut self,
        key: &PackageKey,
        command: ExtensionsCommand,
        enabled: bool,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let db = self.db(at)?;
        apply_command(&mut db.extension_snapshot()?, command, db)?;
        for owed in db.recover_incomplete_transactions(at)?.pending {
            self.settle(owed, at)?;
        }
        if !enabled {
            self.end_connector(&key.id);
        }
        Ok(())
    }

    /// Saves what the user `typed` for the settings of a package, by the key of each: all of it or, when
    /// one does not fit, none. A connector of the package starts again with it.
    pub fn save_options(
        &mut self,
        key: &PackageKey,
        typed: &BTreeMap<String, Redacted<String>>,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let offered = settings(package.option_defs.as_ref(), &package.secrets);
        let entered = read_entered(&offered, typed).map_err(CustomizationError::Setting)?;
        let options = entered.options.into_iter().map(|(option, value)| (option, value.to_string())).collect();
        let config = PackageConfig { options, secrets: entered.secrets };
        let committed = self.db(at)?.save_package_config(key, &config, at)?;
        self.forget_connector(&key.id);
        self.settle(committed, at)
    }

    /// Ends the sign-in that waits for the user as cancelled. Returns the number of this turn, each one more than the
    /// one before; a sign-in the user asks for takes one as well.
    pub(super) fn end_sign_in(&self) -> u64 {
        self.services.authorizer.as_ref().map_or(0, |authorizer| authorizer.take_turn())
    }

    /// Takes back every credential the packages were given and every sign-in of their connectors the ledger
    /// knows of. A sign-in that still waits for the user ends as cancelled.
    pub(super) fn forget_credentials(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        if self.signing_in.take().is_some()
            && let Some(authorizer) = &self.services.authorizer
        {
            authorizer.take_turn();
        }
        // Whatever was observed of a connector was observed with them.
        self.connectors.clear();
        self.reported.clear();
        self.instances.clear();
        if let Some(runtime) = &self.runtime {
            runtime.retire(|_| true);
        }
        let Some(db) = self.existing()? else { return Ok(()) };
        let committed = db.forget_credentials_tx(at)?;
        self.settle(committed, at)
    }

    /// Uninstalls a package; a preinstalled one leaves a tombstone so it is never reinstalled
    /// behind the user's back.
    pub fn uninstall(&mut self, key: &PackageKey, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let committed = self.db(at)?.uninstall_package_tx(key, at)?;
        // Of what they agreed to before, nothing may bring it back.
        *self.removals.entry(key.clone()).or_default() += 1;
        self.end_connector(&key.id);
        self.settle(committed, at)
    }

    pub fn grant_project_trust(
        &mut self,
        project: ProjectId,
        path: CanonicalDirectory,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let record = ProjectTrustRecord {
            project,
            path,
            decision: TrustDecision::Trusted,
            prompt_version: TRUST_PROMPT_VERSION,
            decided_at: at,
        };
        let committed = self.db(at)?.record_project_trust_tx(&record)?;
        self.settle(committed, at)
    }

    /// Starts one host-code load attempt of a package.
    pub fn begin_host_code(&mut self, attempt: BeginAttempt) -> Result<(), CustomizationError> {
        self.observe(attempt.started_at);
        Ok(self.supervisor.begin_attempt(attempt)?)
    }

    /// Committed rows of `package` that carry host code, the rows a quarantine applies to.
    fn host_code_keys(&self, package: &PackageId) -> Vec<PackageKey> {
        self.committed
            .packages
            .iter()
            .filter(|row| {
                &row.key.id == package
                    && row.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin)
            })
            .map(|row| row.key.clone())
            .collect()
    }

    /// A host-code crash the engine adapter observed; repeated crashes quarantine the package. A
    /// quarantine is recorded in the ledger and the snapshot republished at once, so the engine
    /// stops loading the package now and after a restart.
    pub fn host_code_crashed(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        self.record_crash(report, clock, None)
    }

    /// The computer goes to sleep: the code of a package is not held to what it does not do meanwhile.
    pub fn system_sleeps(&mut self) {
        self.supervisor.notify_system_sleep();
    }

    /// The computer woke, and the code of the packages has some time to find its feet.
    pub fn system_woke(&mut self, clock: &dyn ClockPort) {
        self.supervisor.notify_system_wake(clock);
    }

    /// What the supervisor makes of the code of the packages in `engines`, those that run, each with how often it
    /// gave a sign of life so far. It is for [`Self::record`] to keep, which needs the disk.
    pub(super) fn look_at_code(
        &mut self,
        engines: &BTreeMap<EngineGeneration, u64>,
        clock: &dyn ClockPort,
    ) -> Vec<SupervisorEvent> {
        self.supervisor.look(engines, clock)
    }

    /// [`Self::host_code_crashed`], recorded as `reason` when the engine named it itself.
    fn record_crash(
        &mut self,
        report: &CrashReport,
        clock: &dyn ClockPort,
        reason_given: Option<HostCodeTripReason>,
    ) -> Vec<SupervisorEvent> {
        let events = self.supervisor.report_crash(report, clock);
        self.record(&events, clock.now_utc(), reason_given);
        events
    }

    /// Records what the supervisor found `at` that time.
    pub(super) fn record(
        &mut self,
        events: &[SupervisorEvent],
        at: UtcTimestamp,
        reason_given: Option<HostCodeTripReason>,
    ) {
        self.observe(at);
        for event in events {
            match event {
                SupervisorEvent::AttemptFailed { attempt, .. } => {
                    self.record_phase(attempt, HostCodePhase::Failed).ok();
                }
                SupervisorEvent::AttemptHealthy { attempt } => {
                    self.record_phase(attempt, HostCodePhase::Healthy).ok();
                }
                _ => {}
            }
        }
        for event in events {
            let SupervisorEvent::PackageQuarantined {
                package,
                state: QuarantineState::Tripped { reason, tripped_at, .. },
            } = event
            else {
                continue;
            };
            let attempts: Vec<HostCodeAttemptId> = events
                .iter()
                .filter_map(|event| match event {
                    SupervisorEvent::AttemptFailed { attempt, package: failed, .. } if failed == package => {
                        Some(attempt.clone())
                    }
                    _ => None,
                })
                .collect();
            self.end_connector(package);
            for key in self.host_code_keys(package) {
                self.unsaved.push(HostCodeQuarantine {
                    package: key,
                    reason: reason_given.unwrap_or(ledger_reason(*reason)),
                    attempts: attempts.clone(),
                    at: *tripped_at,
                });
            }
        }
        // A quarantine the ledger refuses now stays queued and is retried before the next change. It counts
        // all the same.
        self.save_quarantines(at).ok();
        self.note_turned();
    }

    /// Lets a quarantined package load again: the ledger clears the trip and the engine reads the
    /// package from the snapshot republished with it.
    pub fn reset_quarantine(&mut self, id: &PackageId) -> Result<(), CustomizationError> {
        if !matches!(self.supervisor.quarantine_state(id), QuarantineState::Tripped { .. }) {
            return Err(SupervisorError::NotQuarantined.into());
        }
        let at = self.last_seen;
        self.unsaved.retain(|quarantine| &quarantine.package.id != id);
        for key in self.host_code_keys(id) {
            let committed = self.db(at)?.clear_host_code_quarantine_tx(&key, at)?;
            self.settle(committed, at)?;
        }
        self.supervisor.reenable(id)?;
        self.note_turned();
        Ok(())
    }

    /// Every engine that runs works by the packages as they were with `change`. Returns whether one waited for
    /// that.
    pub fn engine_loaded(&mut self, change: u64) -> bool {
        let is_configured = self.configuration.loaded(change);
        let waited = self.unloaded.len();
        self.unloaded.retain(|_, wanted| *wanted > change);
        let failed = self.not_loaded.take_if(|failed| *failed <= change);
        is_configured || self.unloaded.len() < waited || failed.is_some()
    }

    /// An engine that runs could not load the packages as they were with `change`. Returns whether that is news.
    pub fn engine_failed(&mut self, change: u64) -> bool {
        let news = self.not_loaded < Some(change);
        self.not_loaded = self.not_loaded.max(Some(change));
        news
    }

    /// Whether what waits for `package` is an engine that could not load it.
    fn failed_to_load(&self, package: &PackageKey) -> bool {
        self.unloaded.get(package).is_some_and(|wanted| Some(*wanted) <= self.not_loaded)
    }

    /// What the user changed about the abilities the engine brings itself.
    pub fn builtin(&self) -> &BuiltinPolicy {
        &self.committed.builtin
    }

    /// Changes them once more, for the next message of every chat.
    pub fn edit_builtin(&mut self, edit: &BuiltinEdit, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let policy = self.committed.builtin.with(edit);
        if policy == self.committed.builtin {
            return Ok(());
        }
        let document = serde_json::to_string(&policy).map_err(|_| PackagesDbError::Integrity)?;
        self.db(at)?.save_builtin_policy_tx(&document, at)?;
        self.committed.builtin = policy;
        self.to_load.get_or_insert_default();
        self.load_noted();
        Ok(())
    }

    pub fn report_connector(&mut self, id: PackageId, facts: ConnectorFacts) {
        // The engine speaks for its own instance; one a test here started no longer decides.
        self.instances.remove(&id);
        self.reported.insert(id.clone(), facts.health);
        self.connectors.insert(id, facts);
    }

    // ── services and the catalog ─────────────────────────────────────────────────────────────

    /// Connects what the Customization Center needs from outside; `runtime` runs the connectors of
    /// this computer when there is a launcher for them.
    pub fn connect(&mut self, services: CustomizationServices, runtime: Option<ConnectorRuntime>) {
        let trust = services.catalog.as_ref().map(|source| CatalogTrustState::new(source.roots.clone()));
        self.shelf = CatalogShelf { trust, ..CatalogShelf::default() };
        self.services = services;
        self.runtime = runtime;
    }

    /// Offers what was published before, until a refresh has what is published now: what the app came with, and
    /// in its place what was kept of the last refresh unless that is older. Asks nothing of the network.
    pub(super) fn take_up_kept_catalog(&mut self) {
        let Some(source) = self.services.catalog.clone().filter(|_| self.shelf.set.is_none()) else { return };
        let read = |path: &PathBuf| match read_raw(path) {
            Ok(RawReadOutcome::Bytes(file)) => kept_catalog::read(&file),
            Ok(RawReadOutcome::Missing) | Err(_) => None,
        };
        let kept = self.roots.as_ref().and_then(|roots| read(&roots.catalog));
        for KeptCatalog { publication, anchor } in source.shipped.and_then(kept_catalog::read).into_iter().chain(kept) {
            let Some(mut trust) = self.shelf.trust.clone() else { return };
            // One that does not hold leaves the shelf as it is: the refresh brings another.
            if let Ok(set) = trust.restore(&publication, anchor.as_ref(), self.last_seen, source.verifier.as_ref())
                && !self.is_behind(&trust, &set)
                && self.fill_shelf(set).is_ok()
            {
                self.shelf.trust = Some(trust);
            }
        }
    }

    /// Whether the ledger saw a later one of the documents of `set` than are in it.
    fn is_behind(&self, trust: &CatalogTrustState, set: &CoherentCatalogSet) -> bool {
        let Ledger::Open(db) = &self.ledger else { return false };
        let documents = [
            ("trust", trust.committed_trust().map(|held| held.document.sequence)),
            ("advisories", trust.committed_advisories().map(|held| held.document.sequence)),
            ("snapshot", Some(set.snapshot.sequence)),
            ("channel:stable", Some(set.metadata.sequence)),
        ];
        documents.into_iter().any(|(document, sequence)| match db.channel_state(document) {
            Ok(seen) => seen.is_some_and(|seen| Some(seen.sequence) > sequence),
            Err(_) => true,
        })
    }

    fn fill_shelf(&mut self, set: CoherentCatalogSet) -> Result<(), CustomizationError> {
        let catalog = PluginCatalog::read(&set.payload.body, &set.metadata.target.catalog_version)
            .map_err(CustomizationError::CatalogUnreadable)?;
        self.shelf.packages = catalog.packages.into_iter().map(Arc::new).collect();
        self.shelf.set = Some(Arc::new(set));
        Ok(())
    }

    /// Takes over what `previous` was connected to. Its connector instances worked for the ledger
    /// that closes with it, so they end.
    pub(super) fn take_over(&mut self, previous: &mut Self) {
        self.looks = previous.looks;
        self.services = previous.services.clone();
        self.shelf = std::mem::take(&mut previous.shelf);
        self.runtime = previous.runtime.take();
        if let Some(runtime) = &self.runtime {
            runtime.retire(|_| true);
        }
        // Whoever was told of a skill counts on what changes about it after that.
        self.skills = std::mem::take(&mut previous.skills);
        self.note_asked_skills(self.last_seen);
        self.credentials = Arc::clone(&previous.credentials);
        self.keep_credentials();
    }

    /// What a refresh asks the published catalog for.
    pub fn catalog_fetch(&self) -> Result<CatalogFetch, CustomizationError> {
        match (&self.services.catalog, &self.shelf.trust) {
            (Some(source), Some(trust)) => {
                Ok(CatalogFetch { http: Arc::clone(&self.services.http), source: source.clone(), trust: trust.clone() })
            }
            _ => Err(CustomizationError::NotConnected("plugin catalog")),
        }
    }

    /// Verifies a fetched publication, records how far it went and offers its packages. One that is
    /// refused leaves the packages offered before, unless it takes back the publication they are of; a newer
    /// revocation or deny-list in it holds.
    pub fn accept_catalog(
        &mut self,
        candidate: &CatalogCandidate,
        clock: &dyn ClockPort,
    ) -> Result<(), CustomizationError> {
        let at = clock.now_utc();
        self.observe(at);
        let (Some(source), Some(mut trust)) = (self.services.catalog.clone(), self.shelf.trust.clone()) else {
            return Err(CustomizationError::NotConnected("plugin catalog"));
        };
        let marks = LedgerMarks { db: self.db(at)?, at, refused: Mutex::new(None) };
        let set = trust.advance(candidate, clock, source.verifier.as_ref(), &marks);
        let refused = *lock(&marks.refused);
        let anchor = trust.anchor().cloned();
        self.shelf.trust = Some(trust);
        if self.shelf.set.as_ref().is_some_and(|set| self.is_taken_back(set, at)) {
            self.shelf.set = None;
            self.shelf.packages.clear();
        }
        let set = set.map_err(|error| refused.map_or(CustomizationError::CatalogUntrusted(error), Into::into))?;
        self.fill_shelf(set)?;
        // Without the copy the next start offers what the app came with until it refreshed.
        if let (Some(roots), Some(file)) = (&self.roots, kept_catalog::write(candidate, anchor.as_ref())) {
            write_durable(&roots.catalog, &file, Confidentiality::Ordinary, &PlatformWriteHardening).ok();
        }
        Ok(())
    }

    /// Whether the trust committed since no longer holds for the publication `set`.
    fn is_taken_back(&self, set: &CoherentCatalogSet, now: UtcTimestamp) -> bool {
        let (Some(trust), Some(source)) = (&self.shelf.trust, &self.services.catalog) else { return false };
        trust.committed_trust().is_some() && trust.vouches_for(set, now, source.verifier.as_ref()).is_err()
    }

    /// Whether the catalog denies the package.
    fn is_denied(&self, definition: &PackageDefinition) -> bool {
        let advisories: Option<&CatalogAdvisoriesV1> =
            self.shelf.trust.as_ref().and_then(|trust| trust.committed_advisories()).map(|held| &held.document);
        advisories.is_some_and(|advisories| {
            advisories.denying_package(&definition.id, &definition.content, &definition.file_digests()).is_some()
        })
    }

    /// The version the catalog has of the installed `package` when it is a newer one.
    fn update_of(&self, package: &LedgerPackage) -> Option<String> {
        let offer = self.shelf.offer(package.key.id.as_str())?.package;
        let version = &offer.definition.version;
        let is_newer = version_less(&package.facts.version, version) && !self.is_denied(&offer.definition);
        is_newer.then(|| version.clone())
    }

    /// Whether the catalog `package` came from does not offer it any more, in any version.
    fn is_withdrawn(&self, package: &LedgerPackage) -> bool {
        let offer = self.shelf.offer(package.key.id.as_str());
        self.shelf.set.is_some()
            && package.is_from_catalog
            && offer.is_none_or(|offer| self.is_denied(&offer.package.definition))
    }

    /// The catalog without what is withdrawn and what is installed as it stands. A package whose code
    /// waits for the user's consent stays: installing it is how the user is asked.
    fn offered(&self) -> Vec<Arc<CatalogPackage>> {
        let stays = |offer: &&Arc<CatalogPackage>| {
            let decision = self.decide(&offer.definition, None, InstallConsent::Package, false);
            !matches!(decision, InstallDecision::Withdrawn | InstallDecision::IsThere)
        };
        self.shelf.packages.iter().filter(stays).cloned().collect()
    }

    /// Decides the install of `definition` for `project`, by what is committed now.
    fn decide(
        &self,
        definition: &PackageDefinition,
        project: Option<&CanonicalDirectory>,
        consent: InstallConsent,
        removed_since: bool,
    ) -> InstallDecision {
        let mut rows = self.committed.packages.iter();
        let held = rows.find(|row| row.key.id == definition.id && row.project_path.as_ref() == project);
        decide_install(&InstallInputs {
            digest: definition.digest,
            runs_code: definition.host_code,
            consent,
            withdrawn: self.is_denied(definition),
            removed_since,
            held: held.map(|row| HeldPackage { digest: row.manifest_digest, consent: self.consent_of(row) }),
        })
    }

    // ── installing ───────────────────────────────────────────────────────────────────────────

    /// The install of `subject` that `account` waits for already, while it has not ended.
    fn on_its_way(&mut self, subject: &InstallSubject, account: AccountEpoch) -> Option<AwaitedInstall> {
        self.running.retain(|run| run.install.end().is_none());
        let same = |run: &&RunningInstall| run.subject == *subject && run.account == account;
        self.running.iter().find(same).map(|run| run.install.clone())
    }

    /// How many hold the only install that has not ended, its own side among them.
    #[cfg(test)]
    pub(super) fn who_hold_the_install(&self) -> usize {
        let mut running = self.running.iter().filter(|run| run.install.end().is_none());
        let (install, other) = (running.next(), running.next());
        assert!(other.is_none(), "two installs are on their way");
        install.map_or(0, |run| Arc::strong_count(&run.install.0))
    }

    /// Takes back the question the user was asked about `subject`, in a window or for a chat: who asks for it
    /// now goes on with the answer whoever asked first waits for.
    fn take_question(&mut self, subject: &InstallSubject) -> InstallAnswer {
        if let Some(at) = self.requested.iter().position(|asked| asked.subject == *subject) {
            return self.requested.remove(at).answer;
        }
        let asked = self.consents.iter().find(|(_, waiting)| waiting.subject() == *subject);
        let asked = asked.map(|(window, _)| *window).and_then(|window| self.consents.remove(&window));
        asked.map(|waiting| waiting.answer).unwrap_or_default()
    }

    /// Starts the install of a catalog package for `window`. One that runs its own code waits for the
    /// user's agreement to exactly this definition (ADR-040#host-code). `open` are the windows there
    /// are; what a closed one was asked is dropped.
    pub fn request_install(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        id: &PackageId,
        scope: LedgerScope,
    ) -> Result<InstallStep, CustomizationError> {
        let offer = self.shelf.offer(id.as_str()).ok_or(CustomizationError::NotOffered)?;
        offer.package.definition.check_names().map_err(CustomizationError::Refused)?;
        let definition = Arc::new(offer.package.definition.clone());
        let subject = subject_of(&definition, project_in(&scope));
        if let Some(install) = self.on_its_way(&subject, account) {
            return Ok(InstallStep::OnItsWay(install));
        }
        let (consent, answer) = (InstallConsent::Package, self.take_question(&subject));
        let asks = self.decide(&definition, project_in(&scope), consent, false) == InstallDecision::AsksUser;
        let source = PackageSource::Catalog(offer);
        let install = PendingConsent { definition, notices: Vec::new(), scope, source, answer };
        if !asks {
            return self.go_on(install, consent, account);
        }
        self.ask(window, open, install);
        Ok(InstallStep::AwaitsConsent)
    }

    /// Asks `window` to agree to a plugin converted from another ecosystem. Nothing of it is written
    /// before (ADR-023#import).
    pub fn request_import(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        plugin: ConvertedPlugin,
        scope: LedgerScope,
    ) -> Result<InstallStep, CustomizationError> {
        let accepted = plugin.accept().map_err(CustomizationError::Import)?;
        let source = PackageSource::Import(accepted.files);
        let definition = Arc::new(accepted.definition);
        let subject = subject_of(&definition, project_in(&scope));
        if let Some(install) = self.on_its_way(&subject, account) {
            return Ok(InstallStep::OnItsWay(install));
        }
        let answer = self.take_question(&subject);
        self.ask(window, open, PendingConsent { definition, notices: accepted.notices, scope, source, answer });
        Ok(InstallStep::AwaitsConsent)
    }

    fn ask(&mut self, window: WindowId, open: &BTreeSet<WindowId>, waiting: PendingConsent) {
        self.consents.retain(|asked, _| open.contains(asked));
        self.consents.insert(window, waiting);
    }

    /// Goes on with an install the user agreed to as `consent` says, unless there is nothing to install.
    fn go_on(
        &mut self,
        agreed: PendingConsent,
        consent: InstallConsent,
        account: AccountEpoch,
    ) -> Result<InstallStep, CustomizationError> {
        let subject = agreed.subject();
        let PendingConsent { definition, scope, source, answer, .. } = agreed;
        match self.decide(&definition, project_in(&scope), consent, false) {
            InstallDecision::Withdrawn => return Err(CustomizationError::Withdrawn),
            InstallDecision::AsksUser => return Err(CustomizationError::ConsentChanged),
            InstallDecision::IsThere => {
                answer.installed();
                return Ok(InstallStep::IsThere);
            }
            InstallDecision::Goes | InstallDecision::Removed => {}
        }
        // The ledger is there before any file is: its next recovery clears what an end in between leaves.
        self.db(self.last_seen)?;
        let roots = self.roots.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let key = PackageKey { id: definition.id.clone(), scope: scope.install_scope() };
        let removals = self.removals.get(&key).copied().unwrap_or_default();
        self.running.push(RunningInstall { subject, account, install: answer.awaited() });
        Ok(InstallStep::Fetch(Box::new(PackageFetch {
            http: Arc::clone(&self.services.http),
            definition,
            source,
            packages: roots.packages.clone(),
            runtime: roots.runtime.clone(),
            order: InstallOrder { scope, consent, removals, answer },
        })))
    }

    /// Takes on the install an engine of `account` asks for in a chat. The card the engine showed is no
    /// agreement this app knows of: nothing is fetched or written before the user confirms it on the page.
    /// One that is on its way or that the user is asked about already is waited for, and not asked about twice.
    pub fn request_from_chat(
        &mut self,
        request: &HubInstallRequest,
        account: AccountEpoch,
    ) -> Result<AwaitedInstall, HubInstallRefusal> {
        // A plugin made in a chat has to be packaged first, which only the kernel can.
        let HubInstallRef::Id { id } = &request.subject else { return Err(HubInstallRefusal::Unavailable) };
        if request.connector.is_some() || self.shelf.packages.is_empty() {
            return Err(HubInstallRefusal::Unavailable);
        }
        let offer = self.shelf.offer(id).ok_or(HubInstallRefusal::Invalid)?;
        let definition = &offer.package.definition;
        if self.is_denied(definition) || definition.check_names().is_err() {
            return Err(HubInstallRefusal::Unavailable);
        }
        let digest = definition.digest;
        if request.shown.as_ref().is_some_and(|shown| *shown != digest.to_hex() && *shown != digest.to_prefixed()) {
            return Err(HubInstallRefusal::Invalid);
        }
        let directory = match request.scope {
            InstallSubjectScope::AllProjects => None,
            InstallSubjectScope::ThisProject => {
                let directory = CanonicalDirectory::new(request.directory.clone());
                Some(directory.map_err(|_| HubInstallRefusal::Invalid)?)
            }
        };
        if self.decide(definition, directory.as_ref(), InstallConsent::None, false) == InstallDecision::IsThere {
            return Ok(AwaitedInstall::is_there());
        }
        let subject = subject_of(definition, directory.as_ref());
        if let Some(install) = self.on_its_way(&subject, account) {
            return Ok(install);
        }
        let in_chat = self.requested.iter().find(|asked| asked.subject == subject).map(|asked| &asked.answer);
        let on_page = || self.consents.values().find(|asked| asked.subject() == subject).map(|asked| &asked.answer);
        if let Some(answer) = in_chat.or_else(on_page) {
            return Ok(answer.awaited());
        }
        let answer = InstallAnswer::default();
        let awaited = answer.awaited();
        self.requested.push(RequestedInstall { request: request.request_id.clone(), offer, subject, answer });
        Ok(awaited)
    }

    /// The user confirmed what the engine asked for under `request`: for all projects or for the one that
    /// is open as `scope`. That covers the very definition they were shown, with the code it runs.
    pub fn confirm_request(
        &mut self,
        request: &str,
        scope: LedgerScope,
        account: AccountEpoch,
    ) -> Result<InstallStep, CustomizationError> {
        let at = self.requested.iter().position(|asked| asked.request == request);
        let RequestedInstall { offer, answer, .. } = self.requested.remove(at.ok_or(CustomizationError::RequestGone)?);
        let definition = Arc::new(offer.package.definition.clone());
        let source = PackageSource::Catalog(offer);
        let agreed = PendingConsent { definition, notices: Vec::new(), scope, source, answer };
        self.go_on(agreed, InstallConsent::Definition, account)
    }

    /// Nothing comes of what the engine asked for under `request`: the user declined it, or nobody can
    /// be asked any more.
    pub fn decline_request(&mut self, request: &str) {
        self.requested.retain(|asked| asked.request != request);
    }

    /// The user of `window` agreed to the definition `digest` names. Anything else that waits there
    /// by now is not what they agreed to.
    pub fn allow_consent(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        digest: &Sha256Digest,
    ) -> Result<InstallStep, CustomizationError> {
        if self.consents.get(&window).is_none_or(|waiting| waiting.definition.digest != *digest) {
            return Err(CustomizationError::ConsentChanged);
        }
        let agreed = self.consents.remove(&window).ok_or(CustomizationError::ConsentChanged)?;
        self.go_on(agreed, InstallConsent::Definition, account)
    }

    /// The user of `window` does not agree to what it was asked, or closed it.
    pub fn dismiss_consent(&mut self, window: WindowId) {
        self.consents.remove(&window);
    }

    /// Installs a package whose files are here, unless what the user agreed to is withdrawn, removed or
    /// there by now: its definition is admitted, and the rows land in one ledger transaction. Whoever waits
    /// for this very install hears of it once that is committed and published.
    pub fn install_files(&mut self, package: PackageFiles, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let installed = self.commit_files(&package, at);
        let answer = package.order.answer;
        if installed == Ok(true) {
            answer.installed();
            return Ok(());
        }
        // What was unpacked is no package's. Not to have cleared it now is made up for by the next change.
        if let Ledger::Open(db) = &self.ledger {
            db.recover_incomplete_transactions(at).ok();
        }
        if let Err(error) = &installed {
            answer.failed(error);
        }
        installed.map(drop)
    }

    /// Returns whether the package is installed now.
    fn commit_files(&mut self, package: &PackageFiles, at: UtcTimestamp) -> Result<bool, CustomizationError> {
        let PackageFiles { definition, code, set, order, .. } = package;
        let InstallOrder { scope, consent, removals, .. } = order;
        let key = PackageKey { id: definition.id.clone(), scope: scope.install_scope() };
        // It may have been published again since, by a catalog that still holds.
        let is_offered = self.shelf.packages.iter().any(|offer| offer.definition.digest == definition.digest);
        if !is_offered && set.as_ref().is_some_and(|set| self.is_taken_back(set, at)) {
            return Err(CustomizationError::Withdrawn);
        }
        let removed_since = self.removals.get(&key).copied().unwrap_or_default() != *removals;
        match self.decide(definition, project_in(scope), *consent, removed_since) {
            // A deny-list may have arrived while the files were on their way.
            InstallDecision::Withdrawn => return Err(CustomizationError::Withdrawn),
            InstallDecision::AsksUser => return Err(CustomizationError::ConsentChanged),
            InstallDecision::Removed => return Ok(false),
            InstallDecision::IsThere => return Ok(true),
            InstallDecision::Goes => {}
        }
        let previous = self.committed.packages.iter().find(|row| row.key == key);
        let (runtime, source_key) = code.as_ref().map(|(runtime, source)| (runtime, source.clone())).unzip();
        let grants = source_key.iter().filter(|_| *consent == InstallConsent::Definition).map(|source| GrantRecord {
            capability: HOST_CODE_CAPABILITY.to_owned(),
            source_key: Some(source.clone()),
        });
        let install = PackageInstall {
            package_id: definition.id.clone(),
            manifest_json: definition.json.clone(),
            manifest_digest: definition.digest,
            materialization: Materialization::Copy { content: definition.content },
            desired_state: if previous.is_none_or(|row| row.enabled) {
                DesiredState::Enabled
            } else {
                DesiredState::Disabled
            },
            install_metadata_json: set.is_some().then(|| {
                json!({ "installChannel": { "kind": "catalog", "catalogId": definition.id.as_str() } }).to_string()
            }),
            preinstalled: *scope == LedgerScope::Global
                && PREINSTALL_SEED.contains(&definition.id.as_str())
                && !self.is_tombstoned(&definition.id)?,
            components: definition
                .entries
                .iter()
                .map(|entry| ComponentRecord {
                    kind: ledger_kind(entry.kind),
                    name: entry.name.clone(),
                    entry_id: entry.id.clone(),
                    // Admission derives the digest and the switch from the definition.
                    component_digest: definition.digest,
                    enabled: true,
                    policy_resources_json: None,
                    runtime: runtime
                        .filter(|_| entry.kind == LedgerEntryKind::HostPlugin)
                        .map(|runtime| runtime.digest),
                })
                .collect(),
            grants: grants.collect(),
            source_key,
            scope: scope.clone(),
        };
        let roots = self.roots.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let trees = package.trees(&roots.packages, &roots.runtime);
        self.install_with(&install, &trees, at)?;
        Ok(true)
    }

    // ── connectors ───────────────────────────────────────────────────────────────────────────

    /// The committed package of `key` as the engine sees it.
    fn runtime_package(&self, key: &PackageKey) -> Option<&RuntimePackage> {
        let packages = self.committed.snapshot.as_ref()?.packages.iter();
        packages.into_iter().find(|package| {
            package.package_id == key.id.as_str() && key_of(package).is_some_and(|own| own.scope == key.scope)
        })
    }

    /// The authorizations the ledger holds for the package of `key`, also from before it was removed
    /// and installed again.
    fn connections_of(&self, key: &PackageKey) -> Vec<ConnectionRecordV1> {
        let own = |(package, record): &&(Option<PackageKey>, ConnectionRecordV1)| match package {
            Some(package) => package == key,
            None => record.was_made_for(&key.id, &key.scope),
        };
        self.committed.connections.iter().filter(own).map(|(_, record)| record.clone()).collect()
    }

    /// The connectors of the package that wait for something, and for what.
    fn unmet(&self, key: &PackageKey) -> Vec<(ConnectorDefinition, ConnectorNeeds)> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let connections = self.connections_of(key);
        let connectors = connectors_of(package).into_iter().filter_map(|connector| {
            let held = package.secret_refs.keys();
            let needs = outstanding(&connector.entry_id, &connector.needs, held, &connections, self.last_seen);
            (!needs.is_empty()).then_some((connector, needs))
        });
        connectors.collect()
    }

    /// The last health known of a connector. One that answered through an instance which was
    /// reclaimed since is dormant, not failed and not unauthorized (ADR-059#runtime).
    fn connector_facts(&self, id: &PackageId) -> Option<ConnectorFacts> {
        let facts = *self.connectors.get(id)?;
        let reclaimed = facts.health == ConnectorHealth::Connected
            && self.runtime.as_ref().is_some_and(|runtime| {
                self.instances.get(id).is_some_and(|keys| keys.iter().any(|key| !runtime.runs(key)))
            });
        Some(if reclaimed { ConnectorFacts { health: ConnectorHealth::Dormant, ..facts } } else { facts })
    }

    /// Drops what was observed of a package's connector and ends its instances: what they were
    /// started from is replaced or switched off. Its authorization stays.
    fn forget_connector(&mut self, id: &PackageId) {
        self.connectors.remove(id);
        self.reported.remove(id);
        self.instances.remove(id);
        if let Some(runtime) = &self.runtime {
            runtime.retire(|launch| launch.package.package_id == id.as_str());
        }
    }

    /// [`Self::forget_connector`] of a package that is taken out of use. A sign-in for it that still waits
    /// for the user ends as cancelled.
    fn end_connector(&mut self, id: &PackageId) {
        self.forget_connector(id);
        if self.signing_in.take_if(|asked| &asked.id == id).is_some()
            && let Some(authorizer) = &self.services.authorizer
        {
            authorizer.take_turn();
        }
    }

    /// The sign-in the package's connector waits for, ready to be asked of the user.
    pub fn authorization(&mut self, key: &PackageKey) -> Result<PendingAuthorization, CustomizationError> {
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let request = |connector: &ConnectorDefinition, login: LoginNeed| AuthorizationRequest {
            package: key.id.clone(),
            entry_id: connector.entry_id.clone(),
            connector: connector.name.clone(),
            login,
        };
        let unmet = self.unmet(key);
        let declared = unmet.iter().find_map(|(connector, needs)| Some(request(connector, needs.login.clone()?)));
        let request = match declared {
            Some(request) => request,
            None if !unmet.is_empty() => return Err(CustomizationError::SecretsMissing),
            // The server itself refused what is held, or asks for a sign-in nobody announced.
            None if self.connectors.get(&key.id).is_some_and(|facts| facts.health == ConnectorHealth::NeedsAuth) => {
                let asked = connectors_of(package).into_iter().find_map(|connector| {
                    let ConnectorEndpoint::Http { url: Some(server_url), .. } = connector.endpoint.clone() else {
                        return None;
                    };
                    let digest = Sha256Digest::hash_bytes(server_url.as_bytes()).to_hex();
                    let unannounced = LoginNeed { service_id: format!("server-{}", &digest[..16]), server_url };
                    Some(request(&connector, connector.needs.login.clone().unwrap_or(unannounced)))
                });
                asked.ok_or(CustomizationError::NothingToAuthorize)?
            }
            None => return Err(CustomizationError::NothingToAuthorize),
        };
        let authorizer =
            self.services.authorizer.clone().ok_or(CustomizationError::NotConnected("connector sign-in"))?;
        self.signing_in = Some(key.clone());
        Ok(PendingAuthorization { turn: authorizer.take_turn(), authorizer, key: key.clone(), request })
    }

    /// Records a finished sign-in in the ledger. The credential stays with the authorizer.
    pub fn record_authorization(
        &mut self,
        granted: GrantedAuthorization,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        let GrantedAuthorization { key, request, account } = granted;
        // The package may have been removed while the user was signing in.
        self.runtime_package(&key).ok_or(DomainError::NotInstalled)?;
        let record = ConnectionRecordV1::ready(account, (&key.id, &key.scope), &request.entry_id, at)?;
        if !record.authorizes(&request.entry_id, &request.login, at) {
            // An account of another service, or one that is over already, connects nothing.
            return Err(AuthorizationFailure::Refused.into());
        }
        let previous = self.committed.connections.iter().find(|(_, held)| held.id() == record.id());
        let record = match previous {
            Some((_, held)) => record.renewing(held),
            None => record,
        };
        let row = ConnectionRecord {
            connection_id: record.id().to_owned(),
            package: Some(key.clone()),
            record_json: record.to_json(),
        };
        self.db(at)?.upsert_connection_tx(&row, at)?;
        // Whatever was observed was observed without this authorization.
        self.forget_connector(&key.id);
        self.reload()
    }

    /// What a test of the package's connectors asks, for `window` with `project` open.
    pub fn connection_test(
        &self,
        key: &PackageKey,
        window: WindowId,
        project: Option<&(WorkspaceId, CanonicalDirectory)>,
    ) -> Result<ConnectionTest, CustomizationError> {
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        if !self.unmet(key).is_empty() {
            return Err(CustomizationError::AwaitsAuthorization);
        }
        if !self.usable.contains(key) {
            // To ask one that is a process means to start it.
            return Err(CustomizationError::Untestable);
        }
        let connections = self.connections_of(key);
        let probes = connectors_of(package)
            .into_iter()
            .map(|connector| self.probe(key, package, connector, &connections, project))
            .collect();
        Ok(ConnectionTest {
            http: Arc::clone(&self.services.http),
            authorizer: self.services.authorizer.clone(),
            runtime: self.runtime.clone(),
            window,
            key: key.clone(),
            probes,
        })
    }

    fn probe(
        &self,
        key: &PackageKey,
        package: &RuntimePackage,
        connector: ConnectorDefinition,
        connections: &[ConnectionRecordV1],
        project: Option<&(WorkspaceId, CanonicalDirectory)>,
    ) -> Probe {
        let account = connector.needs.login.as_ref().and_then(|login| {
            connections.iter().find(|record| record.authorizes(&connector.entry_id, login, self.last_seen))
        });
        let identity = json!([key.id.as_str(), scope_key(&key.scope), connector.entry_id]).to_string();
        let connection = account.map_or("none", ConnectionRecordV1::id);
        let launch = self.launch_of(package, connector.clone(), project.map(|(_, path)| path.clone()));
        let instance = self.instance_key(&launch, &identity, connection, project.map(|(workspace, _)| workspace));
        let run_by = instance.map(|key| LaunchedConnector { key, launch: Box::new(launch) });
        if let ConnectorEndpoint::Http { url, event_stream: false } = &connector.endpoint {
            let sent_headers = package
                .entries
                .iter()
                .find(|entry| entry.entry.get("id").and_then(Value::as_str) == Some(connector.entry_id.as_str()))
                .and_then(|entry| entry.entry.get("headers")?.as_object())
                .is_some_and(|headers| !headers.is_empty());
            if let Some(Ok(url)) = url.as_deref().map(HttpUrl::parse) {
                return Probe::Http {
                    url,
                    account: account.map(|record| record.account().clone()),
                    sends_credentials: sent_headers || !connector.needs.is_empty(),
                    run_by,
                };
            }
        } else if self.reported.get(&key.id) == Some(&ConnectorHealth::Connected) {
            // The engine runs this one already: a second instance would be a duplicate, and what the
            // engine says of its own is the answer.
            return Probe::OutOfReach;
        }
        run_by.map_or(Probe::OutOfReach, Probe::Instance)
    }

    /// The identity of a connector's one instance: the same definition, authorization and workspace
    /// share it, anything else is another one.
    fn instance_key(
        &self,
        launch: &ConnectorLaunch,
        identity: &str,
        account: &str,
        workspace: Option<&WorkspaceId>,
    ) -> Option<ResourceKey> {
        let base = KeyBase {
            config_revision: KeyPart::Known(RevisionToken::from_digest(launch.package.manifest_digest)),
            ..KeyBase::local(crate::BUILD_CHANNEL, DataRootKey::of_path(&self.roots.as_ref()?.data_root))
        };
        let workspace = workspace.map_or("no-workspace", WorkspaceId::as_str);
        let key = if matches!(launch.connector.endpoint, ConnectorEndpoint::Container { .. }) {
            let scope = [
                (ScopeField::WorkspaceId, workspace),
                (ScopeField::Target, identity),
                (ScopeField::TaskScope, account),
            ];
            ResourceKey::new(ResourceKind::Container, base, &scope)
        } else {
            let scope = [
                (ScopeField::WorkspaceId, workspace),
                (ScopeField::ConnectorId, identity),
                (ScopeField::AuthScope, account),
            ];
            ResourceKey::new(ResourceKind::Connection, base, &scope)
        };
        key.ok()
    }

    /// Records what a test found. Without a verdict of its own the engine's last report answers; a
    /// connector nobody can tell about is refused by name rather than called failed.
    pub fn record_test(&mut self, outcome: TestOutcome) -> Result<Verdict, CustomizationError> {
        let TestOutcome { key, verdict, instances } = outcome;
        let package = self.runtime_package(&key).ok_or(DomainError::NotInstalled)?;
        let transport = connectors_of(package).first().map(|connector| transport_of(&connector.endpoint));
        let transport = transport.ok_or(CustomizationError::Untestable)?;
        let verdict = match (verdict, self.reported.get(&key.id)) {
            (Verdict::Unknown, Some(ConnectorHealth::Connected)) => Verdict::Healthy,
            (Verdict::Unknown, Some(ConnectorHealth::Failed)) => Verdict::Failed,
            (Verdict::Unknown, Some(ConnectorHealth::NeedsAuth)) => Verdict::NeedsAuth,
            (verdict, _) => verdict,
        };
        let health = match verdict {
            Verdict::Healthy => ConnectorHealth::Connected,
            Verdict::Failed => ConnectorHealth::Failed,
            Verdict::NeedsAuth => ConnectorHealth::NeedsAuth,
            Verdict::Unknown => return Err(CustomizationError::Untestable),
        };
        self.instances.insert(key.id.clone(), instances);
        self.connectors.insert(key.id, ConnectorFacts { transport, health });
        Ok(verdict)
    }

    /// Reclaims the connector instances nobody used for their idle limit. Returns whether this host
    /// runs any. It never waits: an instance that ends does so on its own thread.
    pub fn reclaim_idle_connectors(&self) -> bool {
        let Some(runtime) = &self.runtime else { return false };
        runtime.registry.tick();
        !self.instances.is_empty()
    }

    // ── what the engine asks ─────────────────────────────────────────────────────────────────

    /// What the engine may load of the project at `directory`: nothing executable of `sections`
    /// unless the user trusts exactly this project (ADR-049#project-trust).
    pub fn project_config_view(
        &self,
        directory: &CanonicalDirectory,
        sections: ProjectConfigSections,
    ) -> ProjectConfigViewReply {
        ProjectConfigViewReply::new(directory.clone(), self.trusts(directory.as_str()), sections)
    }

    fn trusts(&self, directory: &str) -> bool {
        let decisions = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.project_trust);
        decisions.into_iter().any(|trust| trust.project_path == directory && trust.decision == TrustDecision::Trusted)
    }

    /// Admits one load of a package's host code, or says why not, and records the attempt so a crash
    /// can be put down to it.
    pub fn host_code_begin(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeBeginRequest,
        at: UtcTimestamp,
    ) -> HostCodeBeginReply {
        self.observe(at);
        match self.admit_host_code(generation, request, at) {
            Ok(attempt) => HostCodeBeginReply::admitted(attempt),
            Err(reason) => HostCodeBeginReply::refused(reason),
        }
    }

    fn admit_host_code(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeBeginRequest,
        at: UtcTimestamp,
    ) -> Result<HostCodeAttemptId, HostCodeError> {
        let packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        let named = |package: &&RuntimePackage| {
            package.package_id == request.package_id.as_str()
                && key_of(package).is_some_and(|key| scope_key(&key.scope) == request.scope_key)
        };
        // Only code the user granted for the installed definition is in the snapshot at all.
        let package = packages.into_iter().find(named).ok_or(HostCodeError::ConsentRequired)?;
        let key = key_of(package).ok_or(HostCodeError::ConsentRequired)?;
        let entry = package
            .entries
            .iter()
            .find(|entry| entry.entry.get("id").and_then(Value::as_str) == Some(request.entry_id.as_str()))
            .ok_or(HostCodeError::ConsentRequired)?;
        let binding = entry.host_code.as_ref().ok_or(HostCodeError::ConsentRequired)?;
        if entry.tripped || matches!(self.supervisor.quarantine_state(&key.id), QuarantineState::Tripped { .. }) {
            return Err(HostCodeError::Quarantined);
        }
        if !entry.enabled {
            return Err(HostCodeError::ConsentRequired);
        }
        if let RuntimeScope::Project { project_path, .. } = &package.scope
            && (project_path != request.directory.as_str() || !self.trusts(project_path))
        {
            return Err(HostCodeError::ProjectUntrusted);
        }
        let runtime = match (binding, &request.digest) {
            (
                HostCodeBinding::Copy { runtime_digest, load_target, .. },
                HostCodeDigest::Pinned { runtime_digest: asked },
            ) if runtime_digest == asked
                && matches!(read_raw(&Path::new(load_target).join(LOAD_SHIM)), Ok(RawReadOutcome::Bytes(_))) =>
            {
                *asked
            }
            (HostCodeBinding::Copy { .. }, _) => return Err(HostCodeError::IntegrityMismatch),
            (HostCodeBinding::Link { .. }, HostCodeDigest::Observed { entry_digest }) => *entry_digest,
            (HostCodeBinding::Link { .. }, HostCodeDigest::Pinned { .. }) => return Err(HostCodeError::SourceChanged),
        };
        let identity = json!([
            generation.get(),
            request.request_id.as_str(),
            request.package_id.as_str(),
            request.scope_key,
            request.entry_id,
            at.epoch_millis()
        ]);
        let attempt = format!("hca_{}", Sha256Digest::hash_bytes(identity.to_string().as_bytes()).to_hex());
        let attempt = HostCodeAttemptId::new(attempt).map_err(|_| HostCodeError::RuntimeUnavailable)?;
        let record = HostCodeAttemptRecord {
            attempt: attempt.clone(),
            package: key.clone(),
            entry_id: request.entry_id.clone(),
            directory: request.directory.clone(),
            generation,
            runtime: ContentDigest::new(runtime),
            started_at: at,
            phase: HostCodePhase::Importing,
        };
        self.save_quarantines(at).ok();
        let db = self.db(at).map_err(|_| HostCodeError::TransactionFailed)?;
        db.record_host_code_attempt_tx(&record).map_err(|_| HostCodeError::TransactionFailed)?;
        self.attempts.insert(attempt.clone(), record);
        let begun = BeginAttempt { attempt_id: attempt.clone(), package_id: key.id, generation, started_at: at };
        if let Err(refused) = self.supervisor.begin_attempt(begun) {
            self.record_phase(&attempt, HostCodePhase::PlannedStop).ok();
            return Err(match refused {
                SupervisorError::Quarantined => HostCodeError::Quarantined,
                _ => HostCodeError::RuntimeUnavailable,
            });
        }
        Ok(attempt)
    }

    /// Records the next phase of an attempt the engine asked for.
    fn record_phase(&mut self, attempt: &HostCodeAttemptId, phase: HostCodePhase) -> Result<(), CustomizationError> {
        let Some(mut record) = self.attempts.get(attempt).cloned() else { return Ok(()) };
        record.phase = phase;
        let at = self.last_seen;
        self.db(at)?.record_host_code_attempt_tx(&record)?;
        if matches!(phase, HostCodePhase::Failed | HostCodePhase::PlannedStop) {
            self.attempts.remove(attempt);
        } else {
            self.attempts.insert(attempt.clone(), record);
        }
        Ok(())
    }

    /// How a load ended, as the engine reports it. A load that failed quarantines the package at
    /// once; `ok` is whether the outcome was taken.
    pub fn host_code_settle(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeSettleRequest,
        clock: &dyn ClockPort,
    ) -> HostCodeSettleReply {
        self.observe(clock.now_utc());
        let attempt = &request.attempt_id;
        if self.attempts.get(attempt).is_none_or(|record| record.generation != generation) {
            return HostCodeSettleReply { ok: false };
        }
        let ok = match &request.outcome {
            HostCodeOutcome::SetupComplete => {
                self.supervisor.import_settled(attempt, clock).is_ok()
                    && self.record_phase(attempt, HostCodePhase::Active).is_ok()
            }
            HostCodeOutcome::LoadFailed { reason, .. } => {
                let reason = match reason {
                    HostCodeLoadFailure::LoadFailed => HostCodeTripReason::LoadFailed,
                    HostCodeLoadFailure::ReservedId => HostCodeTripReason::ReservedId,
                };
                let report =
                    CrashReport { generation, attempt: Some(attempt.clone()), reason: TripReason::ImportCrash };
                !self.record_crash(&report, clock, Some(reason)).is_empty() && self.unsaved.is_empty()
            }
        };
        HostCodeSettleReply { ok }
    }

    /// The texts of an installed package, as its definition has them.
    fn texts(&self, package: &LedgerPackage, language: &str) -> (String, String) {
        if let Some(texts) = &package.texts {
            let text = texts.text(language);
            return (text.name.clone(), text.description.clone());
        }
        let name = self.runtime_package(&package.key).map_or(package.key.id.as_str(), |package| &package.name);
        (name.to_owned(), String::new())
    }

    /// `none`, or the names of the secrets a package's connectors take, never their values.
    fn authorization_word(connectors: &[ConnectorDefinition]) -> String {
        let names: BTreeSet<&str> =
            connectors.iter().flat_map(|connector| &connector.needs.secrets).map(String::as_str).collect();
        if names.is_empty() {
            return String::from("none");
        }
        format!("secret:{}", names.into_iter().collect::<Vec<_>>().join(","))
    }

    /// What is installed and what can be, as the engine's own tools list it for `request`.
    pub fn hub_view(&self, request: &HubViewRequest, language: &str) -> HubViewReply {
        let mut warnings = Vec::new();
        if let Ledger::Unavailable(error) = &self.ledger {
            warnings.push(format!("package ledger unreadable: {error}"));
        }
        if self.shelf.packages.is_empty() {
            warnings.push(String::from("catalog unavailable: it was not refreshed since the app started"));
        }
        let view = self.view();
        let reason = |code, detail: Option<&str>| Some(HubStateReason { code, detail: detail.map(str::to_owned) });
        let installed = view.packages.iter().map(|row| {
            let package = &row.package;
            let elsewhere = package.project_path.as_ref().is_some_and(|path| path.as_str() != request.directory);
            let (state, state_reason) = match row.state {
                PackageRuntimeState::Disabled => (HubStateWord::Installed, reason(HubReasonCode::Disabled, None)),
                _ if elsewhere => (
                    HubStateWord::Installed,
                    reason(HubReasonCode::NotLoaded, Some("This package applies to another project")),
                ),
                PackageRuntimeState::Active => (HubStateWord::Available, None),
                PackageRuntimeState::PendingReload => {
                    let why =
                        if row.failed_to_load { HubReasonCode::ReloadFailed } else { HubReasonCode::ReloadWaiting };
                    (HubStateWord::ReloadPending, reason(why, None))
                }
                PackageRuntimeState::NeedsAuth => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("needs authorization")))
                }
                PackageRuntimeState::NeedsConsent => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("needs the user's consent")))
                }
                PackageRuntimeState::Quarantined(_) => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("stopped after crashes")))
                }
            };
            let (display_name, description) = self.texts(package, language);
            let connectors = self.runtime_package(&package.key).map(connectors_of).unwrap_or_default();
            HubViewRow {
                id: package.key.id.as_str().to_owned(),
                scope: Some(match package.key.scope {
                    InstallScope::Global => HubRowScope::Global,
                    InstallScope::Project { .. } => HubRowScope::Project,
                }),
                name: package.key.id.as_str().to_owned(),
                kind: String::from("package"),
                display_name,
                description,
                installed: true,
                enabled: package.enabled,
                state,
                state_reason,
                authorization: Self::authorization_word(&connectors),
                price_note: None,
                agent_note: None,
            }
        });
        let present = |id: &PackageId| view.packages.iter().any(|row| &row.package.key.id == id);
        let offered = view.catalog.iter().filter(|offer| !present(&offer.definition.id)).map(|offer| {
            let text = offer.definition.text(language);
            HubViewRow {
                id: offer.definition.id.as_str().to_owned(),
                scope: None,
                name: offer.definition.id.as_str().to_owned(),
                kind: String::from("package"),
                display_name: text.name.clone(),
                description: text.description.clone(),
                installed: false,
                enabled: false,
                state: HubStateWord::NotInstalled,
                state_reason: None,
                authorization: Self::authorization_word(&offer.definition.connectors),
                price_note: None,
                agent_note: None,
            }
        });
        let query = request.query.as_deref().map(|query| query.trim().to_lowercase()).unwrap_or_default();
        let matches = |row: &HubViewRow| {
            [&row.id, &row.name, &row.display_name, &row.description]
                .into_iter()
                .any(|text| text.to_lowercase().contains(&query))
        };
        let rows = installed.chain(offered).filter(matches).collect();
        HubViewReply::View { view: HubView { directory: request.directory.clone(), rows, warnings } }
    }

    /// The state and next actions of the packages that apply at `request.directory`, in the words of
    /// `extension-status-projection.ts`.
    pub fn hub_status(&self, request: &HubStatusRequest, language: &str) -> HubStatusReply {
        if let Ledger::Unavailable(error) = &self.ledger {
            return HubStatusReply::Failed { error: format!("package ledger unreadable: {error}") };
        }
        let asked = |row: &&PackageView| {
            let package = &row.package;
            let id = request.package_id.as_deref();
            let kind = request.kind.as_deref();
            package.project_path.as_ref().is_none_or(|path| path.as_str() == request.directory)
                && id.is_none_or(|id| {
                    package.key.id.as_str() == id || package.components.iter().any(|component| component.entry_id == id)
                })
                && kind.is_none_or(|kind| package.components.iter().any(|component| kind_word(component.kind) == kind))
        };
        let view = self.view();
        let items = view.packages.iter().filter(asked).map(|row| {
            let (state, actions) = self.status_words(row);
            HubStatusItem {
                package_id: row.package.key.id.as_str().to_owned(),
                scope_key: scope_key(&row.package.key.scope).to_owned(),
                name: Some(self.texts(&row.package, language).0),
                state: state.to_owned(),
                actions: actions.iter().map(|action| (*action).to_owned()).collect(),
                operation: String::from("idle"),
                observation: StatusObservation::Current,
            }
        });
        HubStatusReply::Items { items: items.collect() }
    }

    /// What keeps the package `key` in `state` from working, with a connector that is as `connector` says.
    fn trouble(
        &self,
        key: &PackageKey,
        state: PackageRuntimeState,
        connector: Option<ConnectorFacts>,
    ) -> Option<PackageTrouble> {
        match state {
            PackageRuntimeState::Quarantined(_) => Some(PackageTrouble::Paused),
            PackageRuntimeState::NeedsConsent => Some(PackageTrouble::Failed),
            PackageRuntimeState::NeedsAuth => {
                let needs_key = self.unmet(key).iter().any(|(_, needs)| !needs.secrets.is_empty());
                Some(if needs_key { PackageTrouble::NeedsKey } else { PackageTrouble::NeedsSignIn })
            }
            PackageRuntimeState::Active if connector?.health == ConnectorHealth::Failed => {
                let is_authorized = !self.connections_of(key).is_empty();
                Some(if is_authorized { PackageTrouble::Disconnected } else { PackageTrouble::Failed })
            }
            PackageRuntimeState::Active | PackageRuntimeState::Disabled | PackageRuntimeState::PendingReload => None,
        }
    }

    fn status_words(&self, row: &PackageView) -> (&'static str, &'static [&'static str]) {
        let authorized = !self.connections_of(&row.package.key).is_empty();
        match row.state {
            PackageRuntimeState::Disabled => ("disabled", &["details"]),
            PackageRuntimeState::Quarantined(_) => ("startup_isolated", &["details", "retry"]),
            PackageRuntimeState::NeedsConsent => ("error", &["details", "retry"]),
            PackageRuntimeState::NeedsAuth if row.trouble == Some(PackageTrouble::NeedsKey) => {
                ("needs_config", &["configure", "get_api_key"])
            }
            PackageRuntimeState::NeedsAuth => ("needs_auth", &["authorize"]),
            PackageRuntimeState::PendingReload => ("unknown", &["details"]),
            PackageRuntimeState::Active => match (row.connector.map(|facts| facts.health), authorized) {
                (Some(ConnectorHealth::Failed), true) => ("authorized_disconnected", &["reconnect", "reauthorize"]),
                (Some(ConnectorHealth::Failed), false) => ("error", &["reconnect", "details"]),
                (Some(ConnectorHealth::Starting), _) => ("connecting", &["details"]),
                (Some(ConnectorHealth::Connected), true) => ("enabled", &["reconnect", "reauthorize", "details"]),
                (Some(ConnectorHealth::Connected), false) => ("enabled", &["reconnect", "details"]),
                (_, true) => ("enabled", &["reauthorize", "details"]),
                (_, false) => ("enabled", &["details"]),
            },
        }
    }

    /// The plan an install card shows. The wire has no shape for one yet, so a known package is told
    /// it is unavailable rather than unknown.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest) -> HubInstallSubjectReply {
        let known = match &request.subject {
            InstallSubjectRef::Reference(id) => {
                self.shelf.packages.iter().any(|offer| offer.definition.id.as_str() == id)
            }
            InstallSubjectRef::Created(_) => true,
        };
        HubInstallSubjectReply::failed(if known {
            InstallSubjectFailure::Unavailable
        } else {
            InstallSubjectFailure::UnknownEntry
        })
    }

    /// Answers what an engine asks about the consent to a skill of a connector (ADR-054#mcp). Only the
    /// user gives one, and only for exactly the content the ledger then names.
    pub fn skill_consent(&mut self, command: &SkillConsentCommand, at: UtcTimestamp) -> SkillConsentReply {
        self.observe(at);
        let (skill, action) = match command {
            SkillConsentCommand::Observe { skill, .. } => (skill, SkillConsentAction::Observe),
            SkillConsentCommand::Read { skill, .. } => (skill, SkillConsentAction::Read),
            SkillConsentCommand::Invalidate { skill, .. } => (skill, SkillConsentAction::Invalidate),
        };
        let Some(key) = skill_key(skill) else { return SkillConsentReply::failed(SkillConsentFailure::IntegrityError) };
        let told = self.with_skills(at, |skills, ledger| match command {
            SkillConsentCommand::Observe { server_name, observation, .. } => {
                let root = observation.skill_md_bytes.as_ref();
                skills.observe(seen_skill(&key, server_name, &observation.entry, root), ledger)
            }
            SkillConsentCommand::Read { server_name, entry, .. } => {
                let listed = entry.as_ref().map(|entry| seen_skill(&key, server_name, entry, None));
                skills.read(&key, listed, ledger)
            }
            SkillConsentCommand::Invalidate { .. } => skills.invalidate(&key, ledger),
        });
        self.note_asked_skills(at);
        let Ok(Ok(SkillConsent { state, revision })) = told else {
            return SkillConsentReply::failed(SkillConsentFailure::StoreUnavailable);
        };
        match JsonDocument::from_json_text(&state.to_json().to_string()) {
            Ok(consent) => SkillConsentReply::known(action, consent, revision),
            Err(_) => SkillConsentReply::failed(SkillConsentFailure::IntegrityError),
        }
    }

    /// The user agrees to `asked`, a skill as the page showed it, and to nothing it became since.
    pub fn allow_skill(&mut self, asked: &AskedSkill, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let content = asked.content.ok_or(CustomizationError::ConsentChanged)?;
        self.db(at)?;
        let allowed =
            self.with_skills(at, |skills, ledger| skills.allow(&asked.key, &content, asked.revision, ledger))?;
        self.note_asked_skills(at);
        match allowed {
            Ok(_) => Ok(()),
            Err(AnswerRefused::Changed) => Err(CustomizationError::ConsentChanged),
            Err(AnswerRefused::Ledger(error)) => Err(error.into()),
        }
    }

    /// The user does not want to be asked about `asked` until something changes about it.
    pub fn put_off_skill(&mut self, asked: &AskedSkill) {
        self.skills.put_off(&asked.key, asked.revision);
        self.note_asked_skills(self.last_seen);
    }

    /// Reads once for every change of a skill which of them wait for the user.
    fn note_asked_skills(&mut self, at: UtcTimestamp) {
        // A ledger that cannot be read says nothing of what was decided, so nobody is asked again.
        self.asked_skills = self.with_skills(at, |skills, ledger| skills.asked(ledger)).unwrap_or_default();
    }

    fn with_skills<T>(
        &mut self,
        at: UtcTimestamp,
        work: impl FnOnce(&mut SkillConsents, &LedgerConsents<'_>) -> T,
    ) -> Result<T, CustomizationError> {
        let mut skills = std::mem::take(&mut self.skills);
        let done = self.existing().map(|db| work(&mut skills, &LedgerConsents { db, at }));
        self.skills = skills;
        done
    }

    /// Where the parts are that the media service of the app cut out of videos.
    pub fn video_cuts(&self) -> Option<PathBuf> {
        self.roots.as_ref().map(|roots| roots.video_cuts.clone())
    }

    /// Native file bindings have no place in this ledger yet; the engine is told so.
    pub fn package_source(&self) -> NativeFileSyncReply {
        NativeFileSyncReply::Failed {
            code: NativeFileSyncFailure::Unavailable,
            message: String::from("this host keeps no native file bindings"),
        }
    }
}

/// The skill an engine names; `None` for a project that cannot be one.
fn skill_key(skill: &RemoteSkillRef) -> Option<SkillKey> {
    let scope = match &skill.scope {
        RemoteSkillScope::Global => SkillScope::Global,
        RemoteSkillScope::Project { project_key } => SkillScope::Project(ProjectId::new(project_key.as_str()).ok()?),
    };
    Some(SkillKey { scope, server: skill.server_key.clone(), uri: skill.uri.clone() })
}

fn seen_skill(key: &SkillKey, server_name: &str, entry: &RemoteSkill, root: Option<&WireBytes>) -> SeenSkill {
    let content = match &entry.resources {
        SkillResources::Listed(files) => {
            let files = files.iter();
            let files = files.map(|file| SkillFile { uri: file.uri.clone(), digest: file.digest, size: file.size });
            SkillContent::Listed(files.collect())
        }
        SkillResources::Dynamic(_) => SkillContent::Dynamic(root.map(|root| root.0.clone())),
    };
    SeenSkill {
        key: key.clone(),
        server_name: server_name.to_owned(),
        name: entry.frontmatter.name.clone(),
        description: entry.frontmatter.description.clone(),
        content,
    }
}

/// The consents to skills in the ledger; `None` while there is no ledger, and then nothing was agreed to.
struct LedgerConsents<'a> {
    db: Option<&'a PackagesDb>,
    at: UtcTimestamp,
}

impl LedgerConsents<'_> {
    /// Stands for a consent that was withdrawn: the ledger only replaces a consent, and no skill has this
    /// for its digest, which is always one of a JSON array.
    fn withdrawn() -> Sha256Digest {
        Sha256Digest::hash_bytes(b"codepuppy.skill-consent.withdrawn")
    }

    fn row(key: &SkillKey) -> SkillConsentKey {
        let scope = match &key.scope {
            SkillScope::Global => ConsentScope::Global,
            SkillScope::Project(project) => ConsentScope::Project(project.clone()),
        };
        SkillConsentKey { scope, server_key: key.server.clone(), skill_id: key.uri.clone() }
    }
}

impl SkillConsentLedger for LedgerConsents<'_> {
    type Error = PackagesDbError;

    fn consented(&self, key: &SkillKey) -> Result<Option<Sha256Digest>, PackagesDbError> {
        let held = self.db.map(|db| db.mcp_skill_consent(&Self::row(key))).transpose()?.flatten();
        Ok(held.filter(|content| *content != Self::withdrawn()))
    }

    fn record(&self, key: &SkillKey, content: &Sha256Digest) -> Result<(), PackagesDbError> {
        let db = self.db.ok_or(PackagesDbError::InvalidInput)?;
        db.record_mcp_skill_consent_tx(&Self::row(key), content, self.at)
    }

    fn withdraw(&self, key: &SkillKey) -> Result<(), PackagesDbError> {
        match (self.db, self.consented(key)?) {
            (Some(db), Some(_)) => db.record_mcp_skill_consent_tx(&Self::row(key), &Self::withdrawn(), self.at),
            _ => Ok(()),
        }
    }
}

/// Keeps the durable high-water marks of verified catalog documents in the ledger, so an older
/// publication is refused after a restart too.
struct LedgerMarks<'a> {
    db: &'a PackagesDb,
    at: UtcTimestamp,
    /// Why the ledger took no mark, in its own words.
    refused: Mutex<Option<PackagesDbError>>,
}

impl LedgerMarks<'_> {
    fn mark(
        &self,
        document: &str,
        signed: &SignedDocument,
        (sequence, expires): (u64, UtcTimestamp),
        target: Option<ChannelTarget>,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let record = ChannelStateRecord {
            document: document.to_owned(),
            sequence,
            sha256: signed.digest(),
            expires,
            verified_at: self.at,
            target,
        };
        self.db.update_channel_state_tx(&record).map(|_| ()).map_err(|error| {
            *lock(&self.refused) = Some(error);
            MutationFailure::definite(StorageFailure::Other)
        })
    }
}

impl CatalogStorePort for LedgerMarks<'_> {
    fn persist_trust(&self, trust: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let document: CatalogTrustV1 =
            serde_json::from_slice(&trust.body).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.mark("trust", trust, (document.sequence, document.expires_at), None)
    }

    fn persist_advisories(&self, advisories: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let document: CatalogAdvisoriesV1 =
            serde_json::from_slice(&advisories.body).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.mark("advisories", advisories, (document.sequence, document.expires_at), None)
    }

    fn persist_coherent_set(&self, set: &CoherentCatalogSet) -> Result<(), MutationFailure<StorageFailure>> {
        let (snapshot, metadata) = (&set.snapshot, &set.metadata);
        self.mark("snapshot", &set.snapshot_signed, (snapshot.sequence, snapshot.expires_at), None)?;
        let target =
            ChannelTarget { catalog_version: metadata.target.catalog_version.clone(), sha256: metadata.target.sha256 };
        // Only the stable channel is ever asked for.
        self.mark("channel:stable", &set.metadata_signed, (metadata.sequence, metadata.expires_at), Some(target))
    }
}

// ── admission ────────────────────────────────────────────────────────────────────────────
//
// The extensions domain admits a package and derives its row; this host only carries the
// ledger's types to it and back. Kinds map one to one.

const fn entry_kind(kind: LedgerComponentKind) -> LedgerEntryKind {
    match kind {
        LedgerComponentKind::Skill => LedgerEntryKind::Skill,
        LedgerComponentKind::Agent => LedgerEntryKind::Agent,
        LedgerComponentKind::Command => LedgerEntryKind::Command,
        LedgerComponentKind::Mcp => LedgerEntryKind::Mcp,
        LedgerComponentKind::Hook => LedgerEntryKind::Hook,
        LedgerComponentKind::Lsp => LedgerEntryKind::Lsp,
        LedgerComponentKind::Monitor => LedgerEntryKind::Monitor,
        LedgerComponentKind::OutputStyle => LedgerEntryKind::OutputStyle,
        LedgerComponentKind::HostPlugin => LedgerEntryKind::HostPlugin,
        LedgerComponentKind::Cloud => LedgerEntryKind::Cloud,
    }
}

/// The kernel's word for a component kind.
const fn kind_word(kind: LedgerComponentKind) -> &'static str {
    match kind {
        LedgerComponentKind::Skill => "skill",
        LedgerComponentKind::Agent => "agent",
        LedgerComponentKind::Command => "command",
        LedgerComponentKind::Mcp => "mcp",
        LedgerComponentKind::Hook => "hook",
        LedgerComponentKind::Lsp => "lsp",
        LedgerComponentKind::Monitor => "monitor",
        LedgerComponentKind::OutputStyle => "output-style",
        LedgerComponentKind::HostPlugin => "opencode-plugin",
        LedgerComponentKind::Cloud => "cloud",
    }
}

const fn ledger_kind(kind: LedgerEntryKind) -> LedgerComponentKind {
    match kind {
        LedgerEntryKind::Skill => LedgerComponentKind::Skill,
        LedgerEntryKind::Agent => LedgerComponentKind::Agent,
        LedgerEntryKind::Command => LedgerComponentKind::Command,
        LedgerEntryKind::Mcp => LedgerComponentKind::Mcp,
        LedgerEntryKind::Hook => LedgerComponentKind::Hook,
        LedgerEntryKind::Lsp => LedgerComponentKind::Lsp,
        LedgerEntryKind::Monitor => LedgerComponentKind::Monitor,
        LedgerEntryKind::OutputStyle => LedgerComponentKind::OutputStyle,
        LedgerEntryKind::HostPlugin => LedgerComponentKind::HostPlugin,
        LedgerEntryKind::Cloud => LedgerComponentKind::Cloud,
    }
}

/// Admits `install` through the extensions domain and returns the row it derived, with the fields
/// admission passes through unchanged taken from `install`.
fn admit(install: &PackageInstall) -> Result<PackageInstall, InstallRefusal> {
    let admitted = admission::admit(&PackageAdmissionInput {
        package_id: install.package_id.clone(),
        target_scope: install.scope.install_scope(),
        manifest_json: &install.manifest_json,
        manifest_digest: install.manifest_digest,
        materialization: match &install.materialization {
            Materialization::Copy { content } => ClaimedMaterialization::Copy { content: *content },
            Materialization::Link { .. } => ClaimedMaterialization::Link,
        },
        source_key: install.source_key.as_deref(),
        components: install
            .components
            .iter()
            .map(|component| ClaimedComponent {
                entry_id: &component.entry_id,
                kind: entry_kind(component.kind),
                runtime: component.runtime,
            })
            .collect(),
        grants: install
            .grants
            .iter()
            .map(|grant| ClaimedGrant { capability: &grant.capability, source_key: grant.source_key.as_deref() })
            .collect(),
    })?;
    Ok(PackageInstall {
        package_id: install.package_id.clone(),
        scope: install.scope.clone(),
        manifest_json: admitted.manifest_json,
        manifest_digest: admitted.manifest_digest,
        materialization: install.materialization.clone(),
        desired_state: install.desired_state,
        source_key: admitted.source_key,
        install_metadata_json: install.install_metadata_json.clone(),
        preinstalled: install.preinstalled,
        components: admitted
            .components
            .into_iter()
            .map(|component| ComponentRecord {
                kind: ledger_kind(component.kind),
                name: component.name,
                entry_id: component.entry_id,
                component_digest: component.component_digest,
                enabled: component.enabled,
                policy_resources_json: component.policy_resources_json,
                runtime: component.runtime,
            })
            .collect(),
        grants: admitted
            .grants
            .into_iter()
            .map(|grant| GrantRecord { capability: grant.capability, source_key: grant.source_key })
            .collect(),
    })
}
