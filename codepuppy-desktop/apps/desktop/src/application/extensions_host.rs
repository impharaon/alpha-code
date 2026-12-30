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
//!   needed ([`CatalogFetch`], [`PackageFetch`], [`PendingSignIn`], [`ConnectionTest`]), that part
//!   runs without holding this host, and its outcome is checked here again before it is committed.
//! - Whether a connector works is asked of whatever runs it, and of nothing else ([`connectors`]).
//! - Whether an install goes on is [`decide_install`]'s answer, when it is asked for and when it is
//!   committed. The page and a chat that ask for one package get one install.
//! - Who is asked about an install, who waits for one and what becomes of it is [`InstallDesk`]'s to say. What an engine
//!   asks for in a chat waits for the user: an install they did not allow on its card there ([`chat_installs`]) and the
//!   consent to a skill of a connector ([`SkillConsents`]). Neither is written before they agree.
//! - The credentials of the installed packages are read here and nowhere else, each only as its own
//!   package names it and where that package keeps them ([`PackageCredentials`]).
//! - Which packages may run is decided in one place, by the projection the pages show: the connectors an engine
//!   is told of, what it is told when one turns and the credentials it gets are all those of that set.
//! - A connector's authorization is a committed ledger row. Whether an instance of it runs is the
//!   resource registry's business: reclaiming an idle one never touches the row (ADR-059#runtime).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, ContentDigest, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId,
    ProjectId, WindowId, WorkspaceId,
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
use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_engine::sidecar_wire::{
    HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeError, HostCodeLoadFailure, HostCodeOutcome,
    HostCodeSettleReply, HostCodeSettleRequest, HubInstallRefusal, HubInstallRequest, HubInstallSubjectReply,
    HubInstallSubjectRequest, HubStatusItem, HubStatusReply, HubStatusRequest, HubViewReply, HubViewRequest,
    HubViewRow, JsonDocument, NativeFileSyncFailure, NativeFileSyncReply, RemoteSkill, RemoteSkillRef,
    RemoteSkillScope, SkillConsentAction, SkillConsentCommand, SkillConsentFailure, SkillConsentReply, SkillResources,
    WireBytes,
};
pub use codepuppy_extensions::admission::InstallRefusal;
use codepuppy_extensions::admission::{
    self, ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY, LedgerEntryKind,
    PackageAdmissionInput,
};
use codepuppy_extensions::archive::ArchiveRefusal;
use codepuppy_extensions::asked::KeysFor;
use codepuppy_extensions::builtin::{BuiltinEdit, BuiltinPolicy};
use codepuppy_extensions::catalog::{CatalogPackage, CatalogRefusal};
use codepuppy_extensions::catalog_files::NotPublished;
use codepuppy_extensions::catalog_shelf::CatalogShelf;
use codepuppy_extensions::catalog_trust::{
    BUILTIN_CATALOG_KEY, CatalogCandidate, CatalogTrustError, CatalogTrustState, CoherentCatalogSet,
    SignatureVerifierPort, TrustRoot,
};
pub use codepuppy_extensions::change::ConnectorTurn;
use codepuppy_extensions::change::{Asks, Loads, Row, Turns};
use codepuppy_extensions::chat_install::{ChatInstall, ChatInstalls, InChat, InstallFailure, InstallFault};
use codepuppy_extensions::connection::{
    AuthorizationFailure, ConnectionRecordV1, ConnectionRefusal, Connections, ConnectorOf, NoSignIn, is_signed_in,
    next_sign_in, outstanding, sign_in_of,
};
use codepuppy_extensions::connector_accounts::{
    AccountDone, Authorizer, ConnectorAccounts, NotBooked, PendingSignIn, PendingSignOut,
};
use codepuppy_extensions::connector_verdict::Verdict;
use codepuppy_extensions::conversion::local::{ConvertedLocal, FieldMatch, LocalFileRefusal};
use codepuppy_extensions::conversion::{AcceptedConversion, ConversionNotice, ConversionRefusal, ConvertedPlugin};
use codepuppy_extensions::definition::{
    ConnectorDefinition, ConnectorEndpoint, ConnectorNeeds, PackageDefinition, secrets_for,
};
use codepuppy_extensions::facts::PackageFacts;
use codepuppy_extensions::foreign::{ExistingEntry, StoredToolFilter, inspect_stored_tool_filter};
use codepuppy_extensions::foreign_import::{
    CommittedForeignPackage, FOREIGN_FINGERPRINT_OPTION, ForeignBatchItem, ForeignFailure, ForeignInstallDecision,
    ForeignInstallErrorKind, ForeignTargetScope, decide_foreign_install, plan_foreign_install_config,
    prepare_foreign_secrets, project_existing_entries,
};
use codepuppy_extensions::giving_way::{Named, give_way, names_beside};
use codepuppy_extensions::governance::{
    HeldPackage, InstallConsent, InstallDecision, InstallInputs, InstallSubject, McpSkillConsentState,
    ProjectTrustState, RemovalStamp, RemovalTracker, decide_install,
};
use codepuppy_extensions::heard::{Heard, PartKey};
use codepuppy_extensions::host_code::{CodeTools, HostCodeRefusal, LOAD_SHIM};
use codepuppy_extensions::host_names::Part;
use codepuppy_extensions::in_use::{Begun, BegunStep, ConnectorInUse, InUse};
use codepuppy_extensions::install_desk::{self, InstallDesk};
use codepuppy_extensions::kept_catalog;
use codepuppy_extensions::key::counts_in;
use codepuppy_extensions::known::{Known, Unread};
use codepuppy_extensions::language_service::{LanguageReport, LanguageServices, LanguageState};
use codepuppy_extensions::mirrors::DownloadMirrors;
use codepuppy_extensions::own_connector::OwnPackage;
use codepuppy_extensions::preinstalled::is_own;
use codepuppy_extensions::reach::ConnectorService;
use codepuppy_extensions::recovery::{effective_quarantine, plan_startup_recovery, settle_left_over_attempts};
pub use codepuppy_extensions::secrets::PackageCredential;
use codepuppy_extensions::secrets::{CommittedSecrets, PackageSecretView, PackageSecrets, SecretNeed, SecretOutcome};
use codepuppy_extensions::settings::{Setting, SettingKind, SettingRefusal, read_entered, settings};
pub use codepuppy_extensions::skill_consent::AskedSkill;
use codepuppy_extensions::skill_consent::{
    AnswerRefused, SeenSkill, SkillConsent, SkillConsents, SkillContent, SkillFile, SkillKey, SkillScope,
};
use codepuppy_extensions::sources::searched::Searches;
use codepuppy_extensions::standing::{
    ConnectorWait, Held, PackageRuntimeState, Seen, Standing, Unagreed, Works, allowed,
};
use codepuppy_extensions::start::{Start, StartId, Starts};
use codepuppy_extensions::supervisor::{
    BeginAttempt, CrashReport, HostCodeSupervisor, QuarantineState, SupervisorError, SupervisorEvent, SupervisorPolicy,
    TripReason, Unrecorded,
};
use codepuppy_extensions::to_install::{Fetched, Files, Here, Keys, PackageSource, PlaceRefusal, ToInstall};
use codepuppy_extensions::written::{WrittenConnectors, WrittenState, WrittenWord};
use codepuppy_extensions::{Command as ExtensionsCommand, DomainError, apply_command};
use codepuppy_platform::plugin_sources::{OutsideTerms, SystemSources};
use codepuppy_platform::{
    HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, HttpVerb, LoopbackHttpClient, TransportFailure,
    make_executable,
};
use codepuppy_preview::PreviewReadError;
use codepuppy_settings::storage::{StorageFound, StorageStep};
pub use codepuppy_storage::packages_db::LedgerRecovery;
use codepuppy_storage::packages_db::{
    CommittedLedgerRead, ComponentRecord, DesiredState, GrantRecord, HostCodeAttemptRecord, HostCodePhase,
    LedgerComponentKind, LedgerConsents, LedgerMarks, LedgerPackage, LedgerScope, LedgerStoreError, Materialization,
    PackageCommitError, PackageInstall, PackageKey, PackageTree, PackagesLedgerStore, ProjectTrustRecord, PublishError,
    RecoveredLedger, SealedConfig, SealedSecrets, SecretOpenPlan, SecretSealPlan, TrustDecision, content_of,
    write_tree,
};
use codepuppy_storage::{
    EngineStorageInput, ExtensionRuntimeSnapshotStore, ExtensionRuntimeSnapshotV1, HostCodeBinding, PackagesDb,
    PackagesDbError, RuntimeEntry, RuntimePackage, read_raw, relative_path, resolve_data_layout,
    resolve_engine_storage_paths, write_durable,
};
use feature_customization::{ConnectorTransport, OptionKind, OptionRow, OptionValue};
use serde_json::{Map, Value, json};

mod chat_installs;
mod connectors;
mod foreign_plugins;
mod hub;
mod keys;
mod plugin_code;
mod project_plugins;
mod project_trust;

use self::connectors::LaunchedConnector;
pub use self::connectors::{ConnectionTest, HeldConnector, TestOutcome};
pub(super) use self::foreign_plugins::ForeignEntry;
use self::keys::KeyQuestion;
pub use self::keys::KeysOf;
use crate::composition::PlatformWriteHardening;
use crate::runtime::resource_registry::{DataRootKey, KeyBase, KeyPart, ScopeField, SlotView};
use crate::runtime::{
    AcquireError, AcquireRequest, ResourceDriver, ResourceKey, ResourceKind, ResourceRegistry, RuntimeDiagnostics,
    StartContext, StartFailure, StopReport, ThreadExecutor, lock,
};

mod preinstalled;

/// Version of the project trust prompt this host asks; older answers are not carried.
const TRUST_PROMPT_VERSION: u32 = 1;

/// How long a test waits for a connector to start and to answer.
const START_WAIT_MS: u32 = 30_000;

