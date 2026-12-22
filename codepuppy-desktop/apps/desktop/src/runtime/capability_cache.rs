//! The layered capability snapshot (ADR-059, design §4.9 RT-05, RT-06, #2000).
//!
//! ```text
//! CommittedPluginMetadataIndex → EffectiveCapabilityCatalog → PermissionContextSnapshot
//!   one partition per package     per workspace and version     per account, credential, policy
//! ```
//!
//! Each layer keeps what the change did not concern: a new package digest reads that package's
//! manifest again and no other, a policy change reads none. A send therefore takes the snapshot
//! that is there. The versions the caller holds are part of every key as well, so a change nobody
//! announced makes the snapshot miss instead of being served stale.
//!
//! The snapshot says what is offered. It never decides that something may run:
//! [`CapabilityCache::authorize`] asks the owning domain every time.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, ContentDigest, EngineGeneration, WorkspaceId};
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::runtime::{ActivationPolicy, AuthorizationState};
use codepuppy_storage::packages_db::PackageKey;

use super::resource_registry::CredentialEpoch;

/// One changed input and the part of the snapshot it concerns (`runtime-components.json`
/// `invalidateOn`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvalidateReason {
    /// The committed content of this package changed, or it was added or removed.
    PackageDigest(PackageKey),
    ConfigRevision,
    PolicyRevision,
    /// The grant this package needs was given or withdrawn.
    Authorization(PackageKey),
    CredentialEpoch,
    AccountEpoch,
    WorkspaceTrust(WorkspaceId),
    EngineGeneration,
    /// The identities of this package's tools changed.
    ToolIdentity(PackageKey),
    /// The engine registered other tools or models.
    Registration,
}

impl InvalidateReason {
    /// The axis names in `runtime-components.json`, in its order.
    pub const AXES: [&'static str; 10] = [
        "packageDigest",
        "configRevision",
        "policyRevision",
        "authorization",
        "credentialEpoch",
        "accountEpoch",
        "workspaceTrust",
        "engineGeneration",
        "toolIdentity",
        "registration",
    ];

    pub const fn axis(&self) -> &'static str {
        match self {
            Self::PackageDigest(_) => "packageDigest",
            Self::ConfigRevision => "configRevision",
            Self::PolicyRevision => "policyRevision",
            Self::Authorization(_) => "authorization",
            Self::CredentialEpoch => "credentialEpoch",
            Self::AccountEpoch => "accountEpoch",
            Self::WorkspaceTrust(_) => "workspaceTrust",
            Self::EngineGeneration => "engineGeneration",
            Self::ToolIdentity(_) => "toolIdentity",
            Self::Registration => "registration",
        }
    }
}

/// One tool a package declares, as its manifest states it. What a manifest does not state is
/// absent, not empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMetadata {
    pub tool_id: String,
    pub description: Option<String>,
    pub schema_ref: Option<String>,
    pub permissions: Vec<String>,
    /// When the component behind the tool may start.
    pub activation: ActivationPolicy,
    pub enabled: bool,
}

/// The metadata of one committed package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageMetadata {
    pub version: Option<String>,
    pub tools: Vec<ToolMetadata>,
}

/// One committed package without its metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageStamp {
    pub key: PackageKey,
    pub digest: ContentDigest,
    pub enabled: bool,
}

/// What the owners say about a package now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackageStanding {
    pub authorization: AuthorizationState,
    /// Whether the package may serve the workspace of the snapshot at all (scope and trust).
    pub in_scope: bool,
}

/// Why the committed metadata could not be read. Nothing is cached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityReadError {
    #[error("the extensions ledger cannot be read")]
    LedgerUnavailable,
    #[error("a committed package has no readable metadata")]
    MetadataUnavailable,
}

/// Where the first layer comes from. Reads only; it starts no component.
pub trait CapabilitySource {
    /// The committed packages as the ledger lists them. Opens no manifest.
    fn committed_packages(&self) -> Result<Vec<PackageStamp>, CapabilityReadError>;
    /// Reads the metadata of one package. Every call is one manifest scan.
    fn read_metadata(&self, package: &PackageKey) -> Result<PackageMetadata, CapabilityReadError>;
    fn standing(&self, package: &PackageKey, versions: &SnapshotVersions) -> PackageStanding;
}