/// Where the media service of the app keeps the parts it cuts out of videos, below the folder the
/// connectors run from (`packages/ui-mac/src/main/connector-launchers.ts`).
const VIDEO_CUTS: &str = "first-party-cache/video";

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
    Import(#[from] ConversionRefusal),
    #[error(transparent)]
    Place(#[from] PlaceRefusal),
    #[error("the file to import cannot be read")]
    ImportUnread(PreviewReadError),
    #[error(transparent)]
    ImportUnfit(LocalFileRefusal),
    #[error(transparent)]
    Setting(SettingRefusal),
    #[error("what the keys were asked for is not there any more as it was")]
    Changed,
    #[error("the package's code cannot be prepared on this computer")]
    HostCode(#[from] HostCodeRefusal),
    #[error("the package files could not be written")]
    FilesUnwritten(MutationFailure<StorageFailure>),
    #[error("the connector needs a key the user has not entered yet")]
    SecretsMissing,
    #[error("the connector waits for the user's authorization")]
    AwaitsAuthorization,
    #[error("nothing about the connector waits for an authorization")]
    NothingToAuthorize,
    #[error("something of the sign-in with the connector is still there")]
    NotSignedOut,
    #[error(transparent)]
    Authorization(#[from] AuthorizationFailure),
    #[error(transparent)]
    ConnectionRecord(#[from] ConnectionRefusal),
    #[error("the connector cannot be tested from here")]
    Untestable,
    #[error("the user has not agreed to the code this plugin of a project runs")]
    CodeNotAllowed,
    #[error("the project has no such plugin any more")]
    PluginGone,
    #[error("what the project brings along cannot be read")]
    ProjectUnread,
}

impl From<LedgerStoreError> for CustomizationError {
    fn from(error: LedgerStoreError) -> Self {
        match error {
            LedgerStoreError::Unavailable(error) => Self::LedgerUnavailable(error),
            LedgerStoreError::Ledger(error) => Self::Ledger(error),
        }
    }
}

impl From<NotPublished> for CustomizationError {
    fn from(why: NotPublished) -> Self {
        match why {
            NotPublished::WrongSize => Self::WrongSize,
            NotPublished::WrongContent => Self::WrongContent,
            NotPublished::Untrusted(error) => Self::CatalogUntrusted(error),
            NotPublished::Archive(refusal) => Self::Archive(refusal),
        }
    }
}

impl From<NoSignIn> for CustomizationError {
    fn from(none: NoSignIn) -> Self {
        match none {
            NoSignIn::Nothing => Self::NothingToAuthorize,
            NoSignIn::KeysFirst => Self::SecretsMissing,
        }
    }
}

impl From<NotBooked> for CustomizationError {
    fn from(why: NotBooked) -> Self {
        match why {
            NotBooked::Authorization(failure) => failure.into(),
            NotBooked::Record(refusal) => refusal.into(),
        }
    }
}

impl From<PublishError> for CustomizationError {
    fn from(error: PublishError) -> Self {
        match error {
            PublishError::FilesUnwritten(failure) => Self::FilesUnwritten(failure),
            PublishError::SnapshotUnpublished => Self::SnapshotUnpublished,
            PublishError::Ledger(error) => Self::Ledger(error),
        }
    }
}

/// One installed package as pages and readers see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageView {
    pub package: LedgerPackage,
    /// Whether it is on, allowed and works. Every channel shows the word that comes of it.
    pub standing: Standing,
    /// Its connectors, those that are switched off among them.
    pub connectors: Vec<HeldConnector>,
    /// Its entries that run in the cloud, as its definition has them.
    pub cloud: Vec<Value>,
    /// It is a plugin of the project whose code the user has not agreed to: it goes on once they do.
    pub awaits_code_consent: bool,
    /// The options its definition declares, with what they are set to.
    pub options: Vec<OptionRow>,
    /// The version the catalog has of it that is newer than this one.
    pub update: Option<String>,
    /// The catalog it came from does not offer it any more. It goes on as it is.
    pub is_withdrawn: bool,
    /// How its language services that are on do, by what it calls them.
    pub services: Vec<(String, LanguageState)>,
}

/// An install a window was asked to agree to. Agreeing covers exactly `definition`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentView {
    pub key: PackageKey,
    pub definition: Arc<PackageDefinition>,
    /// What the fields of a skill or an agent from a file are here.
    pub fields: Vec<FieldMatch>,
    /// What did not survive the conversion of an external plugin, beside those of the `fields` that did not.
    pub notices: Vec<ConversionNotice>,
}

/// An install an engine asked for in a chat, which waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestedView {
    /// The engine's own name for it.
    pub request: String,
    pub definition: Arc<PackageDefinition>,
    /// What of an extension from outside is not here, or not as it was.
    pub notices: Vec<ConversionNotice>,
    /// The project it is for; `None` for all of them.
    pub directory: Option<CanonicalDirectory>,
}

/// What [`ExtensionsHost::look`] found. A later look has a higher number.
#[derive(Default)]
pub(super) struct ExtensionsLook {
    pub(super) number: u64,
    pub(super) view: ExtensionsView,
    /// The key store of the system has yet to be asked for something of what is on ([`ExtensionsHost::open_secrets`]).
    pub(super) is_sealed: bool,
    /// What of that nobody has an answer about yet.
    pub(super) being_read: Vec<SecretNeed>,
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
    /// How the installs go that chats asked for in this run, by the name of each.
    pub in_chats: BTreeMap<String, InChat>,
    /// The skills of connectors that wait for the user's consent.
    pub skills: Vec<AskedSkill>,
    /// From when the user's own configuration counts as it is stored.
    pub configuration: InEffect,
    /// How the connectors work that are on in it, by name.
    pub written: BTreeMap<String, WrittenState>,
    /// How much was news of the starts of the connectors when this was taken.
    pub starts: u64,
    /// The connectors that went on or off since the engine that runs was told.
    pub turned: Vec<ConnectorTurn>,
    /// What the user changed about the abilities the engine brings itself.
    pub builtin: BuiltinPolicy,
    /// The engine that runs could not load what changed last, and works by what was there before.
    pub is_not_loaded: bool,
    /// The ledger cannot be read: the packages are those read last, or none.
    pub is_unreadable: bool,
    /// What the user changed about the engine or what this app comes with cannot be read ([`Known`]), or the file of
    /// a key that was entered.
    pub is_unsure: bool,
    /// The operating-system key store did not answer when reading one or more sealed package keys.
    pub key_store_unavailable: bool,
    /// As [`CustomizationServices::has_document_runtime`].
    pub has_document_runtime: Option<bool>,
    /// The engine that ran as this was read: what it said of the packages is what counts here.
    pub engine: Option<EngineGeneration>,
    /// The active account had a waiting install card ended by an earlier account change and has not been told yet.
    pub install_ended_by_account_change: bool,
}

impl ExtensionsView {
    /// One committed package row in `scope`, if installed.
    pub fn package(&self, id: &PackageId, scope: &InstallScope) -> Option<&PackageView> {
        self.packages.iter().find(|row| &row.package.key.id == id && &row.package.key.scope == scope)
    }

    /// The effective state of one package, as every reader shows it.
    pub fn state_of(&self, id: &PackageId, scope: &InstallScope) -> Option<PackageRuntimeState> {
        self.package(id, scope).map(|row| row.standing.state())
    }

    /// Whether a package that is only for `project` waits until the user trusts that.
    pub fn awaits_trust(&self, project: &ProjectId) -> bool {
        let mut own = self.packages.iter().filter(|row| row.package.key.project() == Some(project.as_str()));
        own.any(|row| row.standing.allowed == Err(Held::Unagreed(Unagreed::Project)))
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
    /// Where it downloads from.
    pub mirrors: Option<&'static DownloadMirrors>,
}

impl ConnectorLaunch {
    /// The entry of the package that declares it.
    pub fn entry(&self) -> Option<&RuntimeEntry> {
        self.package.entry_of(&self.connector)
    }

    /// The project its package is installed for; `None` for one that applies everywhere.
    pub fn project(&self) -> Option<CanonicalDirectory> {
        self.package.project()
    }

    /// What says that it went on, for [`ConnectorLauncher::follow`].
    pub fn turned_on(&self) -> Option<ConnectorTurn> {
        self.package.turned_on(&self.connector)
    }

    /// The start of it, to be asked for whether it still is one of what is on.
    fn begun(&self) -> Option<Begun> {
        let step = BegunStep::Start { setup: self.package.setup_of(self.entry()?) };
        Some(Begun { package: self.package.key()?, entry: self.connector.entry_id.clone(), step })
    }
}

/// What an engine said of a connector.
pub enum ConnectorWord {
    OfPackage {
        package: PackageKey,
        entry: String,
        seen: Seen,
    },
    /// Of the one of this name in the user's own configuration.
    Written(String, WrittenWord),
}

impl ConnectorWord {
    /// Whether the engine may say more in a while.
    pub fn is_open(&self) -> bool {
        match self {
            Self::OfPackage { seen, .. } => seen.works == Works::Loading,
            Self::Written(_, word) => word.is_open(),
        }
    }
}

/// How an engine says connectors are, each in the place of the one it was asked about.
pub struct ListedConnectors {
    pub by: EngineGeneration,
    pub of_packages: Vec<Works>,
    /// Those the user wrote, each with whether it keeps a sign-in of theirs there; `None` where it did not say.
    pub written: Vec<(Works, Option<bool>)>,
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

    /// The engine that runs the packages now, for the user. Only what it says of one says that it works. Waits for
    /// nothing.
    fn present(&self) -> Option<EngineGeneration> {
        None
    }

    /// Every engine that is there, those that still start or end among them. Waits for nothing.
    fn engines(&self) -> Vec<EngineGeneration> {
        self.present().into_iter().collect()
    }

    /// Does `work` where no engine is there, and lets none begin before it is done. Returns whether it was. An engine
    /// that is to start waits for it, so it waits for none.
    fn between_engines(&self, work: &mut dyn FnMut()) -> bool {
        let is_free = self.engines().is_empty();
        if is_free {
            work();
        }
        is_free
    }

    /// How the engine that runs now says each of `on` is, and each connector the user has in the configuration
    /// themselves under a name of `written`. One it has not taken up as it is set now it says nothing of. Runs off the
    /// frame, starts nothing and keeps no engine from ending.
    fn listed(&self, _on: &[ConnectorLaunch], _written: &[String]) -> Option<ListedConnectors> {
        None
    }

    /// The last start of each connector on this computer, as the engine tells of them that runs now. Waits for nothing.
    fn starts(&self) -> Arc<Starts> {
        Arc::default()
    }

    /// Has the engine that runs now start the connector it knows as `name` in `folder` once more. Runs off the frame.
    /// Returns whether it was asked to.
    fn start_again(&self, _name: &str, _folder: &CanonicalDirectory) -> bool {
        false
    }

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
    /// as in [`Self::load_packages`], which has it loaded. The names of the connectors that are `written` in it are
    /// theirs; where it has others on by now it is not handed over.
    fn hand_over_configuration(
        &self,
        _builtin: Map<String, Value>,
        _written: &BTreeMap<String, Sha256Digest>,
    ) -> HandOver {
        HandOver::NoneRuns
    }

    /// The connectors that are `written`, by name, each with all that is written of it, are the user's own from now on:
    /// what ends under one of these names ends nothing of theirs. A name an engine is being told something of stays with
    /// whoever has it until the engine has answered. Returns those that are the user's own now. Waits for nothing: where
    /// others are `written`, whoever hears of it [once that is over](Self::when_free) does this again.
    fn leave_to_the_user(&self, written: BTreeMap<String, Sha256Digest>) -> BTreeMap<String, Sha256Digest> {
        written
    }

    /// Has `go_on` called as soon as a name is free that could not change hands as it [was to](Self::leave_to_the_user).
    fn when_free(&self, _go_on: Box<dyn Fn() + Send + Sync>) {}

    /// Whether what runs in `folder` under the name of `turn` is that connector, and not one of the user's own
    /// or of another package. Waits for nothing.
    fn runs(&self, turn: &ConnectorTurn, folder: &CanonicalDirectory) -> bool {
        counts_in(turn.project.as_ref(), folder)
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

    /// [`Self::prepare`] with what is `on`, and again where that is something else once it was told.
    fn prepare_with(&self, folder: &CanonicalDirectory, on: &dyn Fn() -> Option<Vec<ConnectorLaunch>>) {
        let mut told = None;
        while let Some(on) = on().filter(|on| told.as_ref() != Some(on)) {
            self.prepare(folder, &on);
            told = Some(on);
        }
    }

    /// The services of the connectors that are on. From now on nothing is let through to any other for the sake of
    /// a connector, and what is open to one ends. Not from a frame.
    fn serve(&self, _on: Vec<ConnectorService>) {}

    /// The folders the user has open now. Returns whether a service was let through before that is not any more:
    /// what is open to it ends with [`Self::end_unreached`].
    fn show(&self, _folders: BTreeSet<CanonicalDirectory>) -> bool {
        false
    }

    /// Ends every connection that is open to a service that is no longer let through. Not from a frame.
    fn end_unreached(&self) {}
}

/// What the Customization Center needs from outside this process. A service that is absent makes its
/// actions refuse by name.
#[derive(Clone)]
pub struct CustomizationServices {
    pub http: Arc<dyn HttpExchangePort>,
    pub catalog: Option<CatalogSource>,
    pub authorizer: Option<Authorizer>,
    pub launcher: Option<Arc<dyn ConnectorLauncher>>,
    /// The folder of the packages this app comes with.
    pub preinstalled: Option<PathBuf>,
    /// On what terms the command of a marketplace says where a plugin is.
    pub terms: Option<Arc<OutsideTerms>>,
    /// Where the connectors download from, which goes by the language of the app.
    pub mirrors: Option<&'static DownloadMirrors>,
    /// What the code of a plugin is prepared with that needs packages of npm.
    pub code_tools: Option<Arc<dyn CodeTools>>,
    /// Whether the document runtime this app comes with is there. `None` when nobody can tell.
    pub has_document_runtime: Option<bool>,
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
            terms: None,
            mirrors: None,
            code_tools: None,
            has_document_runtime: None,
        }
    }
}

type Instances = ResourceRegistry<Arc<dyn ConnectorInstance>>;
/// What may be started, each until a change takes it out of use ([`ConnectorRuntime::retire`]).
type Launches = Arc<Mutex<HashMap<ResourceKey, Arc<LaunchedConnector>>>>;
/// What came to the end of its start only after that, when whoever runs it had been told of the change already.
type Late = Arc<Mutex<Vec<ConnectorTurn>>>;

/// The connector instances this process runs: one per connector, project and authorization, shared
/// by whoever uses it and reclaimed by the resource registry when nobody does.
#[derive(Clone)]
pub struct ConnectorRuntime {
    registry: Instances,
    launches: Launches,
    late: Late,
    launcher: Arc<dyn ConnectorLauncher>,
    ids: Arc<dyn IdMintPort>,
}

struct LaunchDriver {
    launcher: Arc<dyn ConnectorLauncher>,
    launches: Launches,
    late: Late,
}

impl ResourceDriver<Arc<dyn ConnectorInstance>> for LaunchDriver {
    fn start_instance(&self, context: &StartContext) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let connector = lock(&self.launches).get(&context.key).cloned();
        let connector = connector.ok_or_else(|| StartFailure::clean("connector-unknown"))?;
        let started = self.launcher.launch(&connector.launch, context);
        if !lock(&self.launches).contains_key(&context.key) {
            lock(&self.late).extend(connector.launch.turned_on());
        }
        started
    }

    fn stop_instance(&self, handle: &Arc<dyn ConnectorInstance>, within_ms: u32) -> StopReport {
        handle.stop(within_ms)
    }

    fn disconnect_instance(&self, _handle: &Arc<dyn ConnectorInstance>) {
        // Every instance here was started by this process, so there is none to merely let go of.
    }
}