/// The domain that decides whether a tool may run now.
pub trait ExecutionAuthority {
    fn may_run(&self, tool_id: &str) -> Result<(), ExecutionRefusal>;
}

/// The owning domain refused the execution.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExecutionRefusal {
    #[error("the tool is not offered")]
    NotOffered,
    #[error("the owning domain does not allow the tool now")]
    NotAuthorized,
}

/// The versions the caller holds now. They are part of every key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SnapshotVersions {
    pub account_epoch: AccountEpoch,
    pub credential_epoch: CredentialEpoch,
    pub engine_generation: EngineGeneration,
    pub config_revision: Option<RevisionToken>,
    pub policy_revision: Option<RevisionToken>,
    /// Counts what the engine registered.
    pub registration: u64,
    /// The workspace the snapshot is for and whether it is trusted.
    pub workspace: Option<(WorkspaceId, bool)>,
}

impl SnapshotVersions {
    /// The versions the second layer depends on. The credential and policy versions concern only
    /// the third.
    fn catalog_scope(&self) -> CatalogScope {
        CatalogScope {
            account_epoch: self.account_epoch,
            engine_generation: self.engine_generation,
            config_revision: self.config_revision.clone(),
            registration: self.registration,
            workspace: self.workspace.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CatalogScope {
    account_epoch: AccountEpoch,
    engine_generation: EngineGeneration,
    config_revision: Option<RevisionToken>,
    registration: u64,
    workspace: Option<(WorkspaceId, bool)>,
}

impl CatalogScope {
    /// Whether both belong to the same identity, engine, configuration and registration, whatever
    /// their workspace.
    fn same_versions(&self, other: &CatalogScope) -> bool {
        self.account_epoch == other.account_epoch
            && self.engine_generation == other.engine_generation
            && self.config_revision == other.config_revision
            && self.registration == other.registration
    }
}

/// Whether an offered tool can be used, and if not, why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    Disabled,
    /// The package needs a grant that was not given or was withdrawn.
    NeedsAuthorization,
    /// The package does not serve this workspace.
    OutOfScope,
}

/// One tool of the effective catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveTool {
    pub metadata: ToolMetadata,
    pub availability: Availability,
}

/// The tools of one package under one scope, with the content they come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCapabilities {
    pub package: PackageKey,
    pub digest: ContentDigest,
    pub version: Option<String>,
    pub tools: Vec<EffectiveTool>,
}

/// The first layer: the metadata of every committed package.
#[derive(Clone, Debug, Default)]
pub struct CommittedPluginMetadataIndex {
    packages: Vec<IndexedPackage>,
}

#[derive(Clone, Debug)]
struct IndexedPackage {
    stamp: PackageStamp,
    metadata: Arc<PackageMetadata>,
}

impl CommittedPluginMetadataIndex {
    pub fn len(&self) -> usize {
        self.packages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }
}

/// The second layer: what a workspace is offered. Packages keep their ledger order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveCapabilityCatalog {
    packages: Vec<Arc<PackageCapabilities>>,
}

impl EffectiveCapabilityCatalog {
    pub fn packages(&self) -> &[Arc<PackageCapabilities>] {
        &self.packages
    }

    pub fn tool(&self, tool_id: &str) -> Option<&EffectiveTool> {
        self.packages.iter().flat_map(|package| &package.tools).find(|tool| tool.metadata.tool_id == tool_id)
    }
}

/// The third layer: the catalog under one account, credential and policy version. It is a stable
/// view for one turn and no permission to run anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionContextSnapshot {
    pub versions: SnapshotVersions,
    pub catalog: Arc<EffectiveCapabilityCatalog>,
}

/// What reading and reusing snapshots cost so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCounters {
    pub snapshot_hits: u64,
    pub snapshot_misses: u64,
    /// Package manifests read, one each.
    pub manifest_scans: u64,
    /// Sends that had to read every committed manifest: nothing was read before them, or everything
    /// that was read had become invalid.
    pub full_scans_in_sends: u64,
    /// Package partitions of the second layer that were built.
    pub partition_builds: u64,
    /// Times the owning domain was asked before a tool ran.
    pub authority_checks: u64,
}

/// The three layers and their counters.
#[derive(Debug, Default)]
pub struct CapabilityCache {
    /// `None` until the first read, and after nothing of it can be reused.
    index: Option<CommittedPluginMetadataIndex>,
    /// How many packages the ledger listed last.
    committed: u64,
    /// The ledger changed: list it again before the index is used.
    relist: bool,
    /// Packages whose metadata must be read again even if their digest did not change.
    reread: HashSet<PackageKey>,
    partitions: HashMap<(CatalogScope, PackageKey), Arc<PackageCapabilities>>,
    catalogs: HashMap<CatalogScope, Arc<EffectiveCapabilityCatalog>>,
    snapshots: HashMap<SnapshotVersions, Arc<PermissionContextSnapshot>>,
    counters: CacheCounters,
}

impl CapabilityCache {
    pub const fn counters(&self) -> CacheCounters {
        self.counters
    }

    /// Reads the committed metadata ahead of the first send (after the first frame).
    pub fn warm(&mut self, source: &dyn CapabilitySource) -> Result<usize, CapabilityReadError> {
        self.refresh_index(source)?;
        Ok(self.index.as_ref().map_or(0, CommittedPluginMetadataIndex::len))
    }

    /// The snapshot of one send. When nothing it depends on changed since the last one, this is the
    /// same snapshot and nothing is read.
    pub fn snapshot_for_send(
        &mut self,
        versions: &SnapshotVersions,
        source: &dyn CapabilitySource,
    ) -> Result<Arc<PermissionContextSnapshot>, CapabilityReadError> {
        let cold = self.index.is_none();
        let before = self.counters.manifest_scans;
        let snapshot = self.snapshot(versions, source);
        // Counted however the read ended: a scan that failed at its last manifest cost as much.
        let read = self.counters.manifest_scans - before;
        // One manifest read under a warm index is the changed package, also when it is the only one.
        let every = read > 1 && read >= self.committed;
        if every || (cold && read > 0) {
            self.counters.full_scans_in_sends = self.counters.full_scans_in_sends.saturating_add(1);
        }
        snapshot
    }

    /// The snapshot for `versions`, built from the parts that are still valid.
    pub fn snapshot(
        &mut self,
        versions: &SnapshotVersions,
        source: &dyn CapabilitySource,
    ) -> Result<Arc<PermissionContextSnapshot>, CapabilityReadError> {
        if self.index.is_some()
            && !self.relist
            && let Some(snapshot) = self.snapshots.get(versions)
        {
            self.counters.snapshot_hits = self.counters.snapshot_hits.saturating_add(1);
            return Ok(Arc::clone(snapshot));
        }
        self.counters.snapshot_misses = self.counters.snapshot_misses.saturating_add(1);
        self.refresh_index(source)?;
        let scope = versions.catalog_scope();
        self.forget_other_versions(&scope);
        let catalog = self.catalog(&scope, versions, source);
        let snapshot = Arc::new(PermissionContextSnapshot { versions: versions.clone(), catalog });
        // Older credential and policy versions of the same scope are never asked for again.
        self.snapshots.retain(|held, _| {
            held.credential_epoch == versions.credential_epoch && held.policy_revision == versions.policy_revision
        });
        self.snapshots.insert(versions.clone(), Arc::clone(&snapshot));
        Ok(snapshot)
    }