impl ConnectorRuntime {
    pub fn new(
        launcher: Arc<dyn ConnectorLauncher>,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> Self {
        let registry = Instances::new(clock, Arc::clone(&ids), Arc::new(ThreadExecutor), diagnostics);
        let (launches, late) = (Launches::default(), Late::default());
        for kind in [ResourceKind::Connection, ResourceKind::Container] {
            let (launches, late) = (Arc::clone(&launches), Arc::clone(&late));
            registry.register_driver(kind, Arc::new(LaunchDriver { launcher: Arc::clone(&launcher), launches, late }));
        }
        Self { registry, launches, late, launcher, ids }
    }

    /// Has the connector start and answer. Returns what came of it, with the engine that ran it.
    fn test(&self, connector: &LaunchedConnector, window: WindowId) -> (Verdict, Option<EngineGeneration>) {
        let before = self.launcher.present();
        let verdict = self.start(connector, window);
        // With another in the place of the one that ran, nobody knows which of them it was.
        let by = self.launcher.present().filter(|now| before.is_none_or(|before| before == *now));
        (verdict, by)
    }

    /// Whether nothing took the connector of `key` out of use since it was let to start.
    fn lets(&self, key: &ResourceKey) -> bool {
        lock(&self.launches).contains_key(key)
    }

    /// Has the connector of `key` start and answer, once it is let to. Several who ask at once share one start; one
    /// that answered an earlier test is asked again.
    fn start(&self, LaunchedConnector { key, launch, .. }: &LaunchedConnector, window: WindowId) -> Verdict {
        let is_idle = |slot: &SlotView| slot.state() == RuntimeState::Ready && slot.occupancy.is_idle();
        if let Some(slot) = self.registry.view(key).filter(is_idle) {
            self.registry.retire(key, slot.generation);
        }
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
        match self.registry.acquire_blocking(request) {
            Ok(leased) => {
                self.registry.release(key, &leased.lease).ok();
                Verdict::Healthy
            }
            Err(AcquireError::StartFailed(failure)) => Verdict::of_failed_start(failure.code.as_str()),
            // It did not come to an end that says anything about the connector.
            Err(_) => Verdict::Unknown,
        }
    }

    /// Stops the instances whose start `is_over` picks: what they were started from is no longer in
    /// force. One that is asked for and not started yet is not started any more, and nobody waits for one that starts.
    fn retire(&self, is_over: impl Fn(&Begun) -> bool) {
        let over: Vec<_> = lock(&self.launches).extract_if(|_, connector| is_over(&connector.begun)).collect();
        for (key, _) in over {
            if let Some(slot) = self.registry.view(&key) {
                self.registry.end_generation(&key, slot.generation);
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
    /// Fetches one coherent publication, for as long as it `goes_on`.
    pub fn run(
        &self,
        clock: &dyn ClockPort,
        goes_on: impl Fn() -> bool,
    ) -> Result<CatalogCandidate, CustomizationError> {
        let CatalogSource { base, verifier, .. } = &self.source;
        self.trust.publication(base, clock, verifier.as_ref(), &|url, within, most| match goes_on() {
            true => download(self.http.as_ref(), url, within, most),
            false => Err(CustomizationError::Unreachable(TransportFailure::Timeout)),
        })
    }
}

/// What an install was agreed to as. It goes with the install through every step of it.
struct InstallOrder {
    scope: LedgerScope,
    consent: InstallConsent,
    /// How often the user had removed the package when they agreed.
    removals: RemovalStamp,
    /// The account epoch this install belongs to; `None` for the app's own preinstalled seed.
    account: Option<AccountEpoch>,
    answer: InstallAnswer,
}

/// An install the user agreed to whose files are still to be fetched, checked and unpacked.
pub struct PackageFetch {
    services: CustomizationServices,
    definition: Arc<PackageDefinition>,
    source: PackageSource,
    /// The keys it is given, if it comes with any.
    keys: Option<KeysOf<SecretSealPlan>>,
    /// Where the trees of the packages and of their code are kept.
    packages: PathBuf,
    runtime: PathBuf,
    order: InstallOrder,
}

/// A package whose files are here, checked and unpacked, and which nothing of is installed yet.
pub struct PackageFiles<K = SealedSecrets> {
    definition: Arc<PackageDefinition>,
    fetched: Fetched,
    keys: Option<KeysOf<K>>,
    order: InstallOrder,
}

/// Reads the file at a path below `root`; one that cannot be read is not there.
fn below(root: PathBuf) -> impl Fn(&str) -> Option<Vec<u8>> {
    move |path| match read_raw(&root.join(path)) {
        Ok(RawReadOutcome::Bytes(content)) => Some(content),
        Ok(RawReadOutcome::Missing) | Err(_) => None,
    }
}

impl PackageFetch {
    /// Runs off the frame and without the extensions host, however long the service takes. The keys the package is given
    /// are [sealed](PackageFiles::seal) after that. Nothing it leaves behind is installed: the ledger names it once it is
    /// committed, and sweeps it away otherwise.
    pub fn run(self) -> Result<PackageFiles<SecretSealPlan>, CustomizationError> {
        let Self { services, definition, source, keys, packages, runtime, order } = self;
        let here = below(packages.join(definition.content.digest().to_hex()));
        let get = |url: &str, within, most| download(services.http.as_ref(), url, within, most);
        let fetched = source.fetch(&definition, here, &get, (services.code_tools.as_deref(), services.mirrors));
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(error) => {
                order.answer.failed(error.clone());
                return Err(error);
            }
        };
        let package = PackageFiles { definition, fetched, keys, order };
        // The commit finds them there. It puts back what a sweep took meanwhile, and says so if it cannot.
        package
            .trees(&packages, &runtime)
            .iter()
            .try_for_each(|tree| write_tree(tree, &PlatformWriteHardening, make_executable))
            .ok();
        Ok(package)
    }
}

impl PackageFiles<SecretSealPlan> {
    /// Whether it comes with no key, so that nobody is asked for one.
    pub fn is_plain(&self) -> bool {
        self.keys.as_ref().is_none_or(KeysOf::is_empty)
    }

    /// [Seals](KeysOf::seal) the keys it comes with. The key store of the system may ask the user before it does, so never
    /// where the files of another package wait for that.
    pub fn seal(self) -> Result<PackageFiles, CustomizationError> {
        let Self { definition, fetched, keys, order } = self;
        match keys.map(KeysOf::seal).transpose() {
            Ok(keys) => Ok(PackageFiles { definition, fetched, keys, order }),
            Err(error) => {
                order.answer.failed(error.clone());
                Err(error)
            }
        }
    }
}

impl<K> PackageFiles<K> {
    /// The trees of the package, each with the folder it is unpacked into.
    fn trees(&self, packages: &Path, runtime: &Path) -> Vec<PackageTree<'_>> {
        let own = PackageTree {
            root: packages.join(self.definition.content.digest().to_hex()),
            files: &self.fetched.files,
            programs: self.definition.programs(),
        };
        let code = self.fetched.code.iter().map(|code| &code.runtime).map(|code| PackageTree {
            root: runtime.join(code.digest.digest().to_hex()),
            files: &code.files,
            // The engine loads it; nothing of it is run.
            programs: BTreeSet::new(),
        });
        [own].into_iter().chain(code).collect()
    }
}

/// What the user typed for the settings of a package, as it was read for the version that was installed then. It is
/// never read once more: what it was typed for may be something else by then.
pub struct TypedOptions<K> {
    options: BTreeMap<String, String>,
    /// The credentials among it.
    keys: KeysOf<K>,
}

impl TypedOptions<SecretSealPlan> {
    /// Whether none of it is a credential, so that nobody is asked for a key.
    pub fn is_plain(&self) -> bool {
        self.keys.is_empty()
    }

    /// [Seals](KeysOf::seal) the credentials among it.
    pub fn seal(self) -> Result<TypedOptions<SealedSecrets>, CustomizationError> {
        let Self { options, keys } = self;
        Ok(TypedOptions { options, keys: keys.seal()? })
    }
}

/// What the part `item` of another tool is here, and what it is installed as.
fn taken_over(
    item: &ForeignBatchItem,
) -> Result<(AcceptedConversion, &ForeignTargetScope, PackageKey), ForeignFailure> {
    let target = item.target_scope.as_ref().map_err(|failure| *failure)?;
    let plugin = item.plugin.as_ref().map_err(|failure| *failure)?.clone();
    let accepted = plugin.accept().map_err(|_| ForeignFailure::InvalidDefinition)?;
    accepted.definition.check_names().map_err(|_| ForeignFailure::InvalidDefinition)?;
    let key = PackageKey { id: accepted.definition.id.clone(), scope: target.install_scope() };
    Ok((accepted, target, key))
}

fn foreign_failure_of(error: CustomizationError) -> ForeignFailure {
    let kind = match error {
        CustomizationError::Changed => return ForeignFailure::Changed,
        CustomizationError::Ledger(PackagesDbError::Storage(storage)) => ForeignInstallErrorKind::Storage(storage),
        CustomizationError::Setting(_) | CustomizationError::Place(PlaceRefusal::Key(_)) => {
            ForeignInstallErrorKind::SettingRefusal
        }
        CustomizationError::Ledger(PackagesDbError::ComponentConflict) => ForeignInstallErrorKind::ComponentConflict,
        CustomizationError::Import(_) | CustomizationError::Place(_) | CustomizationError::Refused(_) => {
            ForeignInstallErrorKind::InvalidDefinition
        }
        _ => ForeignInstallErrorKind::Other,
    };
    ForeignFailure::from_install_error(kind)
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

pub type InstallEnd = install_desk::InstallEnd<CustomizationError>;
pub type AwaitedInstall = install_desk::AwaitedInstall<CustomizationError>;
type InstallAnswer = install_desk::InstallAnswer<CustomizationError>;

impl InstallFailure for CustomizationError {
    fn fault(&self) -> InstallFault {
        match self {
            Self::NotOffered => InstallFault::NotOffered,
            Self::Withdrawn => InstallFault::TakenBack,
            Self::ConsentChanged => InstallFault::NotAsShown,
            Self::WrongContent | Self::WrongSize => InstallFault::NotThePublishedFile,
            Self::Unreachable(_) | Self::Answered(_) | Self::AddressRefused => InstallFault::OutOfReach,
            _ => InstallFault::NotCommitted,
        }
    }
}

// ── the credentials of the packages ──────────────────────────────────────────────────────────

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

// ── the host ─────────────────────────────────────────────────────────────────────────────────

/// What an install goes on with once the user agrees to it.
struct PendingConsent {
    package: ToInstall,
    scope: LedgerScope,
}

/// Where the packages of the data root live.
struct PackageRoots {
    packages: PathBuf,
    runtime: PathBuf,
    video_cuts: PathBuf,
    /// The publication of the last refresh.
    catalog: PathBuf,
    data_root: PathBuf,
}

/// The extensions ledger of one data root and what gates each package.
pub struct ExtensionsHost {
    store: PackagesLedgerStore,
    /// `None` when the snapshot store lies outside a data root layout, and then nothing is published.
    roots: Option<PackageRoots>,
    /// Whether the engines that run work by the user's own configuration, which they load with the packages.
    configuration: ConfigurationUse,
    /// The connectors in it.
    written: WrittenConnectors,
    /// Why what nobody pressed for is not done: a part of a package has yet to [give way](Room) to one of these, or
    /// the list the engines read says less than the ledger since the start. Nobody but the loop tries that again.
    behind: Option<CustomizationError>,
    supervisor: HostCodeSupervisor,
    /// The latest time this host was told, for changes asked for without one.
    last_seen: UtcTimestamp,
    /// What the engines that run have read of the packages.
    loads: Loads,
    /// What they said of each part that is more than read.
    heard: Heard,
    /// What the engines said of the language services, which they start by themselves.
    languages: LanguageServices,
    services: CustomizationServices,
    runtime: Option<ConnectorRuntime>,
    shelf: CatalogShelf,
    /// What the page asks about for a chat is pinned to what the catalog offered when that asked.
    installs: InstallDesk<PendingConsent, ToInstall, CustomizationError>,
    /// Of those on their way, the ones the user allowed in chats whose files nobody fetches yet.
    agreed: Vec<PackageFetch>,
    /// The installs chats asked for, for whoever asks what became of one.
    chat_installs: ChatInstalls<ChatInstall<HubInstallRequest, CustomizationError>>,
    /// How often the user removed each package since this host is here.
    removals: RemovalTracker,
    skills: SkillConsents,
    /// The packages that may run.
    usable: HashSet<PackageKey>,
    /// Their connectors, and those an engine has still to hear of.
    turns: Turns,
    /// What the user asked of their accounts with the connectors.
    accounts: ConnectorAccounts,
    /// The files the windows showed when they were last looked at.
    shown: Vec<ShownFile>,
    credentials: Arc<PackageCredentials>,
    /// What code each load of an engine is of. How it went the supervisor knows.
    attempts: HashMap<HostCodeAttemptId, HostCodeAttemptRecord>,
    /// The committed rows and their runtime snapshot as last read after a recovery or a commit.
    /// Pages and projections read this copy, so drawing a frame never queries the database (R5).
    committed: Committed,
    /// The packages of this app that could not be installed, each with the reason.
    not_preinstalled: Known<Vec<(String, CustomizationError)>>,
    /// What was read outside the catalogue, and what the assistant looked for.
    searches: Searches,
    /// How often [`Self::look`] was asked.
    looks: u64,
    /// What the key store of the system is asked, for whoever needs what is sealed.
    asks: Arc<KeyQuestion>,
    /// The ledger was opened with something sealed, and nobody has asked for that yet: what comes on with the first
    /// answer was on from the start.
    opens_with_start: bool,
}

/// Committed package rows, the trust decisions of their projects and the runtime snapshot the
/// ledger derives from them.
#[derive(Clone, Debug, Default)]
struct Committed {
    packages: Vec<LedgerPackage>,
    trust: BTreeMap<ProjectId, TrustDecision>,
    /// Packages whose host code the user granted for their installed definition.
    host_code_granted: HashSet<PackageKey>,
    connections: Connections,
    snapshot: Option<ExtensionRuntimeSnapshotV1>,
    /// Custody state of every committed enabled package's secret references.
    secrets: PackageSecrets,
    builtin: Known<BuiltinPolicy>,
}

impl Committed {
    /// Those that are not of the catalogue, each with what is known of it.
    fn others(&self) -> impl Iterator<Item = (&PackageId, &PackageFacts)> {
        let packages = self.packages.iter().filter(|package| !package.is_from_catalog);
        packages.map(|package| (&package.key.id, package.facts.as_ref()))
    }

    /// The package of `key` as the engine sees it.
    fn runtime(&self, key: &PackageKey) -> Option<&RuntimePackage> {
        self.snapshot.as_ref()?.package(key)
    }

    fn trust_of(&self, package: &LedgerPackage) -> ProjectTrustState {
        let InstallScope::Project { project_id } = &package.key.scope else { return ProjectTrustState::NotRequired };
        match self.trust.get(project_id) {
            Some(TrustDecision::Trusted) => ProjectTrustState::Trusted,
            Some(_) => ProjectTrustState::Denied,
            None => ProjectTrustState::Undecided,
        }
    }

    /// What the package's validated definition asks the user to consent to: running host code. It
    /// waits until the user granted it for the installed definition.
    fn consent_of(&self, package: &LedgerPackage) -> McpSkillConsentState {
        let host_code = package.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin);
        match (host_code, self.host_code_granted.contains(&package.key)) {
            (false, _) => McpSkillConsentState::NotRequired,
            (true, true) => McpSkillConsentState::Granted,
            (true, false) => McpSkillConsentState::Pending,
        }
    }

    /// Whether the package may run, with what is on record of its code in `quarantine`.
    fn allows(&self, package: &LedgerPackage, quarantine: QuarantineState) -> Result<(), Held> {
        allowed(self.trust_of(package), self.consent_of(package), quarantine)
    }

    /// The packages as far as an engine that runs has them.
    fn rows(&self) -> Vec<Row> {
        let row = |package: &LedgerPackage| {
            let runtime = self.runtime(&package.key);
            // A part whose code is held back is not live in what the engine reads.
            let is_allowed = self.allows(package, QuarantineState::Clear).is_ok();
            let live = runtime.iter().filter(|_| is_allowed).flat_map(|runtime| &runtime.entries);
            let live = live.filter(|entry| entry.live());
            let on = package.components.iter().filter(|part| package.enabled && part.enabled);
            Row {
                key: package.key.clone(),
                content: *content_of(package).digest(),
                reads: Sha256Digest::hash_bytes(&serde_json::to_vec(&runtime).unwrap_or_default()),
                parts: on.map(|part| (part.kind, part.entry_id.clone())).collect(),
                code: live.filter_map(|entry| Some((entry.id()?.to_owned(), entry.code()?))).collect(),
                is_allowed,
            }
        };
        self.packages.iter().map(row).collect()
    }
}

/// What the user can set for `package`, each as the engine reads it: what the user set, or else the
/// package's default. The value of a sensitive one stays where it is; an unsealed or unreadable
/// credential file counts as unset so the page shows which key is missing, while a key waiting on an
/// unavailable key store (or on a package that is switched off and unopened) stays marked hidden.
fn options_of(package: &RuntimePackage, is_enabled: bool, held: PackageSecretView<'_>) -> Vec<OptionRow> {
    let default = |key: &str| package.option_defs.as_ref()?.get(key)?.get("default");
    let row = |setting: Setting| {
        let value = if setting.is_sensitive() {
            let is_set = setting
                .secret()
                .is_some_and(|id| if is_enabled { held.is_hidden(id) } else { package.secret_refs.contains_key(id) });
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

const fn transport_of(endpoint: &ConnectorEndpoint) -> ConnectorTransport {
    match endpoint {
        ConnectorEndpoint::Http { .. } => ConnectorTransport::Http,
        ConnectorEndpoint::Stdio { .. } => ConnectorTransport::Stdio,
        ConnectorEndpoint::LocalApp { .. } => ConnectorTransport::LocalAppBundle,
        ConnectorEndpoint::Container { .. } => ConnectorTransport::DockerContainer,
    }
}

/// The places of the data root `snapshot` belongs to, in the storage the desktop composes (isolated
/// under the data root).
fn package_roots(snapshot: &ExtensionRuntimeSnapshotStore) -> Option<(PackageRoots, PathBuf)> {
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
    Some((
        PackageRoots {
            packages: layout.path(LayoutKey::Packages).to_path_buf(),
            runtime: layout.path(LayoutKey::Runtime).to_path_buf(),
            video_cuts: layout.path(LayoutKey::ConnectorRuntime).join(VIDEO_CUTS),
            catalog: layout.path(LayoutKey::CatalogChannels).to_path_buf(),
            data_root: root.to_path_buf(),
        },
        paths.data_home,
    ))
}

impl ExtensionsHost {
    /// Opens the ledger's runtime view: interrupted transactions are rolled back, quarantines the
    /// ledger recorded are restored, and every committed transaction republishes the runtime
    /// snapshot before it is finished. A ledger that could not be opened stays reported; nothing
    /// pretends it is empty. No engine runs yet, or any more, that began to load code of a package
    /// by this ledger: what it has under way the last run of the application left behind.
    pub fn open(
        ledger: crate::composition::PackagesLedger,
        snapshot: ExtensionRuntimeSnapshotStore,
        generation: EngineGeneration,
        clock: &dyn ClockPort,
    ) -> Self {
        let mut supervisor = HostCodeSupervisor::new(SupervisorPolicy::default());
        supervisor.engine_started(generation);
        let (roots, plugin_data) = package_roots(&snapshot).unzip();
        let crate::composition::PackagesLedger { existing, create } = ledger;
        let store = PackagesLedgerStore::open(existing, create, snapshot, plugin_data);
        let now = clock.now_utc();
        let mut host = Self {
            store,
            roots,
            configuration: ConfigurationUse::default(),
            written: WrittenConnectors::default(),
            behind: None,
            supervisor,
            looks: 0,
            last_seen: now,
            loads: Loads::default(),
            heard: Heard::default(),
            languages: LanguageServices::default(),
            services: CustomizationServices::default(),
            runtime: None,
            shelf: CatalogShelf::default(),
            installs: InstallDesk::default(),
            agreed: Vec::new(),
            chat_installs: ChatInstalls::default(),
            removals: RemovalTracker::default(),
            skills: SkillConsents::default(),
            usable: HashSet::new(),
            turns: Turns::default(),
            accounts: ConnectorAccounts::default(),
            shown: Vec::new(),
            credentials: Arc::default(),
            attempts: HashMap::new(),
            committed: Committed::default(),
            not_preinstalled: Known::default(),
            searches: Searches::default(),
            asks: Arc::default(),
            opens_with_start: false,
        };
        if let Some(recovered) = host.store.recover(now, true, TRUST_PROMPT_VERSION) {
            host.apply_recovered(recovered, now, true);
        }
        if host.is_unreadable() {
            host.committed.builtin.take(Err(Unread), BuiltinPolicy::default);
        }
        host
    }

    fn observe(&mut self, at: UtcTimestamp) {
        if at > self.last_seen {
            self.last_seen = at;
        }
    }

    /// Projects raw rows read by storage into the committed domain view.
    fn project_committed(&self, read: CommittedLedgerRead) -> Result<Committed, PackagesDbError> {
        let CommittedLedgerRead { packages, trust, snapshot, connections, builtin_json } = read;
        let mut host_code_granted = HashSet::new();
        for package in
            snapshot.packages.iter().filter(|package| package.grants.iter().any(|grant| grant == HOST_CODE_CAPABILITY))
        {
            host_code_granted.insert(package.key().ok_or(PackagesDbError::Integrity)?);
        }
        let connections = Connections::read(connections.into_iter().map(|row| (row.package, row.record_json)));
        let mut builtin = self.committed.builtin.clone();
        builtin.take(BuiltinPolicy::read(builtin_json.as_deref()), BuiltinPolicy::default);
        let enabled: HashSet<&PackageKey> = packages.iter().filter(|pkg| pkg.is_on()).map(|pkg| &pkg.key).collect();
        let mut secrets = self.committed.secrets.clone();
        secrets.follow(snapshot.packages.iter().filter_map(|pkg| {
            let key = pkg.key()?;
            let is_on = enabled.contains(&key);
            Some(CommittedSecrets { key, is_on, refs: &pkg.secret_refs })
        }));
        Ok(Committed { packages, trust, host_code_granted, connections, snapshot: Some(snapshot), secrets, builtin })
    }

    /// Prepares what is `due` of the sealed credentials for whoever asks for them without this host.
    fn sealed(&self, due: impl FnOnce(&PackageSecrets) -> Vec<SecretNeed>) -> Option<SecretOpenPlan> {
        let Ok(Some(db)) = self.store.existing() else { return None };
        let items = due(&self.committed.secrets);
        (!items.is_empty()).then(|| db.secret_open_plan(items))
    }

    fn take_opened(&mut self, answer: SecretOutcome) {
        let untold = self.turns.turned().to_vec();
        self.committed.secrets.settle(answer);
        self.note_turned();
        // What is on from the start is no change, and an engine that comes later goes by what is on then.
        if std::mem::take(&mut self.opens_with_start) && self.present().is_none() {
            self.turns.only(&untold);
        }
    }

    /// The credentials `given` to the package `key` are open once they are committed: the user entered them just now, so
    /// nobody asks the key store for them again.
    fn open_given(&mut self, key: &PackageKey, given: &SealedSecrets) {
        let Some(package) = self.committed.runtime(key).filter(|_| !given.is_empty()) else { return };
        let opened = given.opened(&package.secret_refs);
        self.committed.secrets.settle(opened);
        self.note_turned();
    }

    /// Reads the committed rows again. A ledger that cannot be read is reported and the rows read
    /// before stay: a read failure is never shown, or published, as an empty ledger.
    fn reload(&mut self) -> Result<(), CustomizationError> {
        let Some(read) = self.store.read_committed(TRUST_PROMPT_VERSION)? else { return Ok(()) };
        let committed = self.project_committed(read)?;
        let before = std::mem::replace(&mut self.committed, committed);
        let packages = self.committed.snapshot.as_ref().map_or(&[][..], |list| &list.packages);
        self.accounts.follow_names(|name, project| {
            let here = packages.iter().filter(|package| package.project().as_ref() == project);
            here.flat_map(|package| package.connectors_among(|_| true).into_iter().map(move |part| (package, part)))
                .find(|(package, part)| {
                    package.entry_of(part).is_some_and(|entry| entry.host_name.as_deref() == Some(name))
                })
                .map(|(package, part)| ConnectorOf::in_package(&package.key()?, &part))
        });
        self.note_change(&before);
        self.note_turned();
        Ok(())
    }

    /// Notes what the engines that run have to load, which have what was there `before`.
    fn note_change(&mut self, before: &Committed) {
        let is_decided = before.trusted_projects() != self.committed.trusted_projects();
        let list = self.committed.snapshot.as_ref().map_or(0, |list| list.revision);
        self.loads.changed(&before.rows(), &self.committed.rows(), is_decided, list);
        if before.builtin.get() != self.committed.builtin.get() {
            self.loads.note();
        }
    }

    /// Has the engines that run load what is noted, now that it is published. They take up the user's own configuration with
    /// it, so while a name in that has yet to change hands it stays noted.
    fn load_noted(&mut self) {
        if self.written.due().is_some() {
            return;
        }
        let Some(Asks { packages, is_code }) = self.loads.to_ask() else { return };
        let builtin = self.builtin().engine_config();
        let launcher = self.services.launcher.as_ref();
        self.loads.asked(packages, launcher.and_then(|launcher| launcher.load_packages(builtin, is_code)));
    }

    /// The engine that runs now, for the user.
    pub(super) fn present(&self) -> Option<EngineGeneration> {
        self.services.launcher.as_ref()?.present()
    }

    fn has_engines(&self) -> bool {
        self.services.launcher.as_ref().is_some_and(|launcher| !launcher.engines().is_empty())
    }

    /// Whether newer versions of what this app comes with waited for the engines, and can come now. Says so once.
    pub(super) fn own_updates_go_on(&mut self) -> bool {
        self.shelf.own_goes_on(self.has_engines())
    }

    fn starts(&self) -> Arc<Starts> {
        self.services.launcher.as_ref().map(|launcher| launcher.starts()).unwrap_or_default()
    }

    /// Whether an engine runs that `view` knows nothing of, or none any more, or it told of a start since.
    pub(super) fn is_past(&self, view: &ExtensionsView) -> bool {
        view.engine != self.present() || view.starts != self.starts().news()
    }

    /// What asks the engine that runs how the connectors are that are on; what it says is for
    /// [`Self::engine_said`]. `None` when none is on, or no engine runs.
    pub fn ask_engine(&self) -> Option<impl FnOnce() -> Vec<ConnectorWord> + Send + 'static> {
        let launcher = self.services.launcher.clone().filter(|launcher| launcher.present().is_some())?;
        let on = self.launches();
        // Of what it has not loaded yet it would say how that was before.
        let is_loaded = self.reads_configuration() == Works::Unseen;
        let (names, written): (Vec<_>, Vec<_>) = self.written.on().clone().into_iter().filter(|_| is_loaded).unzip();
        if on.is_empty() && names.is_empty() {
            return None;
        }
        Some(move || {
            let Some(listed) = launcher.listed(&on, &names) else { return Vec::new() };
            let seen = |revision, works| Seen { by: Some(listed.by), revision, works };
            let of_packages = on.iter().zip(listed.of_packages).filter_map(|(launch, works)| {
                let seen = seen(launch.package.setup_of(launch.entry()?), works);
                let (package, entry) = (launch.package.key()?, launch.connector.entry_id.clone());
                Some(ConnectorWord::OfPackage { package, entry, seen })
            });
            let written = names.into_iter().zip(written).zip(listed.written);
            let written = written.map(|((name, revision), (works, is_signed_in))| {
                ConnectorWord::Written(name, WrittenWord { seen: seen(revision, works), is_signed_in })
            });
            of_packages.chain(written).collect()
        })
    }

    /// Takes in what the engine `said` of what still is on. Returns whether any of it is news.
    pub fn engine_said(&mut self, said: Vec<ConnectorWord>) -> bool {
        let now = self.now_in_use();
        said.into_iter().fold(false, |is_news, word| {
            let is_new = match word {
                ConnectorWord::OfPackage { package, entry, seen } => {
                    let word = Begun { package, entry, step: BegunStep::Word(seen) };
                    now.holds(&word) && self.heard.hear((word.package, word.entry), seen, self.present())
                }
                ConnectorWord::Written(name, word) => self.written.hear(&name, word, self.present()),
            };
            is_new || is_news
        })
    }

    /// How the part `entry` of `package` works as it is installed now; `None` for one that only has to be read.
    fn works(&self, key: &PackageKey, package: &RuntimePackage, entry: &RuntimeEntry) -> Option<Works> {
        let id = entry.id()?;
        let revision = match LedgerComponentKind::of_word(entry.entry.get("kind")?.as_str()?)? {
            // Whatever is said under that name is about the user's own, and this one is on once it has another.
            LedgerComponentKind::Mcp if self.gives_way(entry) => return Some(Works::Loading),
            LedgerComponentKind::Mcp if !self.keys_being_read(key, package, id).is_empty() => {
                return Some(Works::Loading);
            }
            LedgerComponentKind::Mcp => package.setup_of(entry),
            LedgerComponentKind::HostPlugin => entry.code()?,
            _ => return None,
        };
        Some(self.heard.works(&(key.clone(), id.to_owned()), &revision, self.present()))
    }

    /// The keys of the connector `id` of `package` that are being read. It is on once they are there, also where it can
    /// do without them: it would run without what the user entered.
    fn keys_being_read(&self, key: &PackageKey, package: &RuntimePackage, id: &str) -> Vec<String> {
        let held = self.committed.secrets.of(key);
        secrets_for(&package.secrets, id).filter(|id| held.is_being_read(id)).map(str::to_owned).collect()
    }

    /// How `package` stands.
    fn standing(&self, package: &LedgerPackage) -> Standing {
        let key = &package.key;
        let runtime = self.committed.runtime(key);
        let live = runtime.iter().flat_map(|runtime| runtime.entries.iter().map(move |entry| (*runtime, entry)));
        let parts = live.filter(|(_, entry)| entry.live()).map(|(runtime, entry)| self.works(key, runtime, entry));
        let unreadable_limits =
            runtime.is_some_and(|rt| inspect_stored_tool_filter(&rt.options) == StoredToolFilter::Damaged);
        let quarantine = effective_quarantine(
            self.supervisor.quarantine_state(key),
            (&key.id, &key.scope),
            self.store.quarantined_skills(),
            unreadable_limits,
            self.last_seen,
        );
        let (connected, connectors) =
            (self.committed.connections.of(key), runtime.map(|it| it.connectors_among(|_| true)));
        Standing {
            is_on: package.enabled,
            allowed: self.committed.allows(package, quarantine),
            waits: self.left_to_the_user(key).iter().map(|(_, needs)| ConnectorWait::from(needs)).min(),
            is_signed_in: connectors.iter().flatten().any(|one| is_signed_in(one, &connected, self.last_seen)),
            works: Works::of_package(self.loads.read(key, self.present()), parts),
        }
    }

    /// Has the engines that run load the user's own configuration, where it says something else by now. The connectors
    /// that are on in it are those of `written`. Where the name of one has yet to change hands, everybody here goes by all
    /// the others at once, and the engines hear of nothing before [that is done](Self::catch_up): they would do to the one
    /// what they are told of the other. Returns whether others are on than before.
    pub fn follow_configuration(&mut self, written: BTreeMap<String, Sha256Digest>, at: UtcTimestamp) -> bool {
        let (were_on, starts) = (self.turns_on(), self.starts());
        let are_others = self.now_written(written, &starts);
        self.leave_to_the_user(&were_on, &starts);
        self.make_room(at);
        if self.is_name_due() {
            return are_others;
        }
        // What was noted while one was due. What could not be published yet is loaded once it is.
        if self.store.owes() == Ok(false) {
            self.load_noted();
        }
        let Some(launcher) = self.services.launcher.clone() else { return are_others };
        let builtin = self.builtin().engine_config();
        let written = self.written.settled().cloned().unwrap_or_default();
        if self.configuration.handed(launcher.hand_over_configuration(builtin.clone(), &written)) {
            // It is no other code of a package, so the engine that runs can load it.
            self.configuration.asked(launcher.load_packages(builtin, false));
        }
        are_others
    }

    /// Whether a name in what the user wrote has yet to change hands. No engine is handed any of it before.
    pub const fn is_name_due(&self) -> bool {
        self.written.due().is_some()
    }

    /// The connectors that are on in what the user wrote, once each of their names is theirs. `None` before.
    pub fn settled_names(&self) -> Option<&BTreeMap<String, Sha256Digest>> {
        self.written.settled()
    }

    /// From when the user's own configuration counts as it is stored.
    const fn in_effect(&self) -> InEffect {
        if self.is_name_due() { InEffect::OnceIdle } else { self.configuration.in_effect() }
    }

    /// How far the engine that runs works by the user's own configuration as it is stored: nothing is to be said of that
    /// where it does.
    const fn reads_configuration(&self) -> Works {
        match self.in_effect() {
            InEffect::Now => Works::Unseen,
            InEffect::OnceIdle => Works::Loading,
            InEffect::NextMessage | InEffect::NextStart => Works::NotLoaded,
        }
    }

    /// Decides anew which packages may run, and hands that to everybody who goes by it: their credentials, the
    /// services that are reached without a question, and the connectors that are on now and were not before, or the
    /// other way round.
    fn note_turned(&mut self) {
        let may_run = self.committed.packages.iter().filter(|package| self.standing(package).may_run());
        self.usable = may_run.map(|package| package.key.clone()).collect();
        self.asks.follow(&self.committed.secrets);
        self.keep_credentials();
        if let Some(launcher) = &self.services.launcher {
            launcher.serve(self.services_on());
        }
        self.turns.now_on(self.turns_on());
        self.end_what_is_out_of_use();
    }

    /// The packages that may run, as the engine sees them.
    fn in_use(&self) -> impl Iterator<Item = &RuntimePackage> {
        let packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        packages.filter(|package| package.key().is_some_and(|key| self.usable.contains(&key)))
    }

    /// The connectors that may run, each with its package. One that waits for a key or a sign-in, or has yet to give up
    /// its name, holds up no other.
    fn connectors_on(&self) -> impl Iterator<Item = (&RuntimePackage, ConnectorDefinition)> {
        self.in_use().flat_map(move |package| {
            let unmet = package.key().map(|key| self.unmet(&key)).unwrap_or_default();
            let waits = move |connector: &ConnectorDefinition| {
                let gives_way = package.entry_of(connector).is_some_and(|entry| self.gives_way(entry));
                gives_way || unmet.iter().any(|(own, _)| own == connector)
            };
            let on = package.connectors().into_iter().filter(move |connector| !waits(connector));
            on.map(move |connector| (package, connector))
        })
    }

    /// The same as whoever runs them is told of them.
    fn turns_on(&self) -> Vec<ConnectorTurn> {
        self.connectors_on().filter_map(|(package, connector)| package.turned_on(&connector)).collect()
    }

    /// Whether `entry`, a connector, goes by a name the user has given to one of theirs since. It is out of use until
    /// it has another.
    fn gives_way(&self, entry: &RuntimeEntry) -> bool {
        entry.host_name.as_ref().is_some_and(|name| self.written.has_name(LedgerComponentKind::Mcp, name))
    }

    /// What is on now, to be asked for whether something that was begun before is about that still.
    fn now_in_use(&self) -> InUse {
        let packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        let packages = packages.filter_map(|package| Some((package.key()?, package)));
        let connectors = packages.flat_map(|(key, package)| {
            let (unmet, is_allowed) = (self.unmet(&key), self.usable.contains(&key));
            package.connectors().into_iter().filter_map(move |connector| {
                let waits = unmet.iter().any(|(own, _)| *own == connector);
                let (entry, login) = (package.entry_of(&connector)?, sign_in_of(&connector));
                Some(ConnectorInUse {
                    package: key.clone(),
                    entry: connector.entry_id,
                    name: entry.host_name.clone().filter(|_| !self.gives_way(entry)),
                    setup: package.setup_of(entry),
                    login,
                    is_allowed,
                    waits,
                })
            })
        });
        InUse { connectors: connectors.collect(), written: self.written.on().clone(), engine: self.present() }
    }

    /// Where the connectors that are switched on go. One that waits is among them: its service is asked for the
    /// sign-in.
    fn services_on(&self) -> Vec<ConnectorService> {
        let services = self.in_use().flat_map(|package| {
            let (is_bundled, mirrors) = (package.provider == "bundled", self.services.mirrors);
            let of = |entry: &RuntimeEntry| ConnectorService::all(&entry.entry, is_bundled, package.project(), mirrors);
            let on = package.connectors();
            on.iter().filter_map(|connector| package.entry_of(connector)).flat_map(of).collect::<Vec<_>>()
        });
        services.collect()
    }

    /// Lets the connectors of the projects in `folders`, which the user has open, reach their services. Returns
    /// whether those of another project no longer do.
    pub(super) fn show(&self, folders: BTreeSet<CanonicalDirectory>) -> bool {
        self.services.launcher.as_ref().is_some_and(|launcher| launcher.show(folders))
    }

    /// Ends what is open to the services of connectors that no longer reach them, without the ledger.
    pub(super) fn end_unreached(&self) -> impl FnOnce() + Send + use<> {
        let launcher = self.services.launcher.clone();
        move || launcher.iter().for_each(|launcher| launcher.end_unreached())
    }

    /// The connectors that turned. They are on their way once [`Self::told_turned`] says so; those that never went are
    /// for [`Self::tell_again`].
    pub fn turned(&self) -> &[ConnectorTurn] {
        self.turns.turned()
    }

    /// Has the engine told of the connectors that `turned`. Not from a frame.
    pub fn tell_turned(host: &Mutex<Self>, turned: &[ConnectorTurn]) {
        Self::tell(host, |launcher, on| launcher.follow(turned, on));
    }

    /// Has the connectors run in the `folders` the engine has just opened. Not from a frame.
    pub fn run_in(host: &Mutex<Self>, folders: &[CanonicalDirectory]) {
        Self::tell(host, |launcher, on| launcher.opened(folders, on));
    }

    /// Has the engine start `connector` in `folder` once more, where no other start took the place of `before` by now.
    /// Returns whether it could be asked. Not from a frame.
    pub fn start_again(
        host: &Mutex<Self>,
        connector: &str,
        folder: &CanonicalDirectory,
        before: Option<&StartId>,
    ) -> bool {
        let launcher = lock(host).services.launcher.clone();
        launcher.is_some_and(|launcher| {
            before.is_some_and(|before| !launcher.starts().is_last(before)) || launcher.start_again(connector, folder)
        })
    }

    /// Tells whoever runs the connectors, with those that are on by now, and keeps what comes back to be told again.
    /// Nobody waits for `host` meanwhile.
    fn tell(host: &Mutex<Self>, tell: impl FnOnce(&dyn ConnectorLauncher, &[ConnectorLaunch]) -> Vec<ConnectorTurn>) {
        let (launcher, on) = {
            let host = lock(host);
            (host.services.launcher.clone(), host.launches())
        };
        let left = launcher.map_or_else(Vec::new, |launcher| tell(launcher.as_ref(), &on));
        lock(host).tell_again(left);
    }

    /// The connectors that are on, with what each is started from.
    pub fn launches(&self) -> Vec<ConnectorLaunch> {
        self.connectors_on().map(|(package, connector)| self.launch_of(package, connector, None)).collect()
    }

    /// Whether a connector of an installed package runs in a container, whether that package is on or not.
    pub fn has_a_contained_connector(&self) -> bool {
        let packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        let mut connectors = packages.flat_map(RuntimePackage::connectors);
        connectors.any(|connector| matches!(connector.endpoint, ConnectorEndpoint::Container { .. }))
    }

    /// The programs of the user the installed `package` says it needs.
    pub fn programs_needed_by(&self, package: &RuntimePackage) -> Vec<String> {
        let read = |key| self.existing().ok()??.programs_needed_by(&key).ok();
        package.key().and_then(read).unwrap_or_default()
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
        let mirrors = self.services.mirrors;
        ConnectorLaunch { package: package.clone(), connector, credentials, directory, mirrors }
    }

    pub fn told_turned(&mut self) {
        self.turns.told();
    }

    /// Keeps `left`, which the engine did not follow everywhere, until [`Self::turned_again`].
    pub fn tell_again(&mut self, left: Vec<ConnectorTurn>) {
        self.turns.left(left);
    }

    /// Has the engine told once more of what is [left](Self::tell_again), unless it turned again meanwhile, and of what
    /// came up late. Returns whether there is anything to tell.
    pub fn turned_again(&mut self) -> bool {
        let late = self.runtime.iter().flat_map(|runtime| std::mem::take(&mut *lock(&runtime.late)));
        late.for_each(|was| self.turns.came_late(was));
        self.turns.again()
    }

    /// Whether what waits for the user in `folder` under the name of `turn` waits in that connector. Where
    /// nobody knows the folder, it does as long as no other one of that name is on.
    pub fn waits_in(&self, turn: &ConnectorTurn, folder: Option<&CanonicalDirectory>) -> bool {
        match (folder, &self.services.launcher) {
            (Some(folder), Some(launcher)) => launcher.runs(turn, folder),
            (Some(folder), None) => counts_in(turn.project.as_ref(), folder),
            (None, _) => !self.turns.is_on(&turn.name),
        }
    }

    /// Of the files the windows show `now`, those opened since the last look that a language service the user
    /// has switched on is for. Switching one on opens nothing: it waits for the next file.
    pub fn opened(&self, now: &[ShownFile]) -> Vec<ShownFile> {
        let packages = self.committed.snapshot.as_ref().map_or(&[][..], |snapshot| &snapshot.packages);
        let opened = now.iter().filter(|file| !self.shown.contains(file));
        opened
            .filter(|file| packages.iter().any(|package| package.speaks(&file.project, &file.path)))
            .cloned()
            .collect()
    }

    /// The windows were looked at, and whoever has to know was told.
    pub fn saw(&mut self, shown: Vec<ShownFile>) {
        self.shown = shown;
    }

    /// Hands out the credentials of the packages that may run, as they are now.
    fn keep_credentials(&self) {
        let live = self.in_use().filter(|package| package.entries.iter().any(RuntimeEntry::live));
        let held = live
            .filter_map(RuntimePackage::key)
            .flat_map(|key| self.committed.secrets.of(&key).open_credentials().cloned().collect::<Vec<_>>());
        // One file may serve two needs of its package; the table an engine gets names it once.
        let by_path: BTreeMap<String, PackageCredential> = held.map(|held| (held.path.clone(), held)).collect();
        self.credentials.keep(by_path.into_values().collect());
    }

    /// The credentials of the packages, for whoever starts engines. They stay the same ones when the
    /// ledger is opened again.
    pub fn package_credentials(&self) -> Arc<PackageCredentials> {
        Arc::clone(&self.credentials)
    }

    /// Applies what storage recovered according to the extensions domain's recovery rules.
    fn apply_recovered(&mut self, recovered: RecoveredLedger, now: UtcTimestamp, startup: bool) {
        let RecoveredLedger { read, quarantined, left_attempts } = recovered;
        let committed = match self.project_committed(read) {
            Ok(committed) => committed,
            Err(error) => {
                self.store.mark_unavailable(error);
                return;
            }
        };
        self.committed = committed;
        let begun = left_attempts.iter().map(HostCodeAttemptRecord::begun).collect();
        let disposition = plan_startup_recovery(startup, quarantined, begun);
        if disposition.publish_snapshot {
            self.opens_with_start = self.sealed(PackageSecrets::plan).is_some();
            self.supervisor = std::mem::take(&mut self.supervisor).with_quarantines(disposition.restore_quarantines);
            self.behind = self.publish(now).err();
        }
        self.note_turned();
        // What is on from the start is no change.
        self.turns.told();
        if !disposition.tell_left_under_way.is_empty() {
            settle_left_over_attempts(&mut self.supervisor, disposition.tell_left_under_way, now);
            self.record(now);
        }
    }

    pub const fn recovery(&self) -> LedgerRecovery {
        self.store.recovery()
    }

    /// How many package manifests were read from the ledger so far.
    pub const fn manifest_scans(&self) -> u64 {
        self.store.manifest_scans()
    }

    /// Whether what is installed is not known: the ledger could not be opened, or a clear closed it.
    pub(super) const fn is_unreadable(&self) -> bool {
        self.store.is_unreadable()
    }

    /// The open ledger, or `None` when this data root has none yet.
    fn existing(&self) -> Result<Option<&PackagesDb>, CustomizationError> {
        self.store.existing().map_err(CustomizationError::LedgerUnavailable)
    }

    /// The ledger a change writes to, created (and recovered) on the first change.
    fn db(&mut self, at: UtcTimestamp) -> Result<&PackagesDb, CustomizationError> {
        if let Some(recovered) =
            self.store.ensure_open(at, TRUST_PROMPT_VERSION).map_err(CustomizationError::LedgerUnavailable)?
        {
            self.apply_recovered(recovered, at, false);
        }
        self.existing()?.ok_or(CustomizationError::SnapshotUnpublished)
    }

    pub fn is_tombstoned(&self, id: &PackageId) -> Result<bool, CustomizationError> {
        Ok(self.store.is_tombstoned(id)?)
    }

    /// Writes a consistent copy of the open ledger into the backups folder of its data root and says
    /// where it is, or `None` when this data root has no ledger yet.
    pub fn back_up(&self, at: UtcTimestamp) -> Result<Option<PathBuf>, CustomizationError> {
        Ok(self.store.back_up(at)?)
    }

    /// [`Self::view`] with its place among all of them: looks reach the pages over lanes and may arrive in
    /// another order than they were taken in.
    pub(super) fn look(&mut self) -> ExtensionsLook {
        self.looks += 1;
        let is_sealed = self.sealed(PackageSecrets::plan).is_some();
        ExtensionsLook { number: self.looks, view: self.view(), is_sealed, being_read: self.being_read() }
    }

    /// A copy of the committed packages and their states for reading.
    pub fn view(&self) -> ExtensionsView {
        let packages = self.committed.packages.iter().map(|package| {
            let runtime = self.committed.runtime(&package.key);
            let standing = self.standing(package);
            let is_on = |entry: &str| {
                let mut entries = runtime.into_iter().flat_map(|runtime| &runtime.entries);
                standing.is_on && entries.any(|own| own.live() && own.id() == Some(entry))
            };
            PackageView {
                standing,
                connectors: self.held_connectors(&package.key, standing),
                cloud: runtime.map(RuntimePackage::in_cloud).unwrap_or_default(),
                awaits_code_consent: self.awaits_code_consent(package),
                options: runtime
                    .map(|runtime| options_of(runtime, package.is_on(), self.committed.secrets.of(&package.key)))
                    .unwrap_or_default(),
                update: self.shelf.update_of(&package.key.id, &package.facts.version),
                is_withdrawn: package.is_from_catalog && self.shelf.is_withdrawn(&package.key.id),
                services: self.languages.of((&package.key.id, &package.manifest_digest), is_on, self.present()),
                package: package.clone(),
            }
        });
        let consents = self.installs.asked_in_windows().map(|(window, waiting)| {
            let ToInstall { definition, fields, notices, .. } = waiting.package.clone();
            let key = PackageKey { id: definition.id.clone(), scope: waiting.scope.install_scope() };
            (window, ConsentView { key, definition, fields, notices })
        });
        let starts = self.starts();
        let requested = self.installs.asked_in_chats().map(|(request, subject, package)| RequestedView {
            request: request.to_owned(),
            definition: Arc::clone(&package.definition),
            notices: package.notices.clone(),
            directory: subject.project.clone(),
        });
        ExtensionsView {
            packages: packages.collect(),
            catalog: self.offered(),
            shelf: self
                .shelf
                .has_catalog()
                .then(|| self.shelf.packages().iter().map(|offer| offer.definition.id.clone()).collect()),
            consents: consents.collect(),
            requested: requested.collect(),
            in_chats: self.chat_installs.in_chats(|account| self.installs.is_here(account)),
            skills: self.skills.asked(),
            configuration: self.in_effect(),
            written: self.written.states(self.present(), self.reads_configuration(), &starts, &self.accounts),
            starts: starts.news(),
            turned: self.turns.turned().to_vec(),
            builtin: self.builtin().clone(),
            is_not_loaded: self.loads.is_behind(),
            is_unreadable: self.is_unreadable(),
            is_unsure: self.committed.builtin.is_unread()
                || self.not_preinstalled.is_unread()
                || self.committed.secrets.has_closed(),
            key_store_unavailable: self.committed.secrets.has_waiting(),
            has_document_runtime: self.services.has_document_runtime,
            engine: self.present(),
            install_ended_by_account_change: self.installs.has_ended_notice(),
        }
    }

    /// Writes the runtime snapshot the ledger derived from the rows last read, with whatever is owed.
    fn publish(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        let snapshot = self.committed.snapshot.clone().ok_or(CustomizationError::SnapshotUnpublished)?;
        let outcome = self.store.publish(&snapshot, at)?;
        self.committed.snapshot = Some(outcome.snapshot);
        Ok(())
    }

    /// Says to the engine that starts that nothing is installed, where there is no ledger: nothing was published
    /// then, and without any snapshot it runs none of the connectors of the user's own configuration either.
    pub fn tell_nothing_installed(&self) {
        self.store.tell_nothing_installed();
    }

    /// Has the engines go by what is committed, where they do not yet: after a change, and before anybody is told that
    /// something is there which an earlier one could not publish.
    fn settle(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        if self.store.owes()? { self.go_by_committed(at) } else { Ok(()) }
    }

    fn go_by_committed(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.reload()?;
        self.publish(at)?;
        self.note_turned();
        self.load_noted();
        Ok(())
    }

    /// Reads once more what could not be read of an open ledger and of what this app comes with.
    pub(super) fn read_again(&mut self, at: UtcTimestamp) {
        self.observe(at);
        if self.committed.builtin.is_unread() {
            self.go_by_committed(at).ok();
        }
        if self.not_preinstalled.is_unread() {
            self.install_preinstalled(at);
        }
    }

    /// Installs (or updates) one package in a single transaction. The package is admitted first:
    /// its definition must pass `PluginPackageV2` admission and the row is derived from it, so a
    /// refused package never reaches, or creates, the ledger.
    pub fn install(&mut self, install: &PackageInstall, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.install_with(install, &[], None, at)
    }

    /// [`Self::install`] of a package with its files and optional sealed config in one atomic ledger
    /// transaction: until it commits no row names them, and the next recovery removes what a crash
    /// left behind.
    fn install_with(
        &mut self,
        install: &PackageInstall,
        trees: &[PackageTree<'_>],
        config: Option<&SealedConfig>,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        let mut record = admit(install).map_err(CustomizationError::Refused)?;
        self.save_loads(at);
        let key = PackageKey { id: record.package_id.clone(), scope: record.scope.install_scope() };
        if let Some(previous) = self.committed.packages.iter().find(|row| row.key == key) {
            // An update keeps the components the user switched; host code follows its consent.
            for component in record.components.iter_mut().filter(|own| own.kind != LedgerComponentKind::HostPlugin) {
                if let Some(held) = previous.components.iter().find(|held| held.entry_id == component.entry_id) {
                    component.enabled = held.enabled;
                }
            }
        }
        self.db(at)?.commit_package_files(&record, trees, config, make_executable, at).map_err(
            |error| match error {
                PackageCommitError::FilesUnwritten(failure) => CustomizationError::FilesUnwritten(failure),
                PackageCommitError::SkillsUnreadable(_) => CustomizationError::SnapshotUnpublished,
                PackageCommitError::Ledger(error) => CustomizationError::Ledger(error),
            },
        )?;
        // The new rows carry no trip: the replaced version's quarantine no longer applies.
        self.supervisor.package_upgraded(&key);
        self.settle(at)?;
        config.iter().for_each(|config| self.open_given(&key, &config.secrets));
        Ok(())
    }

    /// Switches a package on or off. The extensions domain decides the command against the
    /// ledger's own rows and commits it through the ledger.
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
        self.save_loads(at);
        let mut rows = self.committed.packages.iter();
        if enabled && rows.any(|row| row.key == *key && self.awaits_code_consent(row)) {
            return Err(CustomizationError::CodeNotAllowed);
        }
        let mut packages = self.db(at)?.extension_snapshot()?;
        let db = self.existing()?.ok_or(CustomizationError::SnapshotUnpublished)?;
        apply_command(&mut packages, command, &self.shelf, db)?;
        self.settle(at)
    }

    /// Reads what the user `typed` for the settings of a package, by the key of each: all of it or, when
    /// one does not fit, none. It is [sealed](TypedOptions::seal) without this host before it is
    /// [saved](Self::save_options).
    pub fn read_options(
        &mut self,
        key: &PackageKey,
        typed: &BTreeMap<String, Redacted<String>>,
        at: UtcTimestamp,
    ) -> Result<TypedOptions<SecretSealPlan>, CustomizationError> {
        self.observe(at);
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let offered = settings(package.option_defs.as_ref(), &package.secrets);
        let entered = read_entered(&offered, typed).map_err(CustomizationError::Setting)?;
        let (options, secrets) = entered.saved_over(&package.options);
        let keys = self.keys_of(key.clone(), KeysFor::Settings(typed.keys().cloned().collect()), secrets)?;
        Ok(TypedOptions { options, keys })
    }

    /// Saves what was `typed` for a package, as long as what it was typed for is [there as it was](Self::given). A
    /// connector of the package starts again with it.
    pub fn save_options(
        &mut self,
        typed: TypedOptions<SealedSecrets>,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        let TypedOptions { options, keys } = typed;
        let key = keys.package().clone();
        let secrets = self.given(keys)?;
        self.save_config(&key, &SealedConfig { options, secrets }, at)
    }

    fn save_config(
        &mut self,
        key: &PackageKey,
        config: &SealedConfig,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.save_loads(at);
        self.db(at)?.save_sealed_config(key, config, at)?;
        self.settle(at)?;
        self.open_given(key, &config.secrets);
        Ok(())
    }

    /// Ends every sign-in with a connector that is not recorded yet. Returns the number of this turn of them.
    pub(super) fn end_sign_in(&mut self) -> u64 {
        self.accounts.end_all(self.services.authorizer.as_ref())
    }

    /// Takes back every credential the packages were given and every sign-in of their connectors the ledger
    /// knows of. A sign-in that still waits for the user ends as cancelled.
    pub(super) fn forget_credentials(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        self.end_sign_in();
        // Whatever was observed of a connector was observed with them.
        self.forget_connectors(|_, _| true);
        let Some(db) = self.existing()? else { return Ok(()) };
        db.forget_credentials_tx(at)?;
        self.settle(at)
    }

    /// Uninstalls a package; a preinstalled one leaves a tombstone so it is never reinstalled
    /// behind the user's back.
    pub fn uninstall(&mut self, key: &PackageKey, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_loads(at);
        self.db(at)?.uninstall_package_tx(key, at)?;
        // Of what they agreed to before, nothing may bring it back.
        self.removals.record_removal(key.clone());
        self.supervisor.package_removed(key);
        self.settle(at)
    }

    /// Every engine that runs works by the packages as they were with `change`. Returns whether one waited for
    /// that.
    pub fn engine_loaded(&mut self, change: u64) -> bool {
        self.configuration.loaded(change) | self.loads.loaded(change)
    }

    /// An engine that runs could not load the packages as they were with `change`. Returns whether that is news.
    pub fn engine_failed(&mut self, change: u64) -> bool {
        self.configuration.not_loaded(change) | self.loads.could_not(change)
    }

    /// The engine of `generation` goes by the published `list`. Returns whether that is news.
    pub fn list_read(&mut self, generation: EngineGeneration, list: Option<u64>) -> bool {
        self.loads.list_read(generation, list)
    }

    /// The engine of `generation` says how a language service does. Returns whether that is news.
    pub fn language_service(&mut self, generation: EngineGeneration, report: LanguageReport) -> bool {
        let is_news = self.languages.take(generation, report);
        let packages = &self.committed.packages;
        self.languages
            .keep(|id, digest| packages.iter().any(|own| (&own.key.id, &own.manifest_digest) == (id, digest)));
        is_news
    }

    /// What the user changed about the abilities the engine brings itself.
    pub fn builtin(&self) -> &BuiltinPolicy {
        self.committed.builtin.get()
    }

    /// Changes them once more, for the next message of every chat.
    pub fn edit_builtin(&mut self, edit: &BuiltinEdit, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let policy = self.committed.builtin.after(edit).map_err(|Unread| PackagesDbError::Integrity)?;
        let Some(policy) = policy else { return Ok(()) };
        let document = serde_json::to_string(&policy).map_err(|_| PackagesDbError::Integrity)?;
        self.db(at)?.save_builtin_policy_tx(&document, at)?;
        self.committed.builtin = policy.into();
        self.loads.note();
        self.load_noted();
        Ok(())
    }

    // ── services and the catalog ─────────────────────────────────────────────────────────────

    /// Connects what the Customization Center needs from outside; `runtime` runs the connectors of
    /// this computer when there is a launcher for them.
    pub fn connect(&mut self, services: CustomizationServices, runtime: Option<ConnectorRuntime>) {
        let shelf = services.catalog.as_ref().map(|source| CatalogShelf::new(source.roots.clone()));
        self.shelf = shelf.unwrap_or_default();
        // Weakly: the answers for the engines keep this store, and what runs the connectors keeps the engines.
        let launcher = services.launcher.as_ref().map(Arc::downgrade);
        let engines = move || launcher.as_ref()?.upgrade().map(|launcher| launcher.engines());
        self.store.go_by(move || engines().unwrap_or_default());
        self.services = services;
        let (written, starts) = (self.written.on().clone(), self.starts());
        self.now_written(written, &starts);
        self.runtime = runtime;
        self.note_turned();
    }

    /// Offers what was published before, until a refresh has what is published now: what the app came with, and
    /// in its place what was kept of the last refresh unless that is older. Asks nothing of the network.
    pub(super) fn take_up_kept_catalog(&mut self) {
        let Some(source) = self.services.catalog.clone().filter(|_| !self.shelf.has_catalog()) else { return };
        let read = |path: &PathBuf| match read_raw(path) {
            Ok(RawReadOutcome::Bytes(file)) => kept_catalog::read(&file),
            Ok(RawReadOutcome::Missing) | Err(_) => None,
        };
        let kept = self.roots.as_ref().and_then(|roots| read(&roots.catalog));
        let seen = |document: &str| self.store.mark_of(document);
        for kept in source.shipped.and_then(kept_catalog::read).into_iter().chain(kept) {
            self.shelf.take_up(&kept, seen, self.last_seen, source.verifier.as_ref());
        }
    }

    /// Takes over what `previous` was connected to. Its connector instances worked for the ledger
    /// that closes with it, so they end.
    pub(super) fn take_over(&mut self, previous: &mut Self) {
        self.looks = previous.looks;
        self.services = previous.services.clone();
        self.shelf = std::mem::take(&mut previous.shelf);
        self.installs.follow(&mut previous.installs);
        self.accounts = std::mem::take(&mut previous.accounts);
        self.written = std::mem::take(&mut previous.written);
        self.runtime = previous.runtime.take();
        self.runtime.iter().for_each(|runtime| runtime.retire(|_| true));
        // Whoever was told of a skill counts on what changes about it after that.
        self.skills = std::mem::take(&mut previous.skills);
        self.credentials = Arc::clone(&previous.credentials);
        self.asks = Arc::clone(&previous.asks);
        // An engine that began while nothing could be read has nothing of what can be read now, and hears of it as of
        // any change. A start is none: no engine is there before it has read the ledger.
        if previous.is_unreadable() {
            self.turns = std::mem::take(&mut previous.turns);
            self.note_change(&previous.committed);
            self.opens_with_start = false;
        }
        self.note_turned();
        // What could not be published yet is loaded once it is.
        if self.store.owes() == Ok(false) {
            self.load_noted();
        }
        // The user may have written something while nobody knew what is installed.
        self.make_room(self.last_seen);
    }

    /// Drops the questions about skills with everything else the application kept: whatever is seen of one now is new.
    pub(super) fn forget_skills(&mut self) {
        self.skills = SkillConsents::default();
    }

    /// What extensions from outside the catalogue are read by.
    pub(super) fn sources(&self) -> SystemSources {
        let CustomizationServices { http, terms, .. } = &self.services;
        let kept = self.searches.kept.clone();
        SystemSources::new(Arc::clone(http), |content| parse_jsonc(content).ok(), terms.clone(), kept)
    }

    /// What a refresh asks the published catalog for.
    pub fn catalog_fetch(&self) -> Result<CatalogFetch, CustomizationError> {
        match (&self.services.catalog, self.shelf.trust()) {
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
        let (Some(source), Some(mut trust)) = (self.services.catalog.clone(), self.shelf.trust().cloned()) else {
            return Err(CustomizationError::NotConnected("plugin catalog"));
        };
        let marks = LedgerMarks::new(self.db(at)?, at);
        let set = trust.advance(candidate, clock, source.verifier.as_ref(), &marks);
        let refused = marks.refused();
        let anchor = trust.anchor().cloned();
        self.shelf.follow(trust, at, source.verifier.as_ref());
        let set = set.map_err(|error| refused.map_or(CustomizationError::CatalogUntrusted(error), Into::into))?;
        self.shelf.fill(set).map_err(CustomizationError::CatalogUnreadable)?;
        // Without the copy the next start offers what the app came with until it refreshed.
        if let (Some(roots), Some(file)) = (&self.roots, kept_catalog::write(candidate, anchor.as_ref())) {
            write_durable(&roots.catalog, &file, Confidentiality::Ordinary, &PlatformWriteHardening).ok();
        }
        Ok(())
    }

    /// The catalog without what is withdrawn and what is installed as it stands. A package whose code
    /// waits for the user's consent stays: installing it is how the user is asked.
    fn offered(&self) -> Vec<Arc<CatalogPackage>> {
        let stays = |offer: &&Arc<CatalogPackage>| {
            let decision = self.decide(&offer.definition, None, InstallConsent::Package, false);
            !matches!(decision, InstallDecision::Withdrawn | InstallDecision::IsThere | InstallDecision::Unpublished)
        };
        self.shelf.packages().iter().filter(stays).cloned().collect()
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
            withdrawn: self.shelf.is_denied(definition),
            removed_since,
            held: held.map(|row| HeldPackage {
                digest: row.manifest_digest,
                consent: self.committed.consent_of(row),
                is_published: self.is_published(&row.key),
            }),
        })
    }

    /// Decides it as it goes on, once whatever is owed was tried again. What cannot be published of another package
    /// says nothing about this one.
    fn decide_now(
        &mut self,
        definition: &PackageDefinition,
        project: Option<&CanonicalDirectory>,
        consent: InstallConsent,
        removed_since: bool,
    ) -> Result<InstallDecision, CustomizationError> {
        let settled = self.settle(self.last_seen);
        match self.decide(definition, project, consent, removed_since) {
            InstallDecision::Withdrawn => Err(CustomizationError::Withdrawn),
            InstallDecision::AsksUser => Err(CustomizationError::ConsentChanged),
            InstallDecision::Unpublished => settled.and(Err(CustomizationError::SnapshotUnpublished)),
            decision => Ok(decision),
        }
    }

    // ── installing ───────────────────────────────────────────────────────────────────────────

    /// The active account changed to `epoch` (from `previous` to `current`). Waiting install cards
    /// and in-flight installs of earlier accounts end immediately so no other account takes them over
    /// or shares their result, and the departed account is remembered to be told once when it returns.
    pub fn account_changed(
        &mut self,
        epoch: AccountEpoch,
        previous: Option<codepuppy_contracts::entities::AccountId>,
        current: Option<codepuppy_contracts::entities::AccountId>,
    ) {
        self.installs.account_changed(epoch, previous, current);
        let installs = &self.installs;
        self.agreed.retain(|fetch| fetch.order.account.is_none_or(|account| installs.is_here(account)));
    }

    /// Consumes the ended-by-account-change notice for the active account so the page shows it once.
    pub fn take_ended_notice(&mut self) -> bool {
        self.installs.take_ended_notice()
    }

    /// How many hold the only install that has not ended, its own side among them.
    #[cfg(test)]
    pub(super) fn who_hold_the_install(&self) -> usize {
        let mut running = self.installs.running();
        let (install, other) = (running.next(), running.next());
        assert!(other.is_none(), "two installs are on their way");
        install.map_or(0, |(.., install)| Arc::strong_count(install))
    }

    /// Starts the install of a catalog package for `window`. One that runs its own code waits for the
    /// user's agreement to exactly this definition (ADR-040#host-code). `open` are the windows there
    /// are; what a closed one was asked is dropped.
    pub fn request_install(
        &mut self,
        by: (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        id: &PackageId,
        scope: LedgerScope,
    ) -> Result<InstallStep, CustomizationError> {
        let offer = self.shelf.offer(id.as_str()).ok_or(CustomizationError::NotOffered)?;
        offer.package.definition.check_names().map_err(CustomizationError::Refused)?;
        self.request(by, open, PendingConsent { package: offer.into(), scope }, false)
    }

    /// Asks a window to agree to a plugin converted from another ecosystem. Nothing of it is written
    /// before (ADR-023#import).
    pub fn request_import(
        &mut self,
        by: (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        plugin: ConvertedPlugin,
        fields: Vec<FieldMatch>,
        scope: LedgerScope,
    ) -> Result<InstallStep, CustomizationError> {
        let package = ToInstall::imported(plugin, fields).map_err(CustomizationError::Import)?;
        self.request(by, open, PendingConsent { package, scope }, true)
    }

    /// Starts the install of an extension a window got from a source as [`Self::request_install`] starts one, beside what
    /// is here already ([`Here::place`]).
    pub fn request_found(
        &mut self,
        by: (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        made: ConvertedLocal,
        scope: LedgerScope,
    ) -> Result<InstallStep, CustomizationError> {
        let package = self.here(scope.project_path()).place(made, &Map::new())?;
        self.request(by, open, PendingConsent { package, scope }, false)
    }

    /// Goes on with `install`, once the user of `window` agreed where that `needs_consent` or runs its own code.
    fn request(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        install: PendingConsent,
        needs_consent: bool,
    ) -> Result<InstallStep, CustomizationError> {
        if !self.installs.is_here(account) {
            return Err(CustomizationError::ConsentChanged);
        }
        let (definition, project) = (&install.package.definition, install.scope.project_path());
        let subject = InstallSubject::of(definition, project);
        if let Some(install) = self.installs.on_its_way(&subject, account) {
            return Ok(InstallStep::OnItsWay(install));
        }
        let consent = InstallConsent::Package;
        if needs_consent || self.decide(definition, project, consent, false) == InstallDecision::AsksUser {
            self.installs.ask((window, account), open, subject, install);
            return Ok(InstallStep::AwaitsConsent);
        }
        let answer = self.installs.take_question(&subject, account);
        self.go_on(install, answer, consent, account)
    }

    /// Goes on with an install the user of `account` agreed to as `consent` says, unless there is nothing to install.
    fn go_on(
        &mut self,
        agreed: PendingConsent,
        answer: InstallAnswer,
        consent: InstallConsent,
        account: AccountEpoch,
    ) -> Result<InstallStep, CustomizationError> {
        let PendingConsent { package: ToInstall { definition, source, .. }, scope } = agreed;
        let key = PackageKey { id: definition.id.clone(), scope: scope.install_scope() };
        let decision = self.decide_now(&definition, scope.project_path(), consent, false)?;
        let keys = source.keys();
        // The keys an import comes with may be others by now: they have yet to be sealed, like those of a new one.
        if decision == InstallDecision::IsThere && keys.is_empty() {
            answer.installed();
            return Ok(InstallStep::IsThere);
        }
        // The ledger is there before any file is: its next recovery clears what an end in between leaves.
        self.db(self.last_seen)?;
        let keys = match keys.keys().cloned().collect::<BTreeSet<_>>() {
            ids if ids.is_empty() => None,
            ids => Some(self.keys_of(key.clone(), KeysFor::Package(ids), keys)?),
        };
        let roots = self.roots.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let removals = self.removals.stamp(&key);
        self.installs.begin(InstallSubject::of(&definition, scope.project_path()), account, &answer);
        Ok(InstallStep::Fetch(Box::new(PackageFetch {
            services: self.services.clone(),
            definition,
            source,
            keys,
            packages: roots.packages.clone(),
            runtime: roots.runtime.clone(),
            order: InstallOrder { scope, consent, removals, account: Some(account), answer },
        })))
    }

    /// The user confirmed what the engine asked for under `request`: for all projects or for the one that
    /// is open as `scope`. That covers the very definition they were shown, with the code it runs, only
    /// while the same account is active.
    pub fn confirm_request(
        &mut self,
        request: &str,
        scope: LedgerScope,
        account: AccountEpoch,
    ) -> Result<InstallStep, CustomizationError> {
        let (package, answer) = self.installs.confirm(request, account).ok_or(CustomizationError::RequestGone)?;
        self.go_on(PendingConsent { package, scope }, answer, InstallConsent::Definition, account)
    }

    /// Nothing comes of what the engine asked for under `request`: the user declined it, or nobody can
    /// be asked any more.
    pub fn decline_request(&mut self, request: &str) {
        self.installs.decline(request);
    }

    /// The user of `window` agreed to the definition `digest` names. Anything else that waits there
    /// by now, or belonged to an earlier account, is not what they agreed to.
    pub fn allow_consent(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        digest: &Sha256Digest,
    ) -> Result<InstallStep, CustomizationError> {
        let agreed = self.installs.agree((window, account), digest);
        let (agreed, answer) = agreed.ok_or(CustomizationError::ConsentChanged)?;
        self.go_on(agreed, answer, InstallConsent::Definition, account)
    }

    /// The user of `window` does not agree to what it was asked, or closed it.
    pub fn dismiss_consent(&mut self, window: WindowId) {
        self.installs.dismiss(window);
    }

    /// Looks what the packages keep on this computer, and has what none needs any more removed where `step` says so.
    pub(super) fn review_content(&self, step: StorageStep) -> StorageFound {
        self.store.review_content(step)
    }

    /// Installs a package whose files are here, unless what the user agreed to is withdrawn, removed or
    /// there by now: its definition is admitted, and the rows land in one ledger transaction. Whoever waits
    /// for this very install hears of it once that is committed and published. Returns whether the package is
    /// installed now: not where the user removed it, or somebody else signed in, while its files were on their way.
    pub fn install_files(&mut self, mut package: PackageFiles, at: UtcTimestamp) -> Result<bool, CustomizationError> {
        self.observe(at);
        // One of the catalog that nobody pressed for waits for any engine that began while its files were on their way.
        let is_unasked = package.fetched.set.is_some() && package.order.account.is_none();
        let launcher = self.services.launcher.clone().filter(|_| is_unasked);
        let mut installed = Ok(false);
        let mut commits = || installed = self.commit_files(&mut package, at);
        let is_there = match launcher {
            Some(launcher) => !launcher.between_engines(&mut commits),
            None => {
                commits();
                false
            }
        };
        self.shelf.own_may_come(is_there);
        let answer = package.order.answer;
        if installed == Ok(true) {
            answer.installed();
            return installed;
        }
        // What was unpacked is no package's. Not to have cleared it now is made up for by the next change.
        self.store.sweep_uncommitted(at);
        if let Err(error) = &installed {
            answer.failed(error.clone());
        }
        installed
    }

    /// The installed packages by what their parts are called.
    fn named(&self) -> Vec<Named<'_>> {
        let named = self.committed.packages.iter().map(|row| {
            let own = |id: &str| row.facts.components.iter().find(|part| part.id == id).map(|part| part.name.as_str());
            let parts = row.components.iter().map(|part| Part {
                id: &part.entry_id,
                kind: part.kind,
                name: own(&part.entry_id).filter(|name| !name.is_empty()).unwrap_or(&part.name),
                held: Some(&part.name),
            });
            Named { key: &row.key, is_listed: row.is_from_catalog, parts: parts.collect() }
        });
        named.collect()
    }

    /// Has the names of what the user wrote be theirs from now on, before anybody else goes by another
    /// ([`codepuppy_extensions::giving_way`]). Of the `starts` so far those under one of them are of the package's that
    /// `were_on` under it.
    fn leave_to_the_user(&mut self, were_on: &[ConnectorTurn], starts: &Starts) {
        let is_theirs = |turn: &&ConnectorTurn| self.written.has_name(LedgerComponentKind::Mcp, &turn.name);
        for turn in were_on.iter().filter(is_theirs).collect::<Vec<_>>() {
            let is_its = |start: &&Start| {
                CanonicalDirectory::new(&start.of.folder).is_ok_and(|folder| self.waits_in(turn, Some(&folder)))
            };
            let its: Vec<_> = starts.of(&turn.name).filter(is_its).map(|start| start.of.attempt.clone()).collect();
            self.written.outdate(&turn.name, its);
        }
        self.note_turned();
    }

    /// The connectors that are on in the user's own configuration are those of `written`. Whoever tells the engines of
    /// connectors goes by that from now on, and says whose name has yet to change hands. Returns whether others are on
    /// than before.
    fn now_written(&mut self, written: BTreeMap<String, Sha256Digest>, starts: &Starts) -> bool {
        let theirs = match &self.services.launcher {
            Some(launcher) => launcher.leave_to_the_user(written.clone()),
            None => written.clone(),
        };
        self.written.now_written(written, theirs, starts)
    }

    /// Has every part of a package that goes by a name of theirs go by another, for everybody who knows it by that.
    /// What is not done after this is [tried again](Self::catch_up).
    fn make_room(&mut self, at: UtcTimestamp) {
        self.behind = self.try_make_room(at).err();
    }

    fn try_make_room(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        if self.behind.is_some() {
            // It may be in the ledger already, and nobody has read or published it since.
            self.settle(at)?;
        }
        let theirs: Vec<_> = self.written.names().collect();
        let renamed = give_way(&self.named(), &theirs);
        if renamed.is_empty() {
            return Ok(());
        }
        self.save_loads(at);
        self.db(at)?.rename_components_tx(&renamed, at)?;
        self.settle(at)
    }

    /// What the parts of `definition` go by as it is installed as `key` beside the `others`, now that the user has the names
    /// of what they wrote. One that is installed keeps its name for as long as it can.
    fn names_in(
        &self,
        (key, definition): (&PackageKey, &PackageDefinition),
        is_listed: bool,
        others: &[Named<'_>],
    ) -> Vec<String> {
        let previous = self.committed.packages.iter().find(|row| row.key == *key);
        let held = |id: &str| previous?.components.iter().find(|part| part.entry_id == id).map(|part| &*part.name);
        let parts = definition.entries.iter().map(|part| Part {
            id: &part.id,
            kind: part.kind,
            name: &part.name,
            held: held(&part.id),
        });
        let theirs: Vec<_> = self.written.names().collect();
        names_beside(&Named { key, is_listed, parts: parts.collect() }, others, &theirs)
    }

    /// Whether something is left to do that nobody pressed for, so that nobody does it again either: a name has yet to
    /// change hands, or somebody [to give way](Self::make_room), for which it takes a ledger that can be read.
    pub(super) const fn is_behind(&self) -> bool {
        self.written.due().is_some() || self.behind.is_some() && !self.is_unreadable()
    }

    /// Goes on with that. Returns whether it is done now, or others of the user's own connectors are on.
    pub(super) fn catch_up(&mut self, at: UtcTimestamp) -> bool {
        if !self.is_behind() {
            return false;
        }
        let are_others = match self.written.due().cloned() {
            Some(written) => self.follow_configuration(written, at),
            None => {
                self.make_room(at);
                false
            }
        };
        are_others || !self.is_behind()
    }

    /// Returns whether the package is installed now.
    fn commit_files(&mut self, package: &mut PackageFiles, at: UtcTimestamp) -> Result<bool, CustomizationError> {
        let keys = package.keys.take();
        let PackageFiles { definition, fetched: Fetched { set, code, .. }, order, .. } = &*package;
        let InstallOrder { scope, consent, removals, account, .. } = order;
        if account.is_some_and(|owner| !self.installs.is_here(owner)) {
            return Ok(false);
        }
        let key = PackageKey { id: definition.id.clone(), scope: scope.install_scope() };
        let is_taken_back = |set: &Arc<CoherentCatalogSet>| {
            let source = self.services.catalog.as_ref();
            source.is_some_and(|source| self.shelf.is_taken_back(definition, set, at, source.verifier.as_ref()))
        };
        if set.as_ref().is_some_and(is_taken_back) {
            return Err(CustomizationError::Withdrawn);
        }
        let removed_since = self.removals.removed_since(&key, *removals);
        // A deny-list may have arrived while the files were on their way.
        let decision = self.decide_now(definition, scope.project_path(), *consent, removed_since)?;
        if decision == InstallDecision::Removed {
            return Ok(false);
        }
        let config = keys.map(|keys| self.given(keys)).transpose()?;
        let config = config.map(|secrets| SealedConfig { options: BTreeMap::new(), secrets });
        if decision == InstallDecision::IsThere {
            // A key that is another one by now changes nothing else about it.
            config.map_or(Ok(()), |config| self.save_config(&key, &config, at))?;
            return Ok(true);
        }
        let previous = self.committed.packages.iter().find(|row| row.key == key);
        // The packages of the app itself are of the catalogue and come without a publication.
        let is_listed = set.is_some() || account.is_none();
        let names = self.names_in((&key, definition), is_listed, &self.named());
        let (runtime, source_key) = code.as_ref().map(|code| (&code.runtime, code.source.clone())).unzip();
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
                && is_own(&definition.id)
                && !self.is_tombstoned(&definition.id)?,
            components: ComponentRecord::all_of(definition, names, runtime),
            grants: grants.collect(),
            source_key,
            scope: scope.clone(),
        };
        let roots = self.roots.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let trees = package.trees(&roots.packages, &roots.runtime);
        self.install_with(&install, &trees, config.as_ref(), at)?;
        Ok(true)
    }

    /// Committed foreign entries and removal generations snapshotted under one host lock for a scan.
    pub(super) fn foreign_scan_state(&self, open_project: Option<&ProjectId>) -> (Vec<ExistingEntry>, RemovalTracker) {
        (self.existing_foreign_entries(open_project), self.removals.clone())
    }

    /// Committed entries active in the global scope and `open_project`, projected by
    /// `codepuppy_extensions::foreign_import::project_existing_entries`.
    pub fn existing_foreign_entries(&self, open_project: Option<&ProjectId>) -> Vec<ExistingEntry> {
        let rows: Vec<_> = self.committed.packages.iter().filter(|row| row.key.counts_with(open_project)).collect();
        let comps: Vec<Vec<(LedgerEntryKind, String)>> =
            rows.iter().map(|row| row.components.iter().map(|c| (c.kind, c.name.clone())).collect()).collect();
        let need_ids: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| {
                self.committed
                    .runtime(&row.key)
                    .map(|rt| rt.secrets.iter().filter_map(|s| s.get("id").and_then(Value::as_str)).collect())
                    .unwrap_or_default()
            })
            .collect();
        let empty_refs = BTreeMap::new();
        let projected: Vec<CommittedForeignPackage<'_>> = rows
            .iter()
            .enumerate()
            .map(|(idx, row)| {
                let runtime = self.committed.runtime(&row.key);
                CommittedForeignPackage {
                    key: &row.key,
                    name: runtime.map_or("", |rt| &rt.name),
                    manifest_digest: row.manifest_digest,
                    components: &comps[idx],
                    declared_need_ids: &need_ids[idx],
                    committed_need_refs: runtime.map_or(&empty_refs, |rt| &rt.secret_refs),
                    held_credentials: self.committed.secrets.of(&row.key),
                    stored_fingerprint_hex: runtime
                        .and_then(|rt| rt.options.get(FOREIGN_FINGERPRINT_OPTION))
                        .and_then(Value::as_str),
                    stored_tool_filter: runtime
                        .map_or(StoredToolFilter::Absent, |rt| inspect_stored_tool_filter(&rt.options)),
                    is_published: self.is_published(&row.key),
                }
            })
            .collect();
        project_existing_entries(&projected)
    }

    fn decide_foreign(
        &self,
        item: &ForeignBatchItem,
        target: &ForeignTargetScope,
        key: &PackageKey,
    ) -> ForeignInstallDecision {
        let existing = self.existing_foreign_entries(target.project_id());
        let removed_since = self.removals.removed_since(key, item.removal_stamp);
        decide_foreign_install(&existing, target.foreign_scope(), &key.id, item.content_fingerprint, removed_since)
    }

    /// The credentials the part `item` of another tool comes with, to be sealed without this host before it is
    /// [installed](Self::install_foreign). None where it is not to be installed.
    fn keys_of_foreign(
        &mut self,
        item: &ForeignBatchItem,
        at: UtcTimestamp,
    ) -> Result<KeysOf<SecretSealPlan>, ForeignFailure> {
        self.observe(at);
        let (_, target, key) = taken_over(item)?;
        let keys = match self.decide_foreign(item, target, &key) {
            ForeignInstallDecision::Commit => prepare_foreign_secrets(&item.extracted)
                .map_err(|_| ForeignFailure::from_install_error(ForeignInstallErrorKind::SettingRefusal))?,
            ForeignInstallDecision::AlreadyCommitted | ForeignInstallDecision::RemovedSinceAsked => Keys::new(),
        };
        let of = KeysFor::Package(keys.keys().cloned().collect());
        self.keys_of(key, of, keys).map_err(foreign_failure_of)
    }

    /// Installs (or updates) one converted foreign entry, its sealed credentials, and its package
    /// tool limits (`FOREIGN_TOOL_FILTER_OPTION`) through the single ordinary `install_with`
    /// transaction, delegating desired-state, option/secret planning, and failure classification
    /// to `codepuppy_extensions::foreign_import`. `keys` are [its own](Self::keys_of_foreign).
    fn install_foreign(
        &mut self,
        item: &ForeignBatchItem,
        keys: KeysOf<SealedSecrets>,
        at: UtcTimestamp,
    ) -> Result<bool, ForeignFailure> {
        self.observe(at);
        let (accepted, target, key) = taken_over(item)?;
        let was_published = self.is_published(&key);
        self.settle(at).ok();
        match self.decide_foreign(item, target, &key) {
            ForeignInstallDecision::AlreadyCommitted => return Ok(!was_published),
            ForeignInstallDecision::RemovedSinceAsked => return Err(ForeignFailure::Removed),
            ForeignInstallDecision::Commit => {}
        }
        let secrets = self.given(keys).map_err(foreign_failure_of)?;
        let existing_enabled = self.committed.packages.iter().find(|row| row.key == key).map(|row| row.enabled);
        let stored_filter =
            self.committed.runtime(&key).map_or(StoredToolFilter::Absent, |rt| inspect_stored_tool_filter(&rt.options));
        let plan = plan_foreign_install_config(
            existing_enabled,
            item.enabled_in_source,
            &stored_filter,
            &item.extracted,
            &item.tool_filter,
            item.content_fingerprint,
        )
        .map_err(|_| ForeignFailure::from_install_error(ForeignInstallErrorKind::SettingRefusal))?;
        // It was to stay as it is when its keys were asked for, and is another by now.
        if !plan.secrets.keys().eq(secrets.ids()) {
            return Err(ForeignFailure::Changed);
        }
        let config = (!secrets.is_empty() || !plan.options.is_empty())
            .then_some(SealedConfig { options: plan.options, secrets });
        let scope = match target {
            ForeignTargetScope::User => LedgerScope::Global,
            ForeignTargetScope::Project { project, path } => {
                LedgerScope::Project { project: project.clone(), path: path.clone() }
            }
        };
        self.put(&accepted.definition, &accepted.files, scope, plan.enabled, config.as_ref(), at)
            .map_err(foreign_failure_of)?;
        Ok(true)
    }

    /// The keys of the connector the user typed, to be sealed without this host before it is [added](Self::add_own).
    pub fn keys_of_own(
        &mut self,
        own: &OwnPackage,
        at: UtcTimestamp,
    ) -> Result<KeysOf<SecretSealPlan>, CustomizationError> {
        self.observe(at);
        let key = PackageKey { id: own.definition.id.clone(), scope: InstallScope::Global };
        self.keys_of(key, KeysFor::Package(own.secrets.keys().cloned().collect()), own.secrets.clone())
    }

    /// Adds the connector the user typed, for all their projects, in the place of the one they typed under that name
    /// before, as long as that is [there as it was](Self::given). `keys` are [its own](Self::keys_of_own). Returns
    /// whether it is on: that one may have been switched off.
    pub fn add_own(
        &mut self,
        own: &OwnPackage,
        keys: KeysOf<SealedSecrets>,
        at: UtcTimestamp,
    ) -> Result<bool, CustomizationError> {
        self.observe(at);
        let secrets = self.given(keys)?;
        let key = PackageKey { id: own.definition.id.clone(), scope: InstallScope::Global };
        let is_on = self.committed.packages.iter().find(|row| row.key == key).is_none_or(|row| row.enabled);
        let config = SealedConfig { options: BTreeMap::new(), secrets };
        self.put(&own.definition, &own.files, LedgerScope::Global, is_on, Some(&config), at)?;
        Ok(is_on)
    }

    /// Puts a package that brings no code of its own into the ledger with its files and with what it is given, in one
    /// transaction.
    fn put(
        &mut self,
        definition: &PackageDefinition,
        files: &Files,
        scope: LedgerScope,
        is_on: bool,
        config: Option<&SealedConfig>,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        let key = PackageKey { id: definition.id.clone(), scope: scope.install_scope() };
        // The user chose what it is called. The ledger takes no two packages under one name, and what they wrote has it first.
        let names = self.names_in((&key, definition), true, &[]);
        let install = PackageInstall {
            package_id: definition.id.clone(),
            manifest_json: definition.json.clone(),
            manifest_digest: definition.digest,
            materialization: Materialization::Copy { content: definition.content },
            desired_state: if is_on { DesiredState::Enabled } else { DesiredState::Disabled },
            install_metadata_json: None,
            preinstalled: false,
            components: ComponentRecord::all_of(definition, names, None),
            grants: Vec::new(),
            source_key: None,
            scope,
        };
        let roots = self.roots.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        let tree = PackageTree {
            root: roots.packages.join(definition.content.digest().to_hex()),
            files,
            programs: definition.programs(),
        };
        self.install_with(&install, &[tree], config, at)
    }

    // ── connectors ───────────────────────────────────────────────────────────────────────────

    /// The committed package of `key` as the engine sees it.
    fn runtime_package(&self, key: &PackageKey) -> Option<&RuntimePackage> {
        self.committed.runtime(key)
    }

    /// Whether the engines go by the package `key` as it is committed now.
    fn is_published(&self, key: &PackageKey) -> bool {
        self.runtime_package(key).is_some_and(|package| self.store.has_published(package))
    }

    // ── what the engine asks ─────────────────────────────────────────────────────────────────

    /// The texts of an installed package, as its definition has them.
    fn texts(&self, package: &LedgerPackage, language: &str) -> (String, String) {
        if let Some(texts) = &package.texts {
            let text = texts.text(language);
            return (text.name.clone(), text.description.clone());
        }
        let name = self.runtime_package(&package.key).map_or(package.key.id.as_str(), |package| &package.name);
        (name.to_owned(), String::new())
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
        match self.with_skills(at, |skills, ledger| skills.allow(&asked.key, &content, asked.revision, ledger))? {
            Ok(_) => Ok(()),
            Err(AnswerRefused::Changed) => Err(CustomizationError::ConsentChanged),
            Err(AnswerRefused::Ledger(error)) => Err(error.into()),
        }
    }

    /// The user does not want to be asked about `asked` until something changes about it.
    pub fn put_off_skill(&mut self, asked: &AskedSkill) {
        self.skills.put_off(&asked.key, asked.revision);
    }

    fn with_skills<T>(
        &mut self,
        at: UtcTimestamp,
        work: impl FnOnce(&mut SkillConsents, &LedgerConsents<'_>) -> T,
    ) -> Result<T, CustomizationError> {
        let mut skills = std::mem::take(&mut self.skills);
        let done = self.existing().map(|db| work(&mut skills, &LedgerConsents::new(db, at)));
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

// ── admission ────────────────────────────────────────────────────────────────────────────
//
// The extensions domain admits a package and derives its row; this host only carries the
// ledger's types to it and back.

/// Admits `install` through the extensions domain and returns the row it derived, with the fields
/// admission passes through unchanged taken from `install`, and what its parts are called here.
fn admit(install: &PackageInstall) -> Result<PackageInstall, InstallRefusal> {
    let called = |id: &str| install.components.iter().find(|part| part.entry_id == id).map(|part| part.name.clone());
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
                kind: component.kind,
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
                kind: component.kind,
                name: called(&component.entry_id).unwrap_or(component.name),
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