    /// Brings the first layer up to date: only packages that are new, whose digest changed or whose
    /// metadata was invalidated are read. A failed read keeps the index marked for listing again.
    fn refresh_index(&mut self, source: &dyn CapabilitySource) -> Result<(), CapabilityReadError> {
        if self.index.is_some() && !self.relist {
            return Ok(());
        }
        let committed = source.committed_packages()?;
        self.committed = u64::try_from(committed.len()).unwrap_or(u64::MAX);
        let known: HashMap<PackageKey, IndexedPackage> = self
            .index
            .iter()
            .flat_map(|index| &index.packages)
            .map(|package| (package.stamp.key.clone(), package.clone()))
            .collect();
        let mut packages = Vec::with_capacity(committed.len());
        let mut changed: HashSet<PackageKey> = known.keys().cloned().collect();
        for stamp in committed {
            let reusable =
                known.get(&stamp.key).filter(|held| held.stamp == stamp && !self.reread.contains(&stamp.key));
            let metadata = match reusable {
                Some(held) => {
                    changed.remove(&stamp.key);
                    Arc::clone(&held.metadata)
                }
                None => {
                    self.counters.manifest_scans = self.counters.manifest_scans.saturating_add(1);
                    changed.insert(stamp.key.clone());
                    Arc::new(source.read_metadata(&stamp.key)?)
                }
            };
            packages.push(IndexedPackage { stamp, metadata });
        }
        self.partitions.retain(|(_, package), _| !changed.contains(package));
        if !changed.is_empty() {
            self.catalogs.clear();
            self.snapshots.clear();
        }
        self.index = Some(CommittedPluginMetadataIndex { packages });
        self.relist = false;
        self.reread.clear();
        Ok(())
    }

    fn catalog(
        &mut self,
        scope: &CatalogScope,
        versions: &SnapshotVersions,
        source: &dyn CapabilitySource,
    ) -> Arc<EffectiveCapabilityCatalog> {
        if let Some(catalog) = self.catalogs.get(scope) {
            return Arc::clone(catalog);
        }
        let mut packages = Vec::new();
        for package in self.index.iter().flat_map(|index| &index.packages) {
            let partition = (scope.clone(), package.stamp.key.clone());
            let built = self.partitions.entry(partition).or_insert_with(|| {
                self.counters.partition_builds = self.counters.partition_builds.saturating_add(1);
                Arc::new(capabilities_of(package, source.standing(&package.stamp.key, versions)))
            });
            packages.push(Arc::clone(built));
        }
        let catalog = Arc::new(EffectiveCapabilityCatalog { packages });
        self.catalogs.insert(scope.clone(), Arc::clone(&catalog));
        catalog
    }

    /// Drops what belongs to another account, engine, configuration or registration: a snapshot of
    /// an identity that is no longer current is never a fallback.
    fn forget_other_versions(&mut self, scope: &CatalogScope) {
        self.partitions.retain(|(held, _), _| held.same_versions(scope));
        self.catalogs.retain(|held, _| held.same_versions(scope));
        self.snapshots.retain(|held, _| held.catalog_scope().same_versions(scope));
    }

    /// Drops exactly what `reason` concerns.
    pub fn invalidate(&mut self, reason: &InvalidateReason) {
        match reason {
            InvalidateReason::PackageDigest(package) => {
                self.relist = true;
                self.reread.insert(package.clone());
                self.drop_package(package);
            }
            InvalidateReason::Authorization(package) | InvalidateReason::ToolIdentity(package) => {
                self.drop_package(package);
            }
            InvalidateReason::WorkspaceTrust(workspace) => {
                let concerns = |scope: &CatalogScope| scope.workspace.as_ref().is_some_and(|(id, _)| id == workspace);
                self.partitions.retain(|(scope, _), _| !concerns(scope));
                self.catalogs.retain(|scope, _| !concerns(scope));
                self.snapshots.retain(|versions, _| !concerns(&versions.catalog_scope()));
            }
            InvalidateReason::ConfigRevision
            | InvalidateReason::EngineGeneration
            | InvalidateReason::Registration
            | InvalidateReason::AccountEpoch => {
                self.partitions.clear();
                self.catalogs.clear();
                self.snapshots.clear();
            }
            InvalidateReason::PolicyRevision | InvalidateReason::CredentialEpoch => self.snapshots.clear(),
        }
    }

    /// The second and third layer of one package; the other packages keep their partitions.
    fn drop_package(&mut self, package: &PackageKey) {
        self.partitions.retain(|(_, held), _| held != package);
        self.catalogs.clear();
        self.snapshots.clear();
    }

    /// Whether `tool_id` may run now. The snapshot only answers that the tool is offered; the
    /// owning domain is asked every time, so a grant withdrawn since the snapshot refuses.
    pub fn authorize(
        &mut self,
        snapshot: &PermissionContextSnapshot,
        tool_id: &str,
        authority: &dyn ExecutionAuthority,
    ) -> Result<(), ExecutionRefusal> {
        let offered = snapshot.catalog.tool(tool_id).is_some_and(|tool| tool.availability == Availability::Available);
        if !offered {
            return Err(ExecutionRefusal::NotOffered);
        }
        self.counters.authority_checks = self.counters.authority_checks.saturating_add(1);
        authority.may_run(tool_id)
    }
}

fn capabilities_of(package: &IndexedPackage, standing: PackageStanding) -> PackageCapabilities {
    let availability = |tool: &ToolMetadata| {
        if !standing.in_scope {
            Availability::OutOfScope
        } else if !package.stamp.enabled || !tool.enabled {
            Availability::Disabled
        } else if standing.authorization.needs_check() {
            Availability::NeedsAuthorization
        } else {
            Availability::Available
        }
    };
    PackageCapabilities {
        package: package.stamp.key.clone(),
        digest: package.stamp.digest,
        version: package.metadata.version.clone(),
        tools: package
            .metadata
            .tools
            .iter()
            .map(|tool| EffectiveTool { availability: availability(tool), metadata: tool.clone() })
            .collect(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};

    use codepuppy_contracts::entities::{InstallScope, PackageId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;

    fn key(name: &str) -> PackageKey {
        PackageKey { id: PackageId::new(name).unwrap(), scope: InstallScope::Global }
    }

    fn digest(content: &str) -> ContentDigest {
        ContentDigest::new(Sha256Digest::hash_bytes(content.as_bytes()))
    }

    struct Ledger {
        packages: RefCell<Vec<PackageStamp>>,
        revoked: RefCell<Vec<PackageKey>>,
        reads: Cell<usize>,
        broken: Cell<bool>,
        /// The one package whose manifest cannot be read.
        broken_at: Cell<Option<&'static str>>,
    }

    impl Ledger {
        fn of(names: &[&str]) -> Ledger {
            let stamp = |name: &&str| PackageStamp { key: key(name), digest: digest(name), enabled: true };
            Ledger {
                packages: RefCell::new(names.iter().map(stamp).collect()),
                revoked: RefCell::default(),
                reads: Cell::new(0),
                broken: Cell::new(false),
                broken_at: Cell::new(None),
            }
        }

        fn publish(&self, name: &str, content: &str) {
            for stamp in self.packages.borrow_mut().iter_mut().filter(|stamp| stamp.key == key(name)) {
                stamp.digest = digest(content);
            }
        }
    }

    impl CapabilitySource for Ledger {
        fn committed_packages(&self) -> Result<Vec<PackageStamp>, CapabilityReadError> {
            Ok(self.packages.borrow().clone())
        }

        fn read_metadata(&self, package: &PackageKey) -> Result<PackageMetadata, CapabilityReadError> {
            if self.broken.get() || self.broken_at.get().is_some_and(|name| *package == key(name)) {
                return Err(CapabilityReadError::MetadataUnavailable);
            }
            self.reads.set(self.reads.get() + 1);
            let tool = ToolMetadata {
                tool_id: format!("{}:run", package.id.as_str()),
                description: None,
                schema_ref: None,
                permissions: Vec::new(),
                activation: ActivationPolicy::OnDemand,
                enabled: true,
            };
            Ok(PackageMetadata { version: None, tools: vec![tool] })
        }

        fn standing(&self, package: &PackageKey, versions: &SnapshotVersions) -> PackageStanding {
            let revoked = self.revoked.borrow().contains(package);
            PackageStanding {
                authorization: if revoked { AuthorizationState::Revoked } else { AuthorizationState::Authorized },
                in_scope: versions.workspace.as_ref().is_none_or(|(_, trusted)| *trusted),
            }
        }
    }

    impl ExecutionAuthority for Ledger {
        fn may_run(&self, tool_id: &str) -> Result<(), ExecutionRefusal> {
            let revoked =
                self.revoked.borrow().iter().any(|package| tool_id.starts_with(&format!("{}:", package.id.as_str())));
            if revoked { Err(ExecutionRefusal::NotAuthorized) } else { Ok(()) }
        }
    }

    fn versions() -> SnapshotVersions {
        SnapshotVersions {
            account_epoch: AccountEpoch::new(1),
            credential_epoch: CredentialEpoch(1),
            engine_generation: EngineGeneration::new(1),
            config_revision: None,
            policy_revision: None,
            registration: 0,
            workspace: None,
        }
    }

    #[test]
    fn sends_without_a_change_reuse_the_snapshot_and_read_nothing() {
        let ledger = Ledger::of(&["a", "b", "c"]);
        let mut cache = CapabilityCache::default();
        assert_eq!(cache.warm(&ledger), Ok(3));
        let first = cache.snapshot_for_send(&versions(), &ledger).unwrap();
        let before = cache.counters();
        for _ in 0..5 {
            assert!(Arc::ptr_eq(&first, &cache.snapshot_for_send(&versions(), &ledger).unwrap()));
        }
        let after = cache.counters();
        assert_eq!(after.manifest_scans, before.manifest_scans);
        assert_eq!(after.snapshot_hits, before.snapshot_hits + 5);
        assert_eq!((after.full_scans_in_sends, ledger.reads.get()), (0, 3), "only the warm-up read the manifests");
    }

    #[test]
    fn a_send_before_the_warm_up_is_counted_as_a_full_scan() {
        let ledger = Ledger::of(&["a", "b"]);
        let mut cache = CapabilityCache::default();
        cache.snapshot_for_send(&versions(), &ledger).unwrap();
        assert_eq!(cache.counters().full_scans_in_sends, 1, "the counter can tell a violation");
    }

    #[test]
    fn a_send_that_reads_every_manifest_again_is_a_full_scan_and_one_that_reads_the_changed_one_is_not() {
        let ledger = Ledger::of(&["a", "b", "c"]);
        let mut cache = CapabilityCache::default();
        cache.warm(&ledger).unwrap();
        let changed = |cache: &mut CapabilityCache, names: &[&str]| {
            for name in names {
                cache.invalidate(&InvalidateReason::PackageDigest(key(name)));
            }
        };
        changed(&mut cache, &["b"]);
        cache.snapshot_for_send(&versions(), &ledger).unwrap();
        assert_eq!((ledger.reads.get(), cache.counters().full_scans_in_sends), (4, 0));
        changed(&mut cache, &["a", "b", "c"]);
        cache.snapshot_for_send(&versions(), &ledger).unwrap();
        assert_eq!((ledger.reads.get(), cache.counters().full_scans_in_sends), (7, 1));
        // The next send reuses what this one read.
        cache.snapshot_for_send(&versions(), &ledger).unwrap();
        assert_eq!((ledger.reads.get(), cache.counters().full_scans_in_sends), (7, 1));
        // The digests changed without a word, and the scan ended in a manifest that cannot be read.
        for name in ["a", "b", "c"] {
            ledger.publish(name, "again");
        }
        changed(&mut cache, &["a"]);
        ledger.broken_at.set(Some("c"));
        assert!(cache.snapshot_for_send(&versions(), &ledger).is_err());
        assert_eq!(cache.counters().full_scans_in_sends, 2, "a scan that failed at its end was one");
    }

    #[test]
    fn the_only_package_read_again_is_the_changed_one_not_a_full_scan() {
        let ledger = Ledger::of(&["a"]);
        let mut cache = CapabilityCache::default();
        cache.warm(&ledger).unwrap();
        cache.invalidate(&InvalidateReason::PackageDigest(key("a")));
        cache.snapshot_for_send(&versions(), &ledger).unwrap();
        assert_eq!((ledger.reads.get(), cache.counters().full_scans_in_sends), (2, 0));
    }

    #[test]
    fn one_changed_package_is_read_again_and_the_others_keep_their_partitions() {
        let ledger = Ledger::of(&["a", "b"]);
        let mut cache = CapabilityCache::default();
        let before = cache.snapshot(&versions(), &ledger).unwrap();
        ledger.publish("b", "b2");
        cache.invalidate(&InvalidateReason::PackageDigest(key("b")));
        let after = cache.snapshot(&versions(), &ledger).unwrap();
        assert_eq!(ledger.reads.get(), 3, "two at first, then only the changed one");
        assert!(Arc::ptr_eq(&before.catalog.packages()[0], &after.catalog.packages()[0]));
        assert_eq!(after.catalog.packages()[1].digest, digest("b2"));
    }

    #[test]
    fn a_removed_package_leaves_the_catalog() {
        let ledger = Ledger::of(&["a", "b"]);
        let mut cache = CapabilityCache::default();
        cache.snapshot(&versions(), &ledger).unwrap();
        ledger.packages.borrow_mut().remove(0);
        cache.invalidate(&InvalidateReason::PackageDigest(key("a")));
        let after = cache.snapshot(&versions(), &ledger).unwrap();
        assert!(after.catalog.tool("a:run").is_none() && after.catalog.tool("b:run").is_some());
        assert_eq!(ledger.reads.get(), 2);
    }

    #[test]
    fn a_version_nobody_announced_misses_instead_of_serving_the_old_identity() {
        let ledger = Ledger::of(&["a"]);
        let mut cache = CapabilityCache::default();
        let old = cache.snapshot(&versions(), &ledger).unwrap();
        let switched = SnapshotVersions { account_epoch: AccountEpoch::new(2), ..versions() };
        let new = cache.snapshot(&switched, &ledger).unwrap();
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(new.versions.account_epoch, AccountEpoch::new(2));
        assert_eq!(cache.snapshots.len(), 1, "the old account's snapshot is gone");
        assert_eq!(ledger.reads.get(), 1, "the packages did not change");
    }

    #[test]
    fn trust_of_one_workspace_does_not_touch_another() {
        let ledger = Ledger::of(&["a"]);
        let mut cache = CapabilityCache::default();
        let of = |name: &str, trusted| SnapshotVersions {
            workspace: Some((WorkspaceId::new(name).unwrap(), trusted)),
            ..versions()
        };
        cache.snapshot(&of("one", true), &ledger).unwrap();
        let other = cache.snapshot(&of("two", true), &ledger).unwrap();
        cache.invalidate(&InvalidateReason::WorkspaceTrust(WorkspaceId::new("one").unwrap()));
        assert!(Arc::ptr_eq(&other, &cache.snapshot(&of("two", true), &ledger).unwrap()));
        let untrusted = cache.snapshot(&of("one", false), &ledger).unwrap();
        assert_eq!(untrusted.catalog.tool("a:run").unwrap().availability, Availability::OutOfScope);
    }

    #[test]
    fn running_a_tool_asks_the_owner_even_when_the_snapshot_offers_it() {
        let ledger = Ledger::of(&["a"]);
        let mut cache = CapabilityCache::default();
        let snapshot = cache.snapshot(&versions(), &ledger).unwrap();
        assert_eq!(cache.authorize(&snapshot, "a:run", &ledger), Ok(()));
        // Withdrawn after the snapshot was taken, and nobody announced it.
        ledger.revoked.borrow_mut().push(key("a"));
        assert_eq!(cache.authorize(&snapshot, "a:run", &ledger), Err(ExecutionRefusal::NotAuthorized));
        assert_eq!(cache.counters().authority_checks, 2);
        assert_eq!(cache.authorize(&snapshot, "other", &ledger), Err(ExecutionRefusal::NotOffered));
        cache.invalidate(&InvalidateReason::Authorization(key("a")));
        let renewed = cache.snapshot(&versions(), &ledger).unwrap();
        assert_eq!(renewed.catalog.tool("a:run").unwrap().availability, Availability::NeedsAuthorization);
        assert_eq!(ledger.reads.get(), 1, "a grant is no reason to read the manifest again");
    }

    #[test]
    fn a_failed_read_is_reported_and_retried() {
        let ledger = Ledger::of(&["a"]);
        let mut cache = CapabilityCache::default();
        ledger.broken.set(true);
        assert_eq!(cache.snapshot(&versions(), &ledger).unwrap_err(), CapabilityReadError::MetadataUnavailable);
        ledger.broken.set(false);
        assert_eq!(cache.snapshot(&versions(), &ledger).unwrap().catalog.packages().len(), 1);
    }
}
