//! The ledger against a real SQLite WAL database on disk, including interrupted changes across reopen.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use codepuppy_account::{
    AccessToken, AccountIdentity, ByokKeyTable, CredentialRecord, CredentialSealer, CredentialTable, Edition,
    PlatformPurposeScope, Ports as AccountPorts, SealError, TokenPurpose,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId, EngineGeneration, HostCodeAttemptId};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_extensions::connection::AuthorizedAccount;
use codepuppy_extensions::definition::{LoginNeed, PackageDefinition};
use codepuppy_extensions::host_code::HostCodeRuntime;
use codepuppy_settings::storage::{StorageFound, StorageStep};
use serde_json::Value;

use super::*;
use crate::CredentialFileStore;
use crate::test_support::{Counting, Root, out_of_reach, repo, root};

/// A reversible test stand-in for the key store, tagged by key id so sealers with different keys
/// cannot open each other's envelopes.
struct TaggedSealer {
    mask: u8,
    unavailable: AtomicBool,
    open_many_calls: AtomicUsize,
}

impl TaggedSealer {
    fn new(mask: u8) -> Arc<Self> {
        Arc::new(Self { mask, unavailable: AtomicBool::new(false), open_many_calls: AtomicUsize::new(0) })
    }

    fn set_unavailable(&self, unavailable: bool) {
        self.unavailable.store(unavailable, Ordering::SeqCst);
    }

    fn open_many_calls(&self) -> usize {
        self.open_many_calls.load(Ordering::SeqCst)
    }
}

impl CredentialSealer for TaggedSealer {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SealError::Unavailable);
        }
        let mut out = Vec::with_capacity(1 + plaintext.len());
        out.push(self.mask);
        out.extend(plaintext.iter().map(|byte| byte ^ self.mask));
        Ok(out)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SealError::Unavailable);
        }
        let (&tag, body) = sealed.split_first().ok_or(SealError::Unreadable)?;
        if tag != self.mask {
            return Err(SealError::Unreadable);
        }
        Ok(body.iter().map(|byte| byte ^ self.mask).collect())
    }

    fn open_many(&self, sealed_items: &[Vec<u8>]) -> Result<Vec<Result<Vec<u8>, SealError>>, SealError> {
        self.open_many_calls.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SealError::Unavailable);
        }
        Ok(sealed_items.iter().map(|item| self.open(item)).collect())
    }
}

fn test_sealer() -> Arc<dyn CredentialSealer> {
    TaggedSealer::new(0xA5)
}

const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

fn project() -> LedgerScope {
    LedgerScope::Project {
        project: ProjectId::new("project-7f").unwrap(),
        path: CanonicalDirectory::new("/Users/a/project").unwrap(),
    }
}

fn component(kind: LedgerComponentKind, name: &str, byte: u8) -> ComponentRecord {
    ComponentRecord {
        kind,
        name: name.to_owned(),
        entry_id: format!("{name}-entry"),
        component_digest: digest(byte),
        enabled: true,
        policy_resources_json: None,
        runtime: None,
    }
}

fn install(id: &str, scope: LedgerScope, manifest: u8) -> PackageInstall {
    PackageInstall {
        package_id: PackageId::new(id).unwrap(),
        scope,
        manifest_json: format!(r#"{{"id":"{id}","entries":[]}}"#),
        manifest_digest: digest(manifest),
        materialization: Materialization::Copy { content: ContentDigest::new(digest(manifest.wrapping_add(100))) },
        desired_state: DesiredState::Enabled,
        source_key: None,
        install_metadata_json: None,
        preinstalled: false,
        components: vec![
            component(LedgerComponentKind::Skill, &format!("{id}-skill"), 1),
            component(LedgerComponentKind::Mcp, &format!("{id}-mcp"), 2),
        ],
        grants: vec![GrantRecord { capability: String::from("network"), source_key: None }],
    }
}

fn key(id: &str, scope: &LedgerScope) -> PackageKey {
    PackageKey { id: PackageId::new(id).unwrap(), scope: scope.install_scope() }
}

/// The user signs in to each of the `parts` of the package `id` with the one account they have at one service.
fn signs_in(db: &PackagesDb, id: &str, parts: &[&str]) {
    let package = key(id, &LedgerScope::Global);
    for part in parts {
        let account = AuthorizedAccount {
            handler_id: String::from("mcp-oauth"),
            service_id: String::from("notes"),
            account_label: String::from("someone"),
            reuse_key: String::from("notes"),
            expires_at: None,
        };
        let record = ConnectionRecordV1::ready(account, (&package.id, &package.scope), part, AT).unwrap();
        db.change_connections_tx((&package, part), AT, |connected, _| {
            vec![connected.of(&package).iter().fold(record, ConnectionRecordV1::renewing)]
        })
        .unwrap();
    }
}

/// Whether they are signed in to each of the `parts` by what the ledger has.
fn are_in<const N: usize>(db: &PackagesDb, id: &str, parts: [&str; N]) -> [bool; N] {
    let login = LoginNeed { service_id: String::from("notes"), server_url: String::new() };
    let rows = db.connections().unwrap().into_iter().map(|row| (row.package, row.record_json));
    let connected = Connections::read(rows).of(&key(id, &LedgerScope::Global));
    parts.map(|part| connected.iter().any(|record| record.authorizes(part, &login, AT)))
}

fn open(name: &str) -> (Root, ResolvedDataLayout, Arc<Counting>, PackagesDb) {
    let (root, layout, hardening) = root(name);
    let db = PackagesDb::open_with_sealer(&layout, hardening.clone(), test_sealer()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    (root, layout, hardening, db)
}

fn reopen(layout: &ResolvedDataLayout, hardening: &Arc<Counting>) -> PackagesDb {
    PackagesDb::open_with_sealer(layout, hardening.clone(), test_sealer()).unwrap()
}

fn tx_state(db: &PackagesDb, tx: &TxId) -> String {
    db.with_connection(|connection| {
        connection
            .query_row("SELECT state FROM tx_log WHERE tx_id = ?1", params![tx.as_str()], |row| row.get(0))
            .unwrap()
    })
}

fn count(db: &PackagesDb, table: &str) -> i64 {
    db.with_connection(|connection| {
        connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
    })
}

fn installed(db: &PackagesDb, id: &str, scope: &LedgerScope) -> PreparedTx {
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let committed = db.install_package_tx(&prepared, &install(id, scope.clone(), 10), AT).unwrap();
    db.finish(committed, AT).unwrap();
    prepared
}

/// The `PACKAGES_SCHEMA` text of the published store.
const PUBLISHED_SCHEMA: &str = include_str!("../../../../tests/samples/packages-schema.v1.sql");

#[test]
fn a_package_goes_into_a_project_only_while_that_is_open() {
    let at = |project: &str, path: &str| (ProjectId::new(project).unwrap(), CanonicalDirectory::new(path).unwrap());
    let (own, other) = (at("project-7f", "/Users/a/project"), at("project-80", "/Users/a/other"));
    let of_project = project().install_scope();
    let open_at = |scope: &InstallScope, here: Option<&(ProjectId, CanonicalDirectory)>| {
        LedgerScope::open_at(scope.clone(), here.cloned())
    };
    for here in [None, Some(&own)] {
        assert_eq!(open_at(&InstallScope::Global, here), Some(LedgerScope::Global));
    }
    assert_eq!(open_at(&of_project, Some(&own)), Some(project()));
    assert_eq!([open_at(&of_project, None), open_at(&of_project, Some(&other))], [None, None]);
    let open = [other, own.clone()];
    let open_in = |folder: Option<&str>| {
        let folder = folder.map(|folder| CanonicalDirectory::new(folder).unwrap());
        LedgerScope::open_in(folder.as_ref(), open.clone())
    };
    assert_eq!(open_in(None), Some(LedgerScope::Global));
    assert_eq!([open_in(Some("/Users/a/project")), open_in(Some("/Users/a"))], [Some(project()), None]);
}

#[test]
fn a_package_is_on_with_any_of_its_parts_and_counts_where_it_is_installed_for() {
    let (_root, _layout, _hardening, db) = open("package-counts");
    for scope in [LedgerScope::Global, project()] {
        installed(&db, "a:kit", &scope);
    }
    let rows = db.installed_packages().unwrap();
    let row = |scope: &LedgerScope| rows.iter().find(|row| row.key == key("a:kit", scope)).unwrap().clone();
    let (global, own) = (row(&LedgerScope::Global), row(&project()));
    let folders = ["/Users/a/project", "/Users/a/project/inside", "/Users/a", "not a folder"];
    assert_eq!(folders.map(|folder| global.counts_at(folder)), [true; 4]);
    assert_eq!(folders.map(|folder| own.counts_at(folder)), [true, false, false, false]);
    let with = |is_on: bool, parts: &[bool]| {
        let part = |(own, is_on): (&LedgerComponent, &bool)| LedgerComponent { enabled: *is_on, ..own.clone() };
        let components = global.components.iter().zip(parts).map(part).collect();
        LedgerPackage { enabled: is_on, components, ..global.clone() }.is_on()
    };
    assert_eq!([with(true, &[true, false]), with(true, &[]), with(true, &[false, false])], [true, true, false]);
    assert!(!with(false, &[true, true]));
}

#[test]
fn the_parts_of_a_package_are_installed_under_their_names_with_the_code_of_those_that_run_any() {
    const RECORDED: &str = "docs/verification/2026-12-23-t08-shared-package-parity/corpus/definitions.json";
    let recorded: Value = serde_json::from_slice(&std::fs::read(repo().join(RECORDED)).unwrap()).unwrap();
    let parts = |base: &str, names: &[&str]| {
        let definition = PackageDefinition::read(&recorded["bases"][base]).unwrap();
        let runtime = HostCodeRuntime { digest: ContentDigest::new(digest(7)), files: BTreeMap::new() };
        let names = names.iter().map(ToString::to_string).collect();
        let parts = ComponentRecord::all_of(&definition, names, Some(&runtime));
        assert!(parts.iter().all(|part| part.enabled && part.component_digest == definition.digest));
        parts.into_iter().map(|part| (part.entry_id, part.name, part.runtime.is_some())).collect::<Vec<_>>()
    };
    let part = |id: &str, name: &str, has_code| (id.to_owned(), name.to_owned(), has_code);
    assert_eq!(parts("host-code", &[]), [part("plugin:plugin/guard.js", "guard", true)]);
    let bundle = parts("bundle", &["my-notes"]);
    assert_eq!(bundle[0], part("skill:skills/notes/SKILL.md", "my-notes", false));
    assert_eq!(bundle[1], part("agent:agents/reviewer.md", "reviewer", false), "nobody named it");
    assert_eq!(bundle.len(), 9);
}

#[test]
fn the_schema_is_the_published_store_schema_verbatim() {
    assert_eq!(schema::PACKAGES_SCHEMA.trim_start_matches('\n'), PUBLISHED_SCHEMA);
    let names: BTreeSet<String> = PUBLISHED_SCHEMA
        .lines()
        .filter_map(|line| line.strip_prefix("CREATE TABLE "))
        .map(|rest| rest.split_whitespace().next().unwrap().to_owned())
        .collect();
    assert_eq!(names, PACKAGES_TABLES.iter().map(|name| (*name).to_owned()).collect());
    assert_eq!(names.len(), 15);
}

#[test]
fn a_new_ledger_has_exactly_the_fifteen_tables_in_wal_with_enforced_keys() {
    let (root, _layout, hardening, db) = open("db-bootstrap");
    let tables: BTreeSet<String> = db.with_connection(|connection| {
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
            .unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    });
    assert_eq!(tables, PACKAGES_TABLES.iter().map(|name| (*name).to_owned()).collect());
    let pragma = |name: &str| -> String {
        db.with_connection(|connection| {
            connection
                .query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, rusqlite::types::Value>(0))
                .map(|value| match value {
                    rusqlite::types::Value::Integer(number) => number.to_string(),
                    rusqlite::types::Value::Text(text) => text,
                    other => format!("{other:?}"),
                })
                .unwrap()
        })
    };
    assert_eq!(pragma("journal_mode"), "wal");
    assert_eq!(pragma("foreign_keys"), "1");
    assert_eq!(pragma("synchronous"), "2", "FULL");
    assert_eq!(pragma("busy_timeout"), "5000");
    assert_eq!(pragma("user_version"), "2");
    assert!(root.0.join("state").join("packages.db").is_file());
    assert!(hardening.restricted() >= 1, "the database file is restricted to the owner");
    db.quick_check().unwrap();
}

#[test]
fn a_scope_of_the_ledger_has_the_folder_of_its_project_and_none_without_one() {
    let LedgerScope::Project { project: shop, path } = project() else { panic!() };
    for scope in [LedgerScope::Global, project()] {
        assert_eq!(LedgerScope::of(scope.install_scope(), scope.project_path().cloned()), Some(scope));
    }
    assert_eq!(LedgerScope::of(InstallScope::Global, Some(path)), None);
    assert_eq!(LedgerScope::of(InstallScope::Project { project_id: shop }, None), None);
}

#[test]
fn changes_are_refused_until_recovery_has_run() {
    let (_root, layout, hardening) = root("db-not-recovered");
    let db = PackagesDb::open(&layout, hardening).unwrap();
    assert_eq!(db.begin(TxOp::Install, AT), Err(PackagesDbError::NotRecovered));
    let package = key("pkg.alpha", &LedgerScope::Global);
    assert_eq!(db.set_package_enabled_tx(&package, false, AT), Err(PackagesDbError::NotRecovered));
    db.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(db.set_package_enabled_tx(&package, false, AT), Err(PackagesDbError::NotInstalled));
}

#[test]
fn an_install_commits_its_rows_with_the_journal_and_finishes_after_publication() {
    let (_root, _layout, _hardening, db) = open("db-install");
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    assert!(prepared.staging_dir().is_dir());
    assert_eq!(tx_state(&db, prepared.tx_id()), "prepared");
    assert!(db.installed_packages().unwrap().is_empty(), "a prepared install is invisible");
    let committed = db.install_package_tx(&prepared, &install("pkg.alpha", LedgerScope::Global, 10), AT).unwrap();
    assert_eq!(tx_state(&db, committed.tx_id()), "committed");
    assert_eq!(committed.after_commit(), AfterCommit { runtime_snapshot: true, collect_garbage: true });
    let packages = db.installed_packages().unwrap();
    assert_eq!(packages.len(), 1);
    let package = &packages[0];
    assert_eq!(package.key, key("pkg.alpha", &LedgerScope::Global));
    assert!(package.enabled && !package.preinstalled);
    assert_eq!((package.generation, package.previous_digest), (1, None));
    assert_eq!(package.content, Some(ContentDigest::new(digest(110))));
    assert_eq!(package.components.len(), 2);
    assert_eq!(count(&db, "grants"), 1);
    // A second commit or abort of the same prepared transaction is refused without touching staging.
    assert_eq!(
        db.install_package_tx(&prepared, &install("pkg.beta", LedgerScope::Global, 11), AT),
        Err(PackagesDbError::TransactionState)
    );
    assert_eq!(db.abort(&prepared, AT), Err(PackagesDbError::TransactionState));
    assert!(prepared.staging_dir().is_dir(), "refused abort leaves committed staging intact until finish");
    let staging = prepared.staging_dir().to_path_buf();
    let tx = committed.tx_id().clone();
    db.finish(committed, AT).unwrap();
    assert_eq!(tx_state(&db, &tx), "done");
    assert!(!staging.exists(), "finishing removes the staging directory");
}

#[test]
fn reusing_a_committed_prepared_tx_changes_no_secret_file() {
    let (_root, layout, hardening, db) = open("db-reuse-tx-secret");
    let pkg = install("pkg.alpha", LedgerScope::Global, 10);
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let old_cfg = config(&[], &[("token", "FAKE-old-committed")]);
    let committed = db.install_package_with_config_tx(&prepared, &pkg, Some(&old_cfg), AT).unwrap();

    // Handing the same PreparedTx in again (install or save_prepared_config) is refused BEFORE
    // writing any file, leaving the committed secret untouched.
    let new_cfg = config(&[], &[("token", "FAKE-overwritten")]);
    let new_sealed = db.sealed(&alpha, &new_cfg).unwrap();
    assert_eq!(
        db.install_package_with_config_tx(&prepared, &pkg, Some(&new_cfg), AT),
        Err(PackagesDbError::TransactionState)
    );
    assert_eq!(db.save_prepared_config(&prepared, &alpha, &new_sealed, AT), Err(PackagesDbError::TransactionState));
    assert_eq!(saved(&db).1, vec![(String::from("token"), String::from("FAKE-old-committed"))]);

    db.finish(committed, AT).unwrap();
    // Reusing an already-finished PreparedTx also changes nothing.
    assert_eq!(
        db.install_package_with_config_tx(&prepared, &pkg, Some(&new_cfg), AT),
        Err(PackagesDbError::TransactionState)
    );
    drop(db);
    let db = reopen(&layout, &hardening);
    db.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(saved(&db).1, vec![(String::from("token"), String::from("FAKE-old-committed"))]);
}

#[test]
fn an_update_is_the_next_generation_and_replaces_components() {
    let (_root, _layout, _hardening, db) = open("db-update");
    installed(&db, "pkg.alpha", &project());
    let prepared = db.begin(TxOp::Update, AT).unwrap();
    let mut next = install("pkg.alpha", project(), 20);
    next.components = vec![component(LedgerComponentKind::Agent, "reviewer", 9)];
    db.finish(db.install_package_tx(&prepared, &next, AT).unwrap(), AT).unwrap();
    let packages = db.installed_packages().unwrap();
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].generation, 2);
    assert_eq!(packages[0].previous_digest, Some(digest(10)));
    assert_eq!(packages[0].project_path.as_ref().map(CanonicalDirectory::as_str), Some("/Users/a/project"));
    assert_eq!(
        packages[0].components,
        vec![LedgerComponent {
            kind: LedgerComponentKind::Agent,
            name: String::from("reviewer"),
            entry_id: String::from("reviewer-entry"),
            enabled: true,
        }]
    );
}

#[test]
fn enabling_and_disabling_owes_a_runtime_snapshot() {
    let (_root, _layout, _hardening, db) = open("db-enable");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let committed = db.set_package_enabled_tx(&key("pkg.alpha", &LedgerScope::Global), false, AT).unwrap();
    assert_eq!(committed.after_commit(), AfterCommit { runtime_snapshot: true, collect_garbage: false });
    assert!(!db.installed_packages().unwrap()[0].enabled);
    db.finish(committed, AT).unwrap();
    db.finish(db.set_package_enabled_tx(&key("pkg.alpha", &LedgerScope::Global), true, AT).unwrap(), AT).unwrap();
    assert!(db.installed_packages().unwrap()[0].enabled);
    assert_eq!(
        db.set_package_enabled_tx(&key("pkg.alpha", &project()), true, AT),
        Err(PackagesDbError::NotInstalled),
        "the same id in another scope is another row"
    );
}

#[test]
fn the_extensions_port_commits_the_enabled_state_of_one_scope_durably() {
    let (_root, layout, hardening, db) = open("db-extensions-port");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    installed(&db, "pkg.alpha", &project());
    let id = PackageId::new("pkg.alpha").unwrap();
    let scope = project().install_scope();
    let port: &dyn codepuppy_extensions::Ports = &db;
    port.commit_enabled(&id, &scope, false).unwrap();
    let states = |db: &PackagesDb| -> Vec<(InstallScope, bool)> {
        db.extension_snapshot().unwrap().installed.into_iter().map(|row| (row.scope, row.enabled)).collect()
    };
    let expected = [(InstallScope::Global, true), (scope.clone(), false)];
    assert_eq!(states(&db), expected, "the same package in another scope keeps its state");
    drop(db);

    // The commit outlives the process, and so does the runtime snapshot it owes.
    let db = reopen(&layout, &hardening);
    assert_eq!(states(&db), expected);
    let pending = db.recover_incomplete_transactions(AT).unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].after_commit(), AfterCommit { runtime_snapshot: true, collect_garbage: false });
    codepuppy_extensions::Ports::commit_enabled(&db, &id, &scope, true).unwrap();
    assert!(states(&db).iter().all(|(_, enabled)| *enabled));
}

#[test]
fn a_component_is_switched_and_its_package_as_it_is_told() {
    let (_root, _layout, _hardening, db) = open("db-component-switch");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let package = key("pkg.alpha", &LedgerScope::Global);
    let read = |db: &PackagesDb| {
        let row = db.installed_packages().unwrap().remove(0);
        assert!(row.components.iter().all(|part| row.has_on(&part.entry_id) == part.enabled));
        assert!(!row.has_on("skill:absent") && !row.runs_code());
        let parts: Vec<_> = row.components.into_iter().map(|part| (part.entry_id, part.enabled)).collect();
        (row.enabled, parts)
    };
    let (_, all) = read(&db);
    let (entry, _) = all.first().cloned().unwrap();
    let off = |parts: &[(String, bool)]| -> Vec<(String, bool)> {
        parts.iter().map(|(id, on)| (id.clone(), *on && *id != entry)).collect()
    };
    let switch = |on, with| {
        db.finish(db.set_component_enabled_tx(&package, &entry, on, with, AT).unwrap(), AT).unwrap();
    };
    switch(false, true);
    assert_eq!(read(&db), (true, off(&all)), "the other parts stay on");
    switch(true, false);
    assert_eq!(read(&db), (false, all.clone()), "what becomes of the package is not decided here");
    switch(true, true);
    assert_eq!(read(&db), (true, all));
    let absent = db.set_component_enabled_tx(&package, "skill:absent", true, false, AT);
    assert_eq!((absent, read(&db).0), (Err(PackagesDbError::NotInstalled), true));
}

/// The components of two packages get their names, and nobody is signed in any more to the one they were signed in to, or
/// nothing happens, whichever of the writes the ledger refuses. Nothing else of the packages changes.
#[test]
fn components_go_by_the_names_they_are_given_all_of_them_or_none() {
    let (_root, _layout, _hardening, db) = open("db-component-rename");
    let ids = ["pkg.alpha", "pkg.beta"];
    ids.iter().for_each(|id| drop(installed(&db, id, &LedgerScope::Global)));
    let packages = ids.map(|id| key(id, &LedgerScope::Global));
    let read = |db: &PackagesDb| {
        let mut rows = db.installed_packages().unwrap();
        rows.iter_mut().for_each(|row| row.components.sort_by(|one, other| one.entry_id.cmp(&other.entry_id)));
        (rows, db.connections().unwrap(), db.owed().unwrap().len())
    };
    let connector = "pkg.alpha-mcp-entry";
    signs_in(&db, "pkg.alpha", &[connector, "another"]);
    let is_in = |db: &PackagesDb| are_in(db, "pkg.alpha", [connector, "another"]);
    let before = read(&db);
    assert_eq!((before.1.len(), is_in(&db)), (1, [true; 2]));
    let named = |package: &PackageKey, part: &str, name: &str| Renamed {
        package: package.clone(),
        part: part.to_owned(),
        name: name.to_owned(),
    };
    let connectors = [&packages[0], &packages[1]].map(|package| {
        let id = package.id.as_str();
        named(package, &format!("{id}-mcp-entry"), &format!("{id}-another"))
    });

    for absent in [named(&packages[1], "skill:absent", "none"), named(&key("absent", &project()), "x", "none")] {
        let renamed = db.rename_components_tx(&[connectors[0].clone(), absent], AT);
        assert_eq!(renamed, Err(PackagesDbError::NotInstalled));
        assert_eq!(read(&db), before);
    }
    for (write, of) in [
        ("UPDATE OF name ON components", "new.name = 'pkg.beta-another'"),
        ("UPDATE OF updated_at ON packages", "new.package_id = 'pkg.beta'"),
        ("UPDATE ON connections", "1"),
        ("INSERT ON tx_log", "1"),
    ] {
        let run = |sql: &str| db.with_connection(|connection| connection.execute_batch(sql).unwrap());
        run(&format!("CREATE TRIGGER refuses BEFORE {write} WHEN {of} BEGIN SELECT RAISE(ABORT, 'no'); END"));
        assert!(db.rename_components_tx(&connectors, AT).is_err(), "{write}");
        run("DROP TRIGGER refuses");
        assert_eq!(read(&db), before, "{write}");
    }

    let committed = db.rename_components_tx(&connectors, AT).unwrap();
    assert_eq!(committed.after_commit(), AfterCommit { runtime_snapshot: true, collect_garbage: false });
    db.finish(committed, AT).unwrap();
    let (mut rows, connections, owed) = read(&db);
    assert_eq!(
        (connections.len(), is_in(&db), owed),
        (1, [false, true], before.2),
        "what else uses the account keeps it"
    );
    for (row, was) in rows.iter_mut().zip(&before.0) {
        let part = row.components.iter_mut().find(|part| part.kind == LedgerComponentKind::Mcp).unwrap();
        assert_eq!(part.name, format!("{}-another", row.key.id.as_str()));
        part.name = was.components.iter().find(|own| own.entry_id == part.entry_id).unwrap().name.clone();
    }
    assert_eq!(rows, before.0);
}

/// The version that takes the place of the one before may give a part another name, as where the user has a connector of
/// that name by now. It comes with nobody signed in to that part, or not at all.
#[test]
fn a_part_an_update_gives_another_name_is_signed_out_of_in_the_same_change() {
    let (_root, _layout, _hardening, db) = open("db-update-renames");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let (connector, other) = ("pkg.alpha-mcp-entry", "another");
    signs_in(&db, "pkg.alpha", &[connector, other]);
    let is_in = |db: &PackagesDb| are_in(db, "pkg.alpha", [connector, other]);
    let update = |name: &str| {
        let mut update = install("pkg.alpha", LedgerScope::Global, 7);
        let part = update.components.iter_mut().find(|part| part.entry_id == connector).unwrap();
        part.name = name.to_owned();
        let prepared = db.begin(TxOp::Update, AT).unwrap();
        db.install_package_tx(&prepared, &update, AT).map(|committed| db.finish(committed, AT).unwrap())
    };
    update("pkg.alpha-mcp").unwrap();
    assert_eq!(is_in(&db), [true; 2], "it goes by the name it had");

    let run = |sql: &str| db.with_connection(|connection| connection.execute_batch(sql).unwrap());
    run("CREATE TRIGGER refuses BEFORE UPDATE ON connections BEGIN SELECT RAISE(ABORT, 'no'); END");
    let before = db.installed_packages().unwrap();
    assert!(update("pkg.alpha-other").is_err());
    run("DROP TRIGGER refuses");
    assert_eq!((db.installed_packages().unwrap(), is_in(&db)), (before, [true; 2]));

    update("pkg.alpha-other").unwrap();
    assert_eq!(is_in(&db), [false, true], "what else uses the account keeps it");
}

/// The user removes a package they are signed in to and installs it again: they are asked to sign in once more, whatever
/// the engine kept. Another package they are signed in to at the same service stays as it is.
#[test]
fn a_package_that_is_removed_is_signed_out_of_in_the_same_change() {
    let (_root, _layout, _hardening, db) = open("db-removal-signs-out");
    let ids = ["pkg.alpha", "pkg.beta"];
    for id in ids {
        installed(&db, id, &LedgerScope::Global);
        signs_in(&db, id, &[&format!("{id}-mcp-entry")]);
    }
    let are_in = || ids.map(|id| are_in(&db, id, [&format!("{id}-mcp-entry")]));
    assert_eq!(are_in(), [[true], [true]]);
    let removed = db.uninstall_package_tx(&key("pkg.alpha", &LedgerScope::Global), AT).unwrap();
    db.finish(removed, AT).unwrap();
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    assert_eq!(are_in(), [[false], [true]]);
}

/// Whoever changes an account is told what the ledger has right then, and not what they read of it before.
#[test]
fn an_account_is_changed_from_what_the_ledger_has_in_that_very_change() {
    let (_root, _layout, _hardening, db) = open("db-account-now");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let (package, connector) = (key("pkg.alpha", &LedgerScope::Global), "pkg.alpha-mcp-entry");
    signs_in(&db, "pkg.alpha", &[connector, "another"]);
    let told = |part: &str| {
        let mut told = None;
        let look = |connected: &Connections, named: Option<&str>| {
            told = Some((connected.of(&package).len(), named.map(str::to_owned)));
            Vec::new()
        };
        db.change_connections_tx((&package, part), AT, look).unwrap();
        told.unwrap()
    };
    assert_eq!(told(connector), (1, Some(String::from("pkg.alpha-mcp"))));
    assert_eq!(told("another"), (1, None));
    let other = String::from("pkg.alpha-other");
    let renamed = Renamed { package: package.clone(), part: connector.to_owned(), name: other.clone() };
    db.finish(db.rename_components_tx(&[renamed], AT).unwrap(), AT).unwrap();
    assert_eq!((told(connector), are_in(&db, "pkg.alpha", [connector])), ((1, Some(other)), [false]));
    db.finish(db.uninstall_package_tx(&package, AT).unwrap(), AT).unwrap();
    assert_eq!(told(connector), (1, None), "the record outlives it");
}

#[test]
fn the_extensions_port_reports_a_change_that_did_not_happen_as_definite() {
    let (_root, layout, hardening, db) = open("db-extensions-port-refused");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let id = PackageId::new("pkg.alpha").unwrap();
    let disable = |db: &PackagesDb, id: &PackageId, scope: &InstallScope| {
        codepuppy_extensions::Ports::commit_enabled(db, id, scope, false)
    };
    let journaled = count(&db, "tx_log");
    // Not installed at all, and installed in another scope only.
    let absent = PackageId::new("pkg.absent").unwrap();
    let refused = Err(MutationFailure::definite(StorageFailure::Other));
    assert_eq!(disable(&db, &absent, &InstallScope::Global), refused);
    assert_eq!(disable(&db, &id, &project().install_scope()), refused);
    db.with_connection(|connection| connection.execute_batch("PRAGMA query_only = ON").unwrap());
    let read_only = Err(MutationFailure::definite(StorageFailure::PermissionDenied));
    assert_eq!(disable(&db, &id, &InstallScope::Global), read_only, "a storage failure keeps its class");
    assert_eq!(count(&db, "tx_log"), journaled, "a refused change is not journaled");
    drop(db);
    let db = reopen(&layout, &hardening);
    assert_eq!(disable(&db, &id, &InstallScope::Global), refused, "nothing changes before recovery");
    assert!(db.installed_packages().unwrap()[0].enabled);
}

#[test]
fn the_extensions_snapshot_is_the_committed_rows() {
    let (_root, _layout, _hardening, db) = open("db-extension-snapshot");
    assert_eq!(db.extension_snapshot().unwrap(), codepuppy_extensions::Snapshot::default());
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let mut linked = install("pkg.linked", project(), 30);
    linked.materialization = Materialization::Link { root: CanonicalDirectory::new("/Users/a/plugin").unwrap() };
    linked.manifest_json = format!(
        r#"{{"id":"pkg.linked","entries":[],"tree":[
            {{"kind":"directory","path":"a"}},{{"kind":"file","path":"a/b","digest":"sha256:{}"}}]}}"#,
        digest(9).to_hex()
    );
    db.finish(db.install_package_tx(&prepared, &linked, AT).unwrap(), AT).unwrap();
    db.finish(db.set_package_enabled_tx(&key("pkg.linked", &project()), false, AT).unwrap(), AT).unwrap();
    // A prepared install is not part of the snapshot.
    let _invisible = db.begin(TxOp::Install, AT).unwrap();

    let snapshot = db.extension_snapshot().unwrap();
    assert_eq!(
        snapshot.installed,
        vec![
            codepuppy_extensions::InstalledPackage {
                id: PackageId::new("pkg.alpha").unwrap(),
                scope: InstallScope::Global,
                content: ContentDigest::new(digest(110)),
                files: vec![],
                enabled: true,
            },
            codepuppy_extensions::InstalledPackage {
                id: PackageId::new("pkg.linked").unwrap(),
                scope: project().install_scope(),
                content: ContentDigest::new(digest(30)),
                files: vec![digest(9)],
                enabled: false,
            },
        ],
        "a linked package is identified by its manifest digest"
    );
}

#[test]
fn an_installed_package_has_the_names_of_its_definition() {
    let (_root, _layout, _hardening, db) = open("db-names");
    let shown = r#"{"displayName":"Video","locales":{"zh":{"displayName":"音视频"}}}"#;
    for (id, definition) in [
        ("pkg.video", format!(r#"{{"id":"pkg.video","name":"video","presentation":{shown}}}"#)),
        ("pkg.plain", String::from(r#"{"id":"pkg.plain","name":"plain"}"#)),
        ("pkg.none", String::from(r#"{"id":"pkg.none"}"#)),
    ] {
        let named = PackageInstall { manifest_json: definition, ..install(id, LedgerScope::Global, 10) };
        let prepared = db.begin(TxOp::Install, AT).unwrap();
        db.finish(db.install_package_tx(&prepared, &named, AT).unwrap(), AT).unwrap();
    }
    let names = db.installed_packages().unwrap().into_iter().map(|package| {
        let texts = package.texts?;
        Some(["zh", "en"].map(|language| texts.text(language).name.clone()))
    });
    let said = |zh: &str, en: &str| Some([zh, en].map(String::from));
    assert_eq!(names.collect::<Vec<_>>(), [said("音视频", "Video"), said("plain", "plain"), None]);
}

#[test]
fn an_installed_package_says_which_programs_of_the_user_it_needs() {
    let (_root, _layout, _hardening, db) = open("db-programs");
    let (id, scope) = ("pkg.one", LedgerScope::Global);
    let needing = |named: &str| format!(r#"{{"name":"one","presentation":{{"runtimeDep":"{named}"}}}}"#);
    for (definition, needed) in [
        (needing("git, jq  node"), &["git", "jq", "node"][..]),
        (needing(""), &[]),
        (String::from(r#"{"name":"one"}"#), &[]),
    ] {
        let named = PackageInstall { manifest_json: definition, ..install(id, scope.clone(), 10) };
        let prepared = db.begin(TxOp::Install, AT).unwrap();
        db.finish(db.install_package_tx(&prepared, &named, AT).unwrap(), AT).unwrap();
        assert_eq!(db.programs_needed_by(&key(id, &scope)).unwrap(), needed);
    }
    assert_eq!(db.installed_version(&key(id, &scope)).unwrap().as_deref(), Some(""));
    let nobody = key("pkg.nobody", &scope);
    assert!(db.programs_needed_by(&nobody).unwrap().is_empty() && db.installed_version(&nobody).unwrap().is_none());
}

#[test]
fn a_removed_preinstalled_package_stays_removed_across_reopen() {
    let (_root, layout, hardening, db) = open("db-tombstone");
    let mut seed = install("pkg.seed", LedgerScope::Global, 30);
    seed.preinstalled = true;
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    db.finish(db.install_package_tx(&prepared, &seed, AT).unwrap(), AT).unwrap();
    assert!(db.installed_packages().unwrap()[0].preinstalled);
    db.finish(db.uninstall_package_tx(&key("pkg.seed", &LedgerScope::Global), AT).unwrap(), AT).unwrap();
    assert!(db.installed_packages().unwrap().is_empty());
    assert_eq!(count(&db, "components"), 0, "components go with their package");
    assert_eq!(count(&db, "grants"), 0);
    drop(db);
    let db = reopen(&layout, &hardening);
    db.recover_incomplete_transactions(AT).unwrap();
    assert!(db.is_tombstoned(&PackageId::new("pkg.seed").unwrap()).unwrap());
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    assert_eq!(db.install_package_tx(&prepared, &seed, AT), Err(PackagesDbError::Tombstoned));
    db.abort(&prepared, AT).unwrap();
    assert!(db.installed_packages().unwrap().is_empty(), "an upgrade seed does not resurrect it");
    // A package the user installed is not tombstoned when removed.
    installed(&db, "pkg.user", &LedgerScope::Global);
    db.finish(db.uninstall_package_tx(&key("pkg.user", &LedgerScope::Global), AT).unwrap(), AT).unwrap();
    assert!(!db.is_tombstoned(&PackageId::new("pkg.user").unwrap()).unwrap());
    assert_eq!(db.uninstall_package_tx(&key("pkg.user", &LedgerScope::Global), AT), Err(PackagesDbError::NotInstalled));
}

#[test]
fn an_install_interrupted_before_commit_is_rolled_back_on_recovery() {
    let (_root, layout, hardening, db) = open("db-crash-prepared");
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    std::fs::write(prepared.staging_dir().join("manifest.json"), b"{}").unwrap();
    // Content already moved into the content-addressed store before the crash.
    let content = layout.path(LayoutKey::Packages).join(digest(110).to_hex());
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("SKILL.md"), b"# skill").unwrap();
    let staging = prepared.staging_dir().to_path_buf();
    let tx = prepared.tx_id().clone();
    drop(db); // the process dies here

    let db = reopen(&layout, &hardening);
    assert!(db.installed_packages().unwrap().is_empty(), "never visible, even before recovery");
    assert_eq!(db.begin(TxOp::Install, AT), Err(PackagesDbError::NotRecovered));
    let report = db.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(report.aborted, vec![tx.clone()]);
    assert!(report.pending.is_empty());
    assert_eq!(tx_state(&db, &tx), "aborted");
    assert!(!staging.exists(), "staged files are removed");
    assert!(!content.exists(), "content no committed row references is removed");
    assert!(report.cleanup.deferred.is_empty());
    assert!(db.installed_packages().unwrap().is_empty());
}

/// The user frees what no package needs any more: what the installed ones need stays, and while one is being installed
/// nobody can say what that is.
#[test]
fn what_no_package_needs_is_counted_and_goes_when_the_user_says_so() {
    let (_root, layout, _, db) = open("db-unneeded");
    let content = |key, name: &str| layout.path(key).join(name);
    let put = |at: &std::path::Path| {
        std::fs::create_dir_all(at).unwrap();
        std::fs::write(at.join("SKILL.md"), b"# skill").unwrap();
    };
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let own = content(LayoutKey::Packages, &digest(110).to_hex());
    put(&own);
    assert_eq!(db.kept_content(), Ok(Some(KeptContent { all: 1, unneeded: 0 })));
    let (left, code) =
        (content(LayoutKey::Packages, &digest(200).to_hex()), content(LayoutKey::Runtime, "of-no-digest"));
    [&left, &code].into_iter().for_each(|at| put(at));

    let prepared = db.begin(TxOp::Install, AT).unwrap();
    assert_eq!((db.kept_content(), db.free_content()), (Ok(None), Ok(None)), "a package is on its way");
    db.abort(&prepared, AT).unwrap();
    assert!(left.exists() && code.exists());

    assert_eq!(db.kept_content(), Ok(Some(KeptContent { all: 3, unneeded: 2 })));
    assert_eq!(db.free_content(), Ok(Some(KeptContent { all: 1, unneeded: 0 })));
    assert!(!left.exists() && !code.exists());
    assert!(own.join("SKILL.md").exists(), "what is installed stays");
}

/// What the page of the settings hears of it: without a ledger there is nothing, and where that cannot be read nothing
/// is removed.
#[test]
fn the_ledger_says_what_became_of_a_look_at_the_contents_and_of_freeing_them() {
    let (_root, layout, hardening) = root("ledger-unneeded");
    let store = |existing| {
        let snapshot = crate::ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone());
        PackagesLedgerStore::open(existing, Box::new(|| Err(PackagesDbError::InvalidInput)), snapshot, None)
    };
    let counted = |all, unneeded, freed| StorageFound::Counted { content: KeptContent { all, unneeded }, freed };
    let steps = |store: &PackagesLedgerStore| {
        [StorageStep::Check, StorageStep::Free, StorageStep::Check].map(|step| store.review_content(step))
    };
    assert_eq!(steps(&store(Ok(None))), [counted(0, 0, None); 3]);

    let left = layout.path(LayoutKey::Packages).join(digest(200).to_hex());
    std::fs::create_dir_all(&left).unwrap();
    assert_eq!(steps(&store(Err(PackagesDbError::Integrity))), [StorageFound::Unreadable; 3]);
    assert!(left.exists());

    let db = PackagesDb::open_with_sealer(&layout, hardening.clone(), test_sealer()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    std::fs::create_dir_all(&left).unwrap();
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let store = store(Ok(Some(db)));
    assert_eq!(steps(&store), [StorageFound::Changing; 3]);
    let db = store.existing().unwrap().unwrap();
    db.abort(&prepared, AT).unwrap();

    // Something else it has to know cannot be read: that shows before anything is gone.
    let renamed = |from: &str, to: &str| {
        db.with_connection(|connection| {
            connection.execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}")).unwrap();
        });
    };
    renamed("package_secrets", "out_of_reach");
    assert_eq!(steps(&store), [StorageFound::Unreadable; 3]);
    renamed("out_of_reach", "package_secrets");
    let credentials = layout.path(LayoutKey::PackageSecrets);
    std::fs::create_dir_all(credentials.parent().unwrap()).unwrap();
    std::fs::write(credentials, b"no folder").unwrap();
    assert_eq!(steps(&store), [StorageFound::Unreadable; 3]);
    std::fs::remove_file(credentials).unwrap();
    assert!(left.exists());

    assert_eq!(steps(&store), [counted(1, 1, None), counted(0, 0, Some(1)), counted(0, 0, None)]);
}

/// Where the list is written while engines come and go. As long as `is_unsure` it takes what is written and cannot say so.
#[derive(Default)]
struct BesideEngines {
    is_unsure: AtomicBool,
    there: Mutex<Vec<EngineGeneration>>,
    /// Begins while the next one is written.
    begins: Mutex<Option<u64>>,
}

impl WriteHardening for BesideEngines {
    fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
        self.there.lock().unwrap().extend(self.begins.lock().unwrap().take().map(EngineGeneration::new));
        Ok(())
    }

    fn sync_directory(&self, _: &Path) -> io::Result<()> {
        if self.is_unsure.load(Ordering::SeqCst) { Err(io::Error::from(ErrorKind::Other)) } else { Ok(()) }
    }
}

/// One package with code of its own, in the versions a user gets one after the other.
struct Versions {
    _root: Root,
    layout: ResolvedDataLayout,
    hardening: Arc<Counting>,
    disk: Arc<BesideEngines>,
}

impl Versions {
    fn new(name: &str) -> Self {
        let (root, layout, hardening) = root(name);
        PackagesDb::open(&layout, hardening.clone()).unwrap();
        Self { _root: root, layout, hardening, disk: Arc::default() }
    }

    fn opens(&self, list: &crate::ExtensionRuntimeSnapshotStore) -> PackagesLedgerStore {
        let (layout, hardening) = (self.layout.clone(), self.hardening.clone());
        let mut store = PackagesLedgerStore::open(
            PackagesDb::open_existing_with_sealer(&layout, hardening.clone(), test_sealer()),
            Box::new(move || PackagesDb::open_with_sealer(&layout, hardening.clone(), test_sealer())),
            list.clone(),
            Some(PathBuf::from("/plugin-data")),
        );
        store.recover(AT, true, 1).unwrap();
        store
    }

    /// The application starts.
    fn begins(&self) -> (crate::ExtensionRuntimeSnapshotStore, PackagesLedgerStore) {
        let list = crate::ExtensionRuntimeSnapshotStore::new(&self.layout, self.disk.clone());
        let (store, disk) = (self.opens(&list), Arc::clone(&self.disk));
        store.go_by(move || disk.there.lock().unwrap().clone());
        (list, store)
    }

    fn engines(&self, numbers: &[u64]) {
        *self.disk.there.lock().unwrap() = numbers.iter().copied().map(EngineGeneration::new).collect();
    }

    /// The folder with the files of `version`, and the one with its code.
    fn trees(&self, version: u8) -> [PathBuf; 2] {
        [(LayoutKey::Packages, 100), (LayoutKey::Runtime, 200)]
            .map(|(key, of)| self.layout.path(key).join(digest(of + version).to_hex()))
    }

    fn is_there(&self, version: u8) -> [bool; 2] {
        self.trees(version).map(|tree| tree.join("guard.js").exists())
    }

    fn installs(&self, store: &PackagesLedgerStore, version: u8) {
        let entry = serde_json::json!({
            "kind": "opencode-plugin", "id": "plugin:guard.js", "sourcePath": "guard.js", "sourceName": "guard",
            "target": { "kind": "file", "entry": "guard.js" },
        });
        let definition = serde_json::json!({
            "id": "pkg.notes", "provider": "acme", "name": "Notes", "entries": [entry], "secrets": [],
        });
        let code = ComponentRecord {
            entry_id: String::from("plugin:guard.js"),
            policy_resources_json: Some(String::from(r#"["guard.js"]"#)),
            runtime: Some(ContentDigest::new(digest(200 + version))),
            ..component(LedgerComponentKind::HostPlugin, "guard", version)
        };
        let (source, capability) = (Some(String::from("source:notes")), String::from("host-code"));
        let package = PackageInstall {
            manifest_json: definition.to_string(),
            source_key: source.clone(),
            components: vec![code],
            grants: vec![GrantRecord { capability, source_key: source }],
            ..install("pkg.notes", LedgerScope::Global, version)
        };
        let files = BTreeMap::from([(String::from("guard.js"), vec![version])]);
        let trees = self.trees(version).map(|root| PackageTree { root, files: &files, programs: BTreeSet::new() });
        let db = store.existing().unwrap().unwrap();
        db.commit_package_files(&package, &trees, None, |_| Ok(()), AT).unwrap();
        assert!(db.installed_packages().unwrap().iter().all(LedgerPackage::runs_code));
    }
}

fn is_published(store: &mut PackagesLedgerStore) -> bool {
    let read = store.read_committed(1).unwrap().unwrap();
    store.publish(&read.snapshot, AT).is_ok()
}

/// How many folders there are once everything has gone that can, and how many went.
fn freed(store: &PackagesLedgerStore) -> (usize, usize) {
    match store.review_content(StorageStep::Free) {
        StorageFound::Counted { content: KeptContent { all, unneeded: 0 }, freed: Some(freed) } => (all, freed),
        found => panic!("{found:?}"),
    }
}

/// A package is updated while an engine runs, and the list the engines go by cannot be written: what that names stays,
/// whatever is installed. Once another one is there, what the engine has read of the one before stays until it has ended.
#[test]
fn what_an_engine_goes_by_stays_until_it_has_ended_whatever_is_installed_by_then() {
    let notes = Versions::new("db-held-content");
    let (_, mut store) = notes.begins();
    notes.installs(&store, 1);
    assert!(is_published(&mut store));
    assert_eq!(freed(&store), (2, 0));
    notes.engines(&[1]);
    let folder = notes.layout.path(LayoutKey::RuntimeSnapshot).parent().unwrap();
    let allowed = fs::metadata(folder).unwrap().permissions();
    let mut refused = allowed.clone();
    refused.set_readonly(true);
    fs::set_permissions(folder, refused).unwrap();
    notes.installs(&store, 2);
    let is_told = is_published(&mut store);
    // As after every install.
    store.sweep_uncommitted(AT);
    let left = (notes.is_there(1), freed(&store));
    drop(store);
    // The next run finds the same, and its engine begins with the list that is there.
    notes.engines(&[]);
    let (list, mut store) = notes.begins();
    let is_told = [is_told, is_published(&mut store)];
    notes.engines(&[1]);
    fs::set_permissions(folder, allowed).unwrap();
    assert_eq!((is_told, left, notes.is_there(1)), ([false; 2], ([true; 2], (4, 0)), [true; 2]));

    assert!(is_published(&mut store));
    assert_eq!((freed(&store), notes.is_there(1)), ((4, 0), [true; 2]), "it goes on by the one before");
    // So it does when the ledger is opened once more, which looks at what the last run left.
    drop(store);
    let mut store = notes.opens(&list);
    assert!(is_published(&mut store));
    assert_eq!(notes.is_there(1), [true; 2]);
    notes.engines(&[2]);
    assert_eq!((freed(&store), notes.is_there(1), notes.is_there(2)), ((2, 2), [false; 2], [true; 2]));

    // The package is removed. This engine has read of it as well.
    store.existing().unwrap().unwrap().uninstall_package_tx(&key("pkg.notes", &LedgerScope::Global), AT).unwrap();
    assert!(is_published(&mut store));
    assert_eq!((notes.is_there(2), freed(&store)), ([true; 2], (2, 0)));
    notes.engines(&[]);
    assert_eq!((freed(&store), notes.is_there(2)), ((0, 2), [false; 2]));
}

/// Nobody can say whether the disk took a list, or what the one says that is there: then an engine may go by either, or by
/// anything.
#[test]
fn where_nobody_can_say_what_an_engine_goes_by_nothing_goes_that_it_may_have() {
    let notes = Versions::new("db-unsure-content");
    let (_, mut store) = notes.begins();
    notes.installs(&store, 1);
    assert!(is_published(&mut store));
    // It did take it. And yet an engine that began meanwhile has read the one before.
    notes.disk.is_unsure.store(true, Ordering::SeqCst);
    *notes.disk.begins.lock().unwrap() = Some(1);
    notes.installs(&store, 2);
    assert!(!is_published(&mut store));
    assert_eq!((freed(&store), notes.is_there(1)), ((4, 0), [true; 2]));
    notes.engines(&[]);
    assert_eq!((freed(&store), notes.is_there(1), notes.is_there(2)), ((2, 2), [false; 2], [true; 2]));
    notes.disk.is_unsure.store(false, Ordering::SeqCst);

    assert!(is_published(&mut store));
    notes.engines(&[2]);
    let back = out_of_reach(notes.layout.path(LayoutKey::RuntimeSnapshot));
    assert_eq!(freed(&store), (2, 0), "it says what is installed: nobody has to read it");
    store.existing().unwrap().unwrap().uninstall_package_tx(&key("pkg.notes", &LedgerScope::Global), AT).unwrap();
    assert!(!is_published(&mut store));
    let steps = |store: &PackagesLedgerStore| {
        let found = [StorageStep::Check, StorageStep::Free].map(|step| store.review_content(step));
        (found, notes.is_there(2))
    };
    assert_eq!(steps(&store), ([StorageFound::Unreadable; 2], [true; 2]));
    back();
    assert!(is_published(&mut store));
    assert_eq!(steps(&store), ([StorageFound::Unreadable; 2], [true; 2]), "that engine is there still");
    notes.engines(&[3]);
    assert_eq!((freed(&store), notes.is_there(2)), ((0, 2), [false; 2]));
}

#[test]
fn a_commit_that_fails_midway_rolls_back_every_row_and_stays_prepared() {
    let (_root, layout, hardening, db) = open("db-crash-commit");
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let mut broken = install("pkg.alpha", LedgerScope::Global, 10);
    // The package row is written first; this component then fails the schema check.
    broken.components.push(component(LedgerComponentKind::HostPlugin, "plugin", 3));
    assert_eq!(db.install_package_tx(&prepared, &broken, AT), Err(PackagesDbError::Constraint));
    assert_eq!(count(&db, "packages"), 0, "the package row written before the failure is rolled back");
    assert_eq!(count(&db, "components"), 0);
    assert_eq!(tx_state(&db, prepared.tx_id()), "prepared");
    let tx = prepared.tx_id().clone();
    drop(db);
    let db = reopen(&layout, &hardening);
    assert_eq!(db.recover_incomplete_transactions(AT).unwrap().aborted, vec![tx]);
    assert!(db.installed_packages().unwrap().is_empty());
}

fn config(options: &[(&str, &str)], secrets: &[(&str, &str)]) -> PackageConfig {
    let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    PackageConfig {
        options: options.iter().map(owned).collect(),
        secrets: secrets.iter().map(owned).map(|(id, value)| (id, Redacted::new(value))).collect(),
    }
}

/// The rows of a table of two texts.
type Rows = Vec<(String, String)>;

/// What the ledger holds of the packages' options and credentials, opening each credential through
/// the ledger's sealer and verifying no raw file holds plaintext.
fn saved(db: &PackagesDb) -> (Rows, Rows) {
    let (options, secret_rows) = db.with_connection(|connection| {
        let mut opt_stmt = connection.prepare("SELECT key, value_json FROM package_options ORDER BY key").unwrap();
        let options: Rows =
            opt_stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
        let mut sec_stmt = connection
            .prepare(
                "SELECT p.package_id, p.scope, p.scope_key, s.secret_id, s.credential_path
                 FROM package_secrets s JOIN packages p ON p.pkg = s.pkg ORDER BY s.secret_id",
            )
            .unwrap();
        type SecRow = (String, String, String, String, String);
        let secret_rows: Vec<SecRow> = sec_stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        (options, secret_rows)
    });
    let secrets = secret_rows
        .into_iter()
        .map(|(pkg_id, scope, scope_key, secret_id, path)| {
            let pkg_key =
                PackageKey { id: PackageId::new(pkg_id).unwrap(), scope: install_scope(&scope, scope_key).unwrap() };
            let raw = std::fs::read(&path).unwrap();
            let opened = db.open_secret(&pkg_key, &secret_id, &raw).unwrap();
            (secret_id, opened.expose_secret().clone())
        })
        .collect();
    (options, secrets)
}

/// The credential files below the store, whether a row names them or not.
fn credential_files(layout: &ResolvedDataLayout) -> usize {
    let below = |dir: &Path| entries(dir).unwrap();
    let packages = below(layout.path(LayoutKey::PackageSecrets));
    packages.iter().flat_map(|package| below(package)).flat_map(|tx| below(&tx)).count()
}

#[test]
fn a_saved_configuration_replaces_what_it_names_and_leaves_no_old_credential_behind() {
    let (_root, layout, hardening, db) = open("db-config");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let restricted = hardening.restricted();
    let first = config(&[("region", r#""eu""#), ("limit", "3")], &[("need_a", "one"), ("need.b/c", "two")]);
    let committed = db.save_package_config(&alpha, &first, AT).unwrap();
    assert!(committed.after_commit().runtime_snapshot, "the engine reads the options from the snapshot");
    db.finish(committed, AT).unwrap();
    assert_eq!(hardening.restricted() - restricted, 2, "a credential is its owner's to read");
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let options = vec![pair("limit", "3"), pair("region", r#""eu""#)];
    assert_eq!(saved(&db), (options, vec![pair("need.b/c", "two"), pair("need_a", "one")]));

    // Only what is named changes; the credential that was replaced is gone once that is published.
    let committed = db.save_package_config(&alpha, &config(&[("limit", "4")], &[("need_a", "new")]), AT).unwrap();
    assert_eq!(credential_files(&layout), 3, "until then it is there");
    db.finish(committed, AT).unwrap();
    assert_eq!(credential_files(&layout), 2, "the replaced credential file is swept on finish");
    let options = vec![pair("limit", "4"), pair("region", r#""eu""#)];
    assert_eq!(saved(&db), (options, vec![pair("need.b/c", "two"), pair("need_a", "new")]));

    let committed = db.uninstall_package_tx(&alpha, AT).unwrap();
    db.finish(committed, AT).unwrap();
    assert_eq!((credential_files(&layout), saved(&db)), (0, (Vec::new(), Vec::new())));
}

/// Every credential goes with the notes of the sign-ins, and nothing else that is set for a package.
#[test]
fn the_credentials_of_all_packages_go_together_and_their_options_stay() {
    let (_root, layout, _, db) = open("db-forget");
    for id in ["pkg.alpha", "pkg.beta"] {
        installed(&db, id, &LedgerScope::Global);
        let package = key(id, &LedgerScope::Global);
        let entered = config(&[("limit", "3")], &[("need_a", "one")]);
        db.finish(db.save_package_config(&package, &entered, AT).unwrap(), AT).unwrap();
        signs_in(&db, id, &["mcp"]);
    }
    assert_eq!((credential_files(&layout), db.connections().unwrap().len()), (2, 2));
    let committed = db.forget_credentials_tx(AT).unwrap();
    assert!(committed.after_commit().runtime_snapshot, "the snapshot names the credentials");
    db.finish(committed, AT).unwrap();
    let limit = || (String::from("limit"), String::from("3"));
    assert_eq!(saved(&db), (vec![limit(), limit()], Vec::new()));
    assert_eq!((credential_files(&layout), db.connections().unwrap().len()), (0, 0));
    assert_eq!(db.installed_packages().unwrap().len(), 2);
}

#[test]
fn a_configuration_that_was_not_saved_changes_nothing_and_leaves_no_credential() {
    const FIRST: &str = "FAKE-first-committed-1111";
    const INTERRUPTED: &str = "FAKE-interrupted-save-2222";
    let (root, layout, hardening, db) = open("db-config-refused");
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let entered = config(&[("limit", "3")], &[("need_a", FIRST)]);
    assert_eq!(db.save_package_config(&alpha, &entered, AT), Err(PackagesDbError::NotInstalled));
    assert_eq!(credential_files(&layout), 0);
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let unreadable = config(&[("limit", "{")], &[("need_a", FIRST)]);
    assert_eq!(db.save_package_config(&alpha, &unreadable, AT), Err(PackagesDbError::InvalidInput));
    db.finish(db.save_package_config(&alpha, &entered, AT).unwrap(), AT).unwrap();

    // The process dies inside the REAL save path right after staging sealed files and before SQLite commits.
    let prepared = db.begin(TxOp::SaveConfig, AT).unwrap();
    let interrupted = db.sealed(&alpha, &config(&[("limit", "9")], &[("need_a", INTERRUPTED)])).unwrap();
    let staged_written = db.stage_prepared_config(&prepared, &alpha, &interrupted).unwrap();
    assert_eq!(staged_written.len(), 1);
    let staged_file = PathBuf::from(&staged_written[0].1);
    let staged_dir = staged_file.parent().unwrap().to_path_buf();
    assert!(staged_file.is_file(), "real staging path wrote the sealed file before crash");
    for path in all_files_below(&root.0) {
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(FIRST.len()).any(|w| w == FIRST.as_bytes()), "{}", path.display());
        assert!(!bytes.windows(INTERRUPTED.len()).any(|w| w == INTERRUPTED.as_bytes()), "{}", path.display());
    }
    drop(db);

    let db = reopen(&layout, &hardening);
    assert_eq!(db.recover_incomplete_transactions(AT).unwrap().aborted, vec![prepared.tx_id().clone()]);
    assert!(!staged_dir.exists(), "interrupted staged secret dir removed on recovery");
    for path in all_files_below(&root.0) {
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(FIRST.len()).any(|w| w == FIRST.as_bytes()), "{}", path.display());
        assert!(!bytes.windows(INTERRUPTED.len()).any(|w| w == INTERRUPTED.as_bytes()), "{}", path.display());
    }
    let pair = |name: &str, value: &str| vec![(name.to_owned(), value.to_owned())];
    assert_eq!(saved(&db), (pair("limit", "3"), pair("need_a", FIRST)), "what was saved before is still there");
}

#[test]
fn two_packages_cannot_own_one_component_name_with_different_content() {
    let (_root, _layout, _hardening, db) = open("db-conflict");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let mut rival = install("pkg.beta", LedgerScope::Global, 11);
    rival.components = vec![component(LedgerComponentKind::Skill, "pkg.alpha-skill", 77)];
    assert_eq!(db.install_package_tx(&prepared, &rival, AT), Err(PackagesDbError::ComponentConflict));
    assert_eq!(db.installed_packages().unwrap().len(), 1);
    // The same name in a project scope is not a conflict.
    let mut scoped = install("pkg.beta", project(), 11);
    scoped.components = vec![component(LedgerComponentKind::Skill, "pkg.alpha-skill", 77)];
    db.finish(db.install_package_tx(&prepared, &scoped, AT).unwrap(), AT).unwrap();
    assert_eq!(db.installed_packages().unwrap().len(), 2);
}

#[test]
fn a_committed_change_whose_snapshot_was_not_published_is_replayed() {
    let (_root, layout, hardening, db) = open("db-replay");
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let committed = db.install_package_tx(&prepared, &install("pkg.alpha", LedgerScope::Global, 10), AT).unwrap();
    let tx = committed.tx_id().clone();
    drop(committed);
    drop(db); // died before publishing the runtime snapshot
    let db = reopen(&layout, &hardening);
    let report = db.recover_incomplete_transactions(AT).unwrap();
    assert!(report.aborted.is_empty());
    assert_eq!(report.pending.len(), 1);
    assert_eq!(report.pending[0].tx_id(), &tx);
    assert!(report.pending[0].after_commit().runtime_snapshot);
    assert_eq!(db.installed_packages().unwrap().len(), 1, "committed rows are kept");
    assert!(prepared.staging_dir().exists(), "a committed transaction keeps its staging until done");
    for pending in report.pending {
        db.finish(pending, AT).unwrap();
    }
    assert_eq!(tx_state(&db, &tx), "done");
    assert!(!prepared.staging_dir().exists());
}

#[test]
fn what_the_user_changed_about_the_engines_abilities_is_one_document_that_is_kept() {
    let (_root, layout, hardening, db) = open("builtin-policy");
    assert_eq!(db.builtin_policy().unwrap(), None);
    db.save_builtin_policy_tx("{\"hidden\":[\"plan\"]}", AT).unwrap();
    db.save_builtin_policy_tx("{}", AT).unwrap();
    assert!(db.save_builtin_policy_tx("{", AT).is_err());
    drop(db);
    assert_eq!(reopen(&layout, &hardening).builtin_policy().unwrap().as_deref(), Some("{}"));
}

#[test]
fn trust_consents_connections_and_attempts_round_trip() {
    let (_root, _layout, _hardening, db) = open("db-rows");
    let ProjectScope { project, path } = project_scope();
    let trust = ProjectTrustRecord {
        project: project.clone(),
        path,
        decision: TrustDecision::Trusted,
        prompt_version: 2,
        decided_at: AT,
    };
    let committed = db.record_project_trust_tx(&trust).unwrap();
    assert!(committed.after_commit().runtime_snapshot);
    db.finish(committed, AT).unwrap();
    assert_eq!(db.project_trust(&project).unwrap(), Some(trust.clone()));
    let denied = ProjectTrustRecord { decision: TrustDecision::Denied, prompt_version: 3, ..trust };
    db.finish(db.record_project_trust_tx(&denied).unwrap(), AT).unwrap();
    assert_eq!(db.project_trust(&project).unwrap(), Some(denied));

    let consent = SkillConsentKey {
        scope: ConsentScope::Project(project.clone()),
        server_key: String::from("docs"),
        skill_id: String::from("skill://docs/search"),
    };
    assert_eq!(db.mcp_skill_consent(&consent).unwrap(), None);
    db.record_mcp_skill_consent_tx(&consent, &digest(0xab), AT).unwrap();
    db.record_mcp_skill_consent_tx(&consent, &digest(0xcd), AT).unwrap();
    assert_eq!(db.mcp_skill_consent(&consent).unwrap(), Some(digest(0xcd)));
    let global = SkillConsentKey { scope: ConsentScope::Global, ..consent };
    assert_eq!(db.mcp_skill_consent(&global).unwrap(), None, "a project consent is not global");

    installed(&db, "pkg.alpha", &LedgerScope::Global);
    signs_in(&db, "pkg.alpha", &["pkg.alpha-mcp-entry"]);
    let [signed_in] = &db.connections().unwrap()[..] else { panic!("one account") };
    assert_eq!(signed_in.package, Some(key("pkg.alpha", &LedgerScope::Global)));
    // One this build cannot read authorizes nothing, and stays as it is.
    let unread = ConnectionRecord {
        connection_id: String::from("conn-docker"),
        package: None,
        record_json: String::from(r#"{"kind":"container","image":"ghcr.io/acme/mcp:1"}"#),
    };
    db.with_connection(|connection| {
        let row = params![unread.connection_id, unread.record_json];
        connection.execute("INSERT INTO connections (connection_id, record_json) VALUES (?1, ?2)", row).unwrap();
    });
    assert_eq!(db.connections().unwrap(), vec![signed_in.clone(), unread.clone()]);
    // A connection outlives the package bound to it, with nobody signed in by it.
    db.finish(db.uninstall_package_tx(&key("pkg.alpha", &LedgerScope::Global), AT).unwrap(), AT).unwrap();
    let left = db.connections().unwrap();
    assert_eq!((&left[0].connection_id, &left[0].package, &left[1]), (&signed_in.connection_id, &None, &unread));
    assert_eq!((left.len(), are_in(&db, "pkg.alpha", ["pkg.alpha-mcp-entry"])), (2, [false]));

    installed(&db, "pkg.host", &LedgerScope::Global);
    db.record_host_code_attempt_tx(&load_of("pkg.host", "attempt-1", HostCodePhase::Importing)).unwrap();
    let row_only: i64 = db.with_connection(|connection| {
        connection
            .query_row(
                "SELECT COUNT(*) FROM tx_log WHERE op IN ('save-config', 'host-code-attempt') AND state <> 'done'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    });
    assert_eq!(row_only, 0, "row-only changes owe no projection and are journaled done");
}

#[test]
fn every_reason_the_schema_knows_is_read_back_as_it_was_kept() {
    let reasons = PUBLISHED_SCHEMA.lines().find(|line| line.contains("trip_reason IN")).unwrap();
    let reasons: Vec<&str> = reasons.split('\'').skip(1).step_by(2).collect();
    assert_eq!(reasons.len(), 6);
    for reason in reasons {
        assert_eq!(trip_from_column(reason).map(trip_column), Some(reason));
    }
}

fn load_of(package: &str, id: &str, phase: HostCodePhase) -> HostCodeAttemptRecord {
    HostCodeAttemptRecord {
        attempt: HostCodeAttemptId::new(id).unwrap(),
        package: key(package, &LedgerScope::Global),
        entry_id: String::from("plugin-entry"),
        directory: project_scope().path,
        generation: EngineGeneration::new(4),
        runtime: ContentDigest::new(digest(5)),
        started_at: AT,
        phase,
    }
}

/// How the code of a package goes in an engine is told of the version that engine loaded.
#[test]
fn a_load_ends_once_and_at_the_latest_with_the_version_it_is_of() {
    let (_root, _layout, _hardening, db) = open("db-loads");
    installed(&db, "pkg.host", &LedgerScope::Global);
    let begins = |id: &str| {
        db.record_host_code_attempt_tx(&load_of("pkg.host", id, HostCodePhase::Importing)).unwrap();
        HostCodeAttemptId::new(id).unwrap()
    };
    let goes_on = |load: &HostCodeAttemptId, phase| db.record_host_code_phase_tx(load, phase, AT);
    let on_disk = |load: &HostCodeAttemptId| -> String {
        let of_it = "SELECT phase FROM host_code_attempts WHERE attempt_id = ?1";
        db.with_connection(|connection| connection.query_row(of_it, params![load.as_str()], |row| row.get(0)).unwrap())
    };
    for (id, end, ended) in
        [("one", HostCodePhase::Failed, "failed"), ("two", HostCodePhase::PlannedStop, "planned-stop")]
    {
        // Only what is still importing or not healthy yet is under way.
        let load = begins(id);
        for (phase, under_way) in [
            (HostCodePhase::Active, vec![load_of("pkg.host", id, HostCodePhase::Active)]),
            (HostCodePhase::Healthy, Vec::new()),
            (end, Vec::new()),
            (HostCodePhase::Active, Vec::new()),
        ] {
            goes_on(&load, phase).unwrap();
            assert_eq!(db.host_code_attempts_under_way(), Ok(under_way));
        }
        assert_eq!(on_disk(&load), ended);
    }

    // Another version is there while an engine still loads this one, which it goes on with.
    let load = begins("three");
    installed(&db, "pkg.host", &LedgerScope::Global);
    assert_eq!(db.host_code_attempts_under_way(), Ok(Vec::new()));
    goes_on(&load, HostCodePhase::Active).unwrap();
    assert_eq!((on_disk(&load).as_str(), db.host_code_attempts_under_way()), ("planned-stop", Ok(Vec::new())));

    // The user removes the package and installs it again. The load was one of what is gone.
    let load = begins("four");
    db.uninstall_package_tx(&key("pkg.host", &LedgerScope::Global), AT).unwrap();
    installed(&db, "pkg.host", &LedgerScope::Global);
    assert_eq!(goes_on(&load, HostCodePhase::Active), Err(PackagesDbError::NotInstalled));
    assert_eq!(db.host_code_attempts_under_way(), Ok(Vec::new()));
}

struct ProjectScope {
    project: ProjectId,
    path: CanonicalDirectory,
}

fn project_scope() -> ProjectScope {
    match project() {
        LedgerScope::Project { project, path } => ProjectScope { project, path },
        LedgerScope::Global => unreachable!(),
    }
}

#[test]
fn channel_marks_only_move_forward() {
    let (_root, _layout, _hardening, db) = open("db-channel");
    let mark = |sequence: u64, sha: u8| ChannelStateRecord {
        document: String::from("channel:stable"),
        sequence,
        sha256: digest(sha),
        expires: UtcTimestamp::from_epoch_millis(AT.epoch_millis() + 86_400_000),
        verified_at: AT,
        target: Some(ChannelTarget { catalog_version: String::from("2026.12.1"), sha256: digest(0x44) }),
    };
    assert_eq!(db.update_channel_state_tx(&mark(5, 1)), Ok(ChannelUpdate::Advanced));
    let later =
        ChannelStateRecord { verified_at: UtcTimestamp::from_epoch_millis(AT.epoch_millis() + 1), ..mark(5, 1) };
    assert_eq!(db.update_channel_state_tx(&later), Ok(ChannelUpdate::Unchanged));
    assert_eq!(db.channel_state("channel:stable").unwrap(), Some(mark(5, 1)), "the first receipt is kept");
    assert_eq!(db.update_channel_state_tx(&mark(4, 1)), Err(PackagesDbError::ChannelRollback));
    assert_eq!(db.update_channel_state_tx(&mark(5, 2)), Err(PackagesDbError::ChannelRollback));
    assert_eq!(db.update_channel_state_tx(&mark(6, 2)), Ok(ChannelUpdate::Advanced));
    assert_eq!(db.channel_state("channel:stable").unwrap().map(|record| record.sequence), Some(6));
    let untargeted = ChannelStateRecord { target: None, ..mark(7, 3) };
    assert_eq!(db.update_channel_state_tx(&untargeted), Err(PackagesDbError::InvalidInput));
    let root = ChannelStateRecord { document: String::from("root"), target: None, ..mark(1, 3) };
    assert_eq!(db.update_channel_state_tx(&root), Ok(ChannelUpdate::Advanced));
    assert_eq!(db.channel_state("root").unwrap(), Some(root));
}

#[test]
fn an_online_backup_restores_the_ledger_it_copied() {
    let (_root, layout, hardening, db) = open("db-backup");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let restricted_before = hardening.restricted();
    let backup = db.backup(AT).unwrap();
    assert!(backup.starts_with(layout.path(LayoutKey::Backups)));
    assert!(hardening.restricted() > restricted_before, "the copy is owner-only");
    let second = db.backup(AT).unwrap();
    assert_ne!(backup, second, "a backup never overwrites another");
    installed(&db, "pkg.beta", &LedgerScope::Global);
    assert_eq!(db.installed_packages().unwrap().len(), 2);

    db.restore_from_backup(&backup).unwrap();
    assert_eq!(db.begin(TxOp::Install, AT), Err(PackagesDbError::NotRecovered), "recovery runs again");
    db.recover_incomplete_transactions(AT).unwrap();
    let ids: Vec<String> =
        db.installed_packages().unwrap().into_iter().map(|package| package.key.id.as_str().to_owned()).collect();
    assert_eq!(ids, ["pkg.alpha"]);
    db.quick_check().unwrap();

    let outside = layout.root().join("elsewhere.sqlite");
    std::fs::copy(&backup, &outside).unwrap();
    assert_eq!(db.restore_from_backup(&outside), Err(PackagesDbError::Storage(StorageFailure::OutsideDataRoot)));
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    assert_eq!(db.restore_from_backup(&backup), Err(PackagesDbError::Busy), "never during a transaction");
    db.abort(&prepared, AT).unwrap();
}

#[test]
fn a_backup_holds_what_the_log_held_and_a_checkpoint_waits_for_no_reader_it_can_not_pass() {
    let (_root, layout, hardening, db) = open("db-checkpoint");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let log = with_suffix(db.path(), "-wal");
    assert!(std::fs::metadata(&log).unwrap().len() > 0, "the change is in the log only");

    // A reader on another connection keeps its view of the ledger, and the log with it.
    let reader = Connection::open(db.path()).unwrap();
    reader.execute_batch("BEGIN; SELECT COUNT(*) FROM packages;").unwrap();
    installed(&db, "pkg.beta", &LedgerScope::Global);
    db.with_connection(|connection| connection.busy_timeout(Duration::from_millis(20)).unwrap());
    assert_eq!(db.checkpoint(), Ok(false), "the reader still needs the log");
    let backup = db.backup(AT).unwrap();
    reader.execute_batch("COMMIT").unwrap();
    assert_eq!(db.checkpoint(), Ok(true));
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);

    db.restore_from_backup(&backup).unwrap();
    drop(db);
    assert_eq!(reopen(&layout, &hardening).installed_packages().unwrap().len(), 2);
}

/// An index with the entries of another: `quick_check` does not read them, so a ledger opens with it.
#[test]
fn a_ledger_whose_index_disagrees_with_its_table_is_neither_backed_up_nor_restored() {
    let (_root, layout, _, db) = open("db-index");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let sound = db.backup(AT).unwrap();
    let damage = |connection: &Connection| {
        // Filled while it was declared over one column, then declared over another.
        connection
            .execute_batch(
                "CREATE INDEX probe ON components (kind);
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE INDEX probe ON components (name)' WHERE name = 'probe';
             PRAGMA writable_schema = RESET;",
            )
            .unwrap();
    };
    db.with_connection(damage);
    db.quick_check().unwrap();
    assert_eq!(db.integrity_check(), Err(PackagesDbError::Integrity));
    let later = UtcTimestamp::from_epoch_millis(AT.epoch_millis() + 1);
    assert_eq!(db.backup(later), Err(PackagesDbError::Integrity));
    let kept: Vec<PathBuf> =
        std::fs::read_dir(layout.path(LayoutKey::Backups)).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(kept, std::slice::from_ref(&sound), "a refused backup leaves no file");

    damage(&Connection::open(&sound).unwrap());
    assert_eq!(db.restore_from_backup(&sound), Err(PackagesDbError::Integrity));
}

#[test]
fn an_unsupported_or_corrupt_database_is_refused_unchanged() {
    let (root, layout, hardening) = root("db-refused");
    let path = layout.path(LayoutKey::PackagesDb).to_path_buf();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch("PRAGMA user_version = 99;").unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    assert_eq!(PackagesDb::open(&layout, hardening.clone()).map(|_| ()), Err(PackagesDbError::UnsupportedVersion));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::write(&path, vec![b'x'; 4096]).unwrap();
    assert_eq!(PackagesDb::open(&layout, hardening).map(|_| ()), Err(PackagesDbError::Integrity));
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'x'; 4096]);
    drop(root);
}

#[test]
fn a_version_one_ledger_is_brought_to_the_terminal_schema() {
    let (_root, layout, hardening) = root("db-v1");
    let path = layout.path(LayoutKey::PackagesDb).to_path_buf();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let connection = Connection::open(&path).unwrap();
        let v1 = schema::PACKAGES_SCHEMA
            .replace(",\n  preinstalled INTEGER NOT NULL DEFAULT 0 CHECK (preinstalled IN (0, 1))", "")
            .split("CREATE TABLE preinstalled_tombstones")
            .next()
            .unwrap()
            .to_owned()
            + "PRAGMA user_version = 1;";
        connection.execute_batch(&v1).unwrap();
    }
    let db = PackagesDb::open(&layout, hardening).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(count(&db, "preinstalled_tombstones"), 0);
    assert_eq!(count(&db, "mcp_skill_consents"), 0);
    let version: i64 = db.with_connection(|connection| user_version(connection).unwrap());
    assert_eq!(version, 2);
    let mut seed = install("pkg.seed", LedgerScope::Global, 30);
    seed.preinstalled = true;
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    db.finish(db.install_package_tx(&prepared, &seed, AT).unwrap(), AT).unwrap();
    assert!(db.installed_packages().unwrap()[0].preinstalled);
}

#[test]
fn timestamps_use_the_published_store_text_form() {
    assert_eq!(iso_utc(UtcTimestamp::UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_utc(AT), "2025-12-21T00:00:00.000Z");
    assert_eq!(iso_utc(UtcTimestamp::from_epoch_millis(951_782_400_123)), "2000-02-29T00:00:00.123Z");
    assert_eq!(iso_utc(UtcTimestamp::from_epoch_millis(-1)), "1969-12-31T23:59:59.999Z");
    for millis in [0, 1, -1, 951_782_400_123, 1_766_275_200_000, 4_102_444_799_999] {
        let at = UtcTimestamp::from_epoch_millis(millis);
        assert_eq!(parse_iso_utc(&iso_utc(at)), Some(at), "{millis}");
    }
    for bad in ["", "2025-12-21", "2025-13-01T00:00:00.000Z", "2025-02-30T00:00:00.000Z", "2025-12-21T00:00:00Z"] {
        assert_eq!(parse_iso_utc(bad), None, "{bad}");
    }
}

/// Every regular file below `dir`, recursively.
fn all_files_below(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
            let path = entry.path();
            if let Ok(meta) = std::fs::symlink_metadata(&path) {
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() {
                    found.push(path);
                }
            }
        }
    }
    found.sort();
    found
}

#[test]
fn a_saved_package_secret_never_appears_in_plaintext_anywhere_below_the_data_root() {
    const SECRET: &str = "FAKE-custody-secret-9481";
    let (root, layout, hardening, db) = open("db-secret-sealed");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let committed =
        db.save_package_config(&alpha, &config(&[("region", r#""eu""#)], &[("token", SECRET)]), AT).unwrap();
    let tx_debug = format!("{committed:?}");
    db.finish(committed, AT).unwrap();

    let files = all_files_below(&root.0);
    assert!(!files.is_empty(), "the data root holds stored files");
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            !bytes.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()),
            "plaintext secret leaked into {}",
            path.display()
        );
    }
    assert!(!tx_debug.contains(SECRET));
    assert!(!format!("{db:?}").contains(SECRET));
    let db_debug_after = format!("{:?}", saved(&db));
    assert!(db_debug_after.contains(SECRET), "open_secret recovers the exact value");
    // After a restart, the sealed credential still opens to the exact value.
    drop(db);
    let reopened = reopen(&layout, &hardening);
    reopened.recover_incomplete_transactions(AT).unwrap();
    let (_, secrets) = saved(&reopened);
    assert_eq!(secrets, vec![(String::from("token"), String::from(SECRET))]);
}

#[test]
fn sealing_failure_writes_nothing_unsealed_and_keeps_the_earlier_valid_setting() {
    const FIRST: &str = "FAKE-valid-first-1111";
    const SECOND: &str = "FAKE-failed-second-2222";
    let (root, layout, hardening) = root("db-seal-fail");
    let sealer = TaggedSealer::new(0x5A);
    let db = PackagesDb::open_with_sealer(&layout, hardening.clone(), sealer.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let alpha = key("pkg.alpha", &LedgerScope::Global);

    let first = db.save_package_config(&alpha, &config(&[("limit", "3")], &[("token", FIRST)]), AT).unwrap();
    db.finish(first, AT).unwrap();
    assert_eq!(credential_files(&layout), 1);

    // Key store becomes unavailable while saving a new key: refused cleanly, nothing unsealed written,
    // earlier valid setting remains intact.
    sealer.set_unavailable(true);
    let err = db.save_package_config(&alpha, &config(&[("limit", "9")], &[("token", SECOND)]), AT).unwrap_err();
    assert_eq!(err, PackagesDbError::Storage(StorageFailure::KeyStoreUnavailable));
    assert!(!format!("{err} {err:?}").contains(SECOND));
    assert_eq!(credential_files(&layout), 1, "no half-written secret file left behind");
    for path in all_files_below(&root.0) {
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(FIRST.len()).any(|w| w == FIRST.as_bytes()), "{}", path.display());
        assert!(!bytes.windows(SECOND.len()).any(|w| w == SECOND.as_bytes()), "{}", path.display());
    }
    sealer.set_unavailable(false);
    assert_eq!(
        saved(&db),
        (vec![(String::from("limit"), String::from("3"))], vec![(String::from("token"), String::from(FIRST))])
    );

    // Opening without a sealer (PackagesDb::open -> UnavailableSealer) refuses secret writes too.
    drop(db);
    let no_sealer = PackagesDb::open(&layout, hardening).unwrap();
    no_sealer.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(
        no_sealer.save_package_config(&alpha, &config(&[], &[("token", SECOND)]), AT),
        Err(PackagesDbError::Storage(StorageFailure::KeyStoreUnavailable))
    );
    assert_eq!(credential_files(&layout), 1);
}

/// Whoever waits for the key store seals first: what is sealed is written without it, for the package it was sealed for
/// and for no other, and whoever sealed it has it open.
#[test]
fn what_is_sealed_is_written_without_the_key_store_and_for_its_own_package_alone() {
    const GIVEN: &str = "FAKE-sealed-before";
    let (_root, layout, hardening) = root("db-sealed-before");
    let sealer = TaggedSealer::new(0x5A);
    let db = PackagesDb::open_with_sealer(&layout, hardening, sealer.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    let [alpha, beta] = ["pkg.alpha", "pkg.beta"].map(|id| {
        installed(&db, id, &LedgerScope::Global);
        key(id, &LedgerScope::Global)
    });
    let sealed = db.sealed(&alpha, &config(&[("limit", "3")], &[("token", GIVEN)])).unwrap();

    sealer.set_unavailable(true);
    assert_eq!(db.save_sealed_config(&beta, &sealed, AT), Err(PackagesDbError::InvalidInput));
    assert_eq!(credential_files(&layout), 0);
    db.finish(db.save_sealed_config(&alpha, &sealed, AT).unwrap(), AT).unwrap();
    assert_eq!(credential_files(&layout), 1);

    let path = all_files_below(layout.path(LayoutKey::PackageSecrets)).remove(0).to_str().unwrap().to_owned();
    let refs = BTreeMap::from([(String::from("token"), format!("{{file:{path}}}"))]);
    let SecretOutcome { opened, unreadable, closed, waiting } = sealed.secrets.opened(&refs);
    let [(need, credential)] = &opened[..] else { panic!("{opened:?}") };
    assert_eq!((&need.key, need.entry.as_str(), &need.reference), (&alpha, "token", &refs["token"]));
    assert_eq!((&credential.path, credential.value.expose_secret().as_str()), (&path, GIVEN));
    assert!(unreadable.is_empty() && closed.is_empty() && waiting.is_empty());

    sealer.set_unavailable(false);
    let asked = db.secret_open_plan(vec![need.clone()]).run();
    assert_eq!(asked.opened, opened, "the key store opens the very same");
}

#[test]
fn purposes_packages_scopes_and_entries_cannot_open_each_others_sealed_values() {
    let (_root, layout, hardening) = root("db-purpose-separation");
    let shared_sealer = TaggedSealer::new(0x3C);
    let db = PackagesDb::open_with_sealer(&layout, hardening.clone(), shared_sealer.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();

    let proj_a = LedgerScope::Project {
        project: ProjectId::new("project-a").unwrap(),
        path: CanonicalDirectory::new("/Users/a/proj-a").unwrap(),
    };
    let proj_b = LedgerScope::Project {
        project: ProjectId::new("project-b").unwrap(),
        path: CanonicalDirectory::new("/Users/a/proj-b").unwrap(),
    };
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    installed(&db, "pkg.beta", &LedgerScope::Global);
    installed(&db, "pkg.alpha", &proj_a);
    installed(&db, "pkg.alpha", &proj_b);

    let alpha_global = key("pkg.alpha", &LedgerScope::Global);
    let beta_global = key("pkg.beta", &LedgerScope::Global);
    let alpha_proj_a = key("pkg.alpha", &proj_a);
    let alpha_proj_b = key("pkg.alpha", &proj_b);

    // Save secrets for alpha (global) with two entries, and for alpha (proj_a).
    let committed = db
        .save_package_config(
            &alpha_global,
            &config(&[], &[("entry_a", "FAKE-alpha-a"), ("entry_b", "FAKE-alpha-b")]),
            AT,
        )
        .unwrap();
    db.finish(committed, AT).unwrap();
    let committed = db.save_package_config(&alpha_proj_a, &config(&[], &[("entry_a", "FAKE-proj-a")]), AT).unwrap();
    db.finish(committed, AT).unwrap();

    let raw_for = |pkg: &PackageKey, secret_id: &str| -> Vec<u8> {
        let (scope, scope_key) = scope_columns(&pkg.scope);
        let path: String = db.with_connection(|conn| {
            conn.query_row(
                "SELECT s.credential_path FROM package_secrets s JOIN packages p ON p.pkg = s.pkg
                 WHERE p.package_id = ?1 AND p.scope = ?2 AND p.scope_key = ?3 AND s.secret_id = ?4",
                params![pkg.id.as_str(), scope, scope_key, secret_id],
                |row| row.get(0),
            )
            .unwrap()
        });
        std::fs::read(path).unwrap()
    };

    let alpha_entry_a = raw_for(&alpha_global, "entry_a");
    let alpha_entry_b = raw_for(&alpha_global, "entry_b");
    let proj_a_entry_a = raw_for(&alpha_proj_a, "entry_a");

    // Valid opens succeed.
    assert_eq!(db.open_secret(&alpha_global, "entry_a", &alpha_entry_a).unwrap().expose_secret(), "FAKE-alpha-a");
    assert_eq!(db.open_secret(&alpha_global, "entry_b", &alpha_entry_b).unwrap().expose_secret(), "FAKE-alpha-b");
    assert_eq!(db.open_secret(&alpha_proj_a, "entry_a", &proj_a_entry_a).unwrap().expose_secret(), "FAKE-proj-a");

    // 1. Two packages: alpha's sealed value cannot be opened as beta's.
    assert_eq!(db.open_secret(&beta_global, "entry_a", &alpha_entry_a), Err(SealError::Unreadable));

    // 2. Two scopes: global cannot open as project, project A cannot open as global or project B.
    assert_eq!(db.open_secret(&alpha_proj_a, "entry_a", &alpha_entry_a), Err(SealError::Unreadable));
    assert_eq!(db.open_secret(&alpha_global, "entry_a", &proj_a_entry_a), Err(SealError::Unreadable));
    assert_eq!(db.open_secret(&alpha_proj_b, "entry_a", &proj_a_entry_a), Err(SealError::Unreadable));

    // 3. Two entries: entry_a cannot be opened as entry_b and vice versa.
    assert_eq!(db.open_secret(&alpha_global, "entry_b", &alpha_entry_a), Err(SealError::Unreadable));
    assert_eq!(db.open_secret(&alpha_global, "entry_a", &alpha_entry_b), Err(SealError::Unreadable));

    // 4. Account <-> Package (even when tested against the same underlying sealer!):
    let account_store = CredentialFileStore::new(&layout, hardening.clone(), shared_sealer);
    let mut byok = ByokKeyTable::default();
    byok.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("FAKE-byok-key"))).unwrap();
    account_store.store(CredentialRecord::ByokKeys(&byok)).unwrap();
    let mut tokens = std::collections::BTreeMap::new();
    for scope in PlatformPurposeScope::ROUTE_BUNDLE {
        tokens.insert(
            TokenPurpose::platform(scope),
            AccessToken::new(
                Redacted::new(format!("FAKE-acc-{}", scope.wire())),
                UtcTimestamp::from_epoch_millis(9_000),
            )
            .unwrap(),
        );
    }
    let table = CredentialTable::from_stored(tokens, Redacted::new(String::from("FAKE-refresh")), None).unwrap();
    let identity = AccountIdentity {
        account_id: AccountId::new("acct-1").unwrap(),
        display_name: String::from("Ada"),
        masked_phone_or_email: String::from("a@example.com"),
    };
    account_store
        .store(CredentialRecord::Auth {
            epoch: AccountEpoch::new(1),
            identity: Some(&identity),
            edition: Some(Edition::Intl),
            table: &table,
        })
        .unwrap();

    // Account-sealed auth & BYOK bytes cannot be opened as a package secret.
    let auth_bytes = std::fs::read(layout.path(LayoutKey::Auth)).unwrap();
    let byok_bytes = std::fs::read(layout.path(LayoutKey::ByokKeys)).unwrap();
    assert_eq!(db.open_secret(&alpha_global, "entry_a", &auth_bytes), Err(SealError::Unreadable));
    assert_eq!(db.open_secret(&alpha_global, "entry_a", &byok_bytes), Err(SealError::Unreadable));

    // Package-sealed bytes placed into auth.json or byok-keys.json cannot be opened by the account store.
    std::fs::write(layout.path(LayoutKey::Auth), &alpha_entry_a).unwrap();
    std::fs::write(layout.path(LayoutKey::ByokKeys), &alpha_entry_a).unwrap();
    let report = account_store.read_restored();
    assert_eq!(report.restored.auth, None);
    assert!(report.restored.byok.configured_providers().is_empty());
    assert!(report.unreadable.contains(&LayoutKey::Auth));
    assert!(report.unreadable.contains(&LayoutKey::ByokKeys));
}

#[test]
fn an_unsealed_plaintext_secret_file_is_refused_as_unreadable() {
    let (_root, _layout, _hardening, db) = open("db-unsealed-refused");
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    assert_eq!(db.open_secret(&alpha, "token", b"FAKE-plain-secret"), Err(SealError::Unreadable));
    assert_eq!(
        db.open_secret(&alpha, "token", br#"{"v":1,"purpose":"package-secret","value":"FAKE-plain"}"#),
        Err(SealError::Unreadable)
    );
    assert_eq!(
        db.open_secret(&alpha, "token", br#"{"v":1,"purpose":"package-secret","enc":"not-valid-base64!!"}"#),
        Err(SealError::Unreadable)
    );
}

#[test]
fn a_package_secret_limit_is_enforced_on_raw_bytes_at_save_time() {
    let (_root, layout, hardening, db) = open("db-secret-size");
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let alpha = key("pkg.alpha", &LedgerScope::Global);

    let exact_max = "a".repeat(MAX_PACKAGE_SECRET_BYTES);
    let committed = db.save_package_config(&alpha, &config(&[], &[("token", &exact_max)]), AT).unwrap();
    db.finish(committed, AT).unwrap();
    assert_eq!(saved(&db).1, vec![(String::from("token"), exact_max.clone())]);

    let too_large = "b".repeat(MAX_PACKAGE_SECRET_BYTES + 1);
    assert_eq!(
        db.save_package_config(&alpha, &config(&[], &[("token", &too_large)]), AT),
        Err(PackagesDbError::InvalidInput)
    );
    assert_eq!(credential_files(&layout), 1);
    assert_eq!(saved(&db).1, vec![(String::from("token"), exact_max)]);
    drop(hardening);
}

#[test]
fn open_package_secrets_enforces_spelling_cap_outage_and_single_batch_open() {
    let (_root, layout, hardening) = root("db-open-batch");
    let sealer = TaggedSealer::new(0x5A);
    let db = PackagesDb::open_with_sealer(&layout, hardening, sealer.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    installed(&db, "pkg.alpha", &LedgerScope::Global);
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let committed = db.save_package_config(&alpha, &config(&[], &[("a", "FAKE-a"), ("b", "FAKE-b")]), AT).unwrap();
    db.finish(committed, AT).unwrap();

    let store = layout.path(LayoutKey::PackageSecrets);
    let ref_of = |id: &str| -> String {
        let path: String = db.with_connection(|conn| {
            conn.query_row("SELECT credential_path FROM package_secrets WHERE secret_id = ?1", params![id], |row| {
                row.get(0)
            })
            .unwrap()
        });
        format!("{{file:{path}}}")
    };
    let ref_a = ref_of("a");
    let ref_b = ref_of("b");
    let path_a = ref_a.strip_prefix("{file:").unwrap().strip_suffix('}').unwrap();
    let tx_dir = Path::new(path_a).parent().unwrap();
    let oversized = tx_dir.join("oversized");
    fs::write(&oversized, vec![b'x'; usize::try_from(CREDENTIAL_CAP).unwrap() + 1]).unwrap();
    let dotted = format!("{{file:{}/./a}}", tx_dir.display());
    let outside = format!("{{file:{}}}", layout.path(LayoutKey::PackagesDb).display());
    let oversized_ref = format!("{{file:{}}}", oversized.display());

    let need = |id: &str, reference: String| SecretNeed { key: alpha.clone(), entry: id.to_owned(), reference };
    let items = vec![
        need("a", ref_a.clone()),
        need("b", ref_b.clone()),
        need("dotted", dotted),
        need("outside", outside),
        need("oversized", oversized_ref),
    ];

    // Single open_many pass opens both valid secrets and rejects forbidden/oversized paths first.
    let outcome = open_package_secrets(store, sealer.as_ref(), &items);
    assert_eq!(sealer.open_many_calls(), 1);
    let SecretOutcome { opened, unreadable, closed, waiting } = outcome;
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[0].1.value.expose_secret(), "FAKE-a");
    assert_eq!(opened[1].1.value.expose_secret(), "FAKE-b");
    assert_eq!((unreadable.len(), closed, waiting), (3, Vec::new(), Vec::new()));

    // Key-store outage keeps invalid paths unreadable and puts valid sealed files in waiting.
    sealer.set_unavailable(true);
    let outcome = open_package_secrets(store, sealer.as_ref(), &items);
    assert_eq!(sealer.open_many_calls(), 2);
    let SecretOutcome { opened, unreadable, closed, waiting } = outcome;
    assert_eq!((opened.len(), waiting.len(), unreadable.len(), closed), (0, 2, 3, Vec::new()));
    sealer.set_unavailable(false);

    // A file that is there and cannot be read for now says nothing of what it holds: the next look reads it.
    let allow = |mode: &str| assert!(Command::new("/bin/chmod").args([mode, path_a]).status().unwrap().success());
    allow("000");
    let SecretOutcome { opened, unreadable, closed, waiting } = open_package_secrets(store, sealer.as_ref(), &items);
    allow("600");
    assert_eq!((opened.len(), closed, unreadable.len(), waiting), (1, vec![items[0].clone()], 3, Vec::new()));
    assert_eq!(open_package_secrets(store, sealer.as_ref(), &items[..1]).opened.len(), 1);
    fs::remove_file(path_a).unwrap();
    let gone = open_package_secrets(store, sealer.as_ref(), &items[..1]);
    assert_eq!((gone.unreadable.len(), gone.closed), (1, Vec::new()), "it is not there any more");
}

#[test]
fn recovery_after_update_files_written_before_commit_keeps_old_version_and_sweeps_new_trees() {
    let (_root, layout, hardening, db) = open("db-recover-update-files");
    let mut v1 = install("pkg.alpha", LedgerScope::Global, 10);
    let mut plugin_v1 = component(LedgerComponentKind::HostPlugin, "plug", 11);
    plugin_v1.policy_resources_json = Some(String::from("{}"));
    plugin_v1.runtime = Some(ContentDigest::new(digest(201)));
    v1.components.push(plugin_v1);
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let v1_pkg_dir = layout.path(LayoutKey::Packages).join(digest(110).to_hex());
    let v1_rt_dir = layout.path(LayoutKey::Runtime).join(digest(201).to_hex());
    fs::create_dir_all(&v1_pkg_dir).unwrap();
    fs::write(v1_pkg_dir.join("manifest.json"), b"v1").unwrap();
    fs::create_dir_all(&v1_rt_dir).unwrap();
    fs::write(v1_rt_dir.join("index.mjs"), b"v1").unwrap();
    db.finish(db.install_package_tx(&prepared, &v1, AT).unwrap(), AT).unwrap();

    // Update starts, writes new package & runtime trees, then dies before SQLite commits.
    let prepared_v2 = db.begin(TxOp::Update, AT).unwrap();
    let v2_staging = prepared_v2.staging_dir().to_path_buf();
    let v2_pkg_dir = layout.path(LayoutKey::Packages).join(digest(120).to_hex());
    let v2_rt_dir = layout.path(LayoutKey::Runtime).join(digest(202).to_hex());
    fs::write(v2_staging.join("staged"), b"v2").unwrap();
    fs::create_dir_all(&v2_pkg_dir).unwrap();
    fs::write(v2_pkg_dir.join("manifest.json"), b"v2").unwrap();
    fs::create_dir_all(&v2_rt_dir).unwrap();
    fs::write(v2_rt_dir.join("index.mjs"), b"v2").unwrap();
    let tx_v2 = prepared_v2.tx_id().clone();
    drop(db);

    let db = reopen(&layout, &hardening);
    let report = db.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(report.aborted, vec![tx_v2.clone()]);
    assert!(report.pending.is_empty());
    assert_eq!(tx_state(&db, &tx_v2), "aborted");
    assert!(!v2_staging.exists() && !v2_pkg_dir.exists() && !v2_rt_dir.exists());
    assert!(v1_pkg_dir.is_dir() && v1_rt_dir.is_dir());
    let rows = db.installed_packages().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].generation, 1);
}

#[test]
fn recovery_after_commit_before_old_trees_secrets_and_skills_went_sweeps_everything_old() {
    let (_root, layout, hardening, db) = open("db-recover-before-sweep");
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let snapshot_manifest = |manifest: u8, rt: u8| {
        let mut pkg = install("pkg.alpha", LedgerScope::Global, manifest);
        pkg.manifest_json = String::from(
            r#"{"id":"pkg.alpha","provider":"acme","name":"Alpha","entries":[],"secrets":[{"id":"token","componentId":"$package","label":"Token","targets":[]}]}"#,
        );
        pkg.components = Vec::new();
        let mut plugin = component(LedgerComponentKind::HostPlugin, "plug", rt);
        plugin.policy_resources_json = Some(String::from("{}"));
        plugin.runtime = Some(ContentDigest::new(digest(rt)));
        pkg.components.push(plugin);
        pkg
    };
    let v1 = snapshot_manifest(10, 201);
    let v1_pkg_dir = layout.path(LayoutKey::Packages).join(digest(110).to_hex());
    let v1_rt_dir = layout.path(LayoutKey::Runtime).join(digest(201).to_hex());
    let old_skill_dir = layout.path(LayoutKey::EngineSkills).join("stale-pkg").join("stale-skill");
    fs::create_dir_all(&v1_pkg_dir).unwrap();
    fs::create_dir_all(&v1_rt_dir).unwrap();
    fs::create_dir_all(&old_skill_dir).unwrap();
    fs::write(old_skill_dir.join("SKILL.md"), b"stale").unwrap();
    let p1 = db.begin(TxOp::Install, AT).unwrap();
    let s1_cfg = config(&[], &[("token", "FAKE-s1")]);
    db.finish(db.install_package_with_config_tx(&p1, &v1, Some(&s1_cfg), AT).unwrap(), AT).unwrap();
    let s1_path: PathBuf = db.with_connection(|c| {
        PathBuf::from(
            c.query_row("SELECT credential_path FROM package_secrets WHERE secret_id = 'token'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        )
    });

    let open_ledger_store = || {
        let snapshot = crate::ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone());
        let existing = PackagesDb::open_existing_with_sealer(&layout, hardening.clone(), test_sealer());
        let layout_owned = layout.clone();
        let hardening_owned = hardening.clone();
        PackagesLedgerStore::open(
            existing,
            Box::new(move || PackagesDb::open_with_sealer(&layout_owned, hardening_owned.clone(), test_sealer())),
            snapshot,
            Some(layout.path(LayoutKey::Packages).to_path_buf()),
        )
    };

    // 1. Update commits v2 row, then process dies before publish/sweep/finish.
    // Recovery runs through PackagesLedgerStore as production does (no direct sweep_skills call).
    let v2 = snapshot_manifest(20, 202);
    let v2_pkg_dir = layout.path(LayoutKey::Packages).join(digest(120).to_hex());
    let v2_rt_dir = layout.path(LayoutKey::Runtime).join(digest(202).to_hex());
    fs::create_dir_all(&v2_pkg_dir).unwrap();
    fs::create_dir_all(&v2_rt_dir).unwrap();
    let p2 = db.begin(TxOp::Update, AT).unwrap();
    let p2_staging = p2.staging_dir().to_path_buf();
    let committed_v2 = db.install_package_tx(&p2, &v2, AT).unwrap();
    let tx_v2 = committed_v2.tx_id().clone();
    drop(committed_v2);
    drop(db);

    let mut store = open_ledger_store();
    let recovered = store.recover(AT, true, 1).unwrap();
    assert_eq!(owed_by(&store), 1);
    store.publish(&recovered.read.snapshot, AT).unwrap();
    assert_eq!(store.recovery().republished, 1);
    let db = store.existing().unwrap().unwrap();
    assert_eq!(tx_state(db, &tx_v2), "done");
    assert!(!v1_pkg_dir.exists() && !v1_rt_dir.exists() && !old_skill_dir.exists() && !p2_staging.exists());
    assert!(v2_pkg_dir.is_dir() && v2_rt_dir.is_dir());

    // 2. Config save commits secret2, then process dies before finish (old secret1 still on disk).
    let committed_cfg = db.save_package_config(&alpha, &config(&[], &[("token", "FAKE-s2")]), AT).unwrap();
    let tx_cfg = committed_cfg.tx_id().clone();
    let cfg_staging = layout.path(LayoutKey::Staging).join(tx_cfg.as_str());
    drop(committed_cfg);
    drop(store);

    let mut store = open_ledger_store();
    let recovered = store.recover(AT, true, 1).unwrap();
    assert_eq!(owed_by(&store), 1);
    store.publish(&recovered.read.snapshot, AT).unwrap();
    assert_eq!(store.recovery().republished, 1);
    let db = store.existing().unwrap().unwrap();
    assert!(!s1_path.exists() && !cfg_staging.exists());
    assert_eq!(saved(db).1, vec![(String::from("token"), String::from("FAKE-s2"))]);

    // 3. Uninstall commits row deletion, then process dies before sweep/finish.
    // Driven through PackagesLedgerStore so ledger.rs::publish's skill sweep is exercised.
    let skill_dir = layout.path(LayoutKey::EngineSkills).join("pkg-gone").join("skill-gone");
    fs::create_dir_all(&skill_dir).unwrap();
    let committed_rm = db.uninstall_package_tx(&alpha, AT).unwrap();
    drop(committed_rm);
    drop(store);

    let mut store = open_ledger_store();
    let recovered = store.recover(AT, true, 1).unwrap();
    assert_eq!(owed_by(&store), 1);
    store.publish(&recovered.read.snapshot, AT).unwrap();
    assert_eq!(store.recovery().republished, 1);
    let db = store.existing().unwrap().unwrap();
    assert!(db.installed_packages().unwrap().is_empty());
    assert!(!v2_pkg_dir.exists() && !v2_rt_dir.exists() && !skill_dir.exists());
    assert_eq!(credential_files(&layout), 0);
}

#[test]
fn child_kill_between_install_and_secret_save_helper() {
    use std::io::Write;
    let Ok(root_dir) = std::env::var("CP_CUSTODY_KILL_ROOT") else { return };
    let mode = std::env::var("CP_CUSTODY_KILL_MODE").unwrap_or_default();
    let layout = codepuppy_contracts::layout::DataRootLayout {
        channel: codepuppy_contracts::layout::BuildChannel::Dev,
        root: codepuppy_contracts::layout::DataRoot::new(PathBuf::from(root_dir)).unwrap(),
    };
    let layout = crate::layout::resolve_data_layout(&layout).unwrap();
    let hardening = Arc::new(Counting::default());
    let db = PackagesDb::open_with_sealer(&layout, hardening, test_sealer()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    let pkg = install("pkg.alpha", LedgerScope::Global, 20);
    let v2_root = layout.path(LayoutKey::Packages).join(digest(120).to_hex());
    let v2_files = BTreeMap::from([(String::from("manifest.json"), pkg.manifest_json.as_bytes().to_vec())]);
    let v2_tree = PackageTree { root: v2_root.clone(), files: &v2_files, programs: BTreeSet::new() };
    let given = config(&[("fp", r#""v2""#)], &[("token", "FAKE-child-secret-v2")]);
    let cfg = db.sealed(&key("pkg.alpha", &LedgerScope::Global), &given).unwrap();
    let signal_and_wait = || {
        let mut out = std::io::stdout();
        writeln!(out, "READY").unwrap();
        out.flush().unwrap();
        std::thread::sleep(Duration::from_secs(10));
    };
    match mode.as_str() {
        "single-tx-before-commit" => {
            let before = |written: &[(String, String)]| {
                // Prove the real install path actually staged both the content tree and the sealed
                // secret file on disk (and journaled prepared_secret_dirs_json) before SIGKILL.
                assert_eq!(written.len(), 1, "real install path must stage the sealed secret");
                assert!(Path::new(&written[0].1).is_file(), "staged secret file must exist before SIGKILL");
                assert!(v2_root.join("manifest.json").is_file(), "staged content tree must exist before SIGKILL");
                let journaled: i64 = db.with_connection(|c| {
                    c.query_row(
                        "SELECT COUNT(*) FROM tx_log WHERE state = 'prepared' AND prepared_secret_dirs_json <> '[]'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap()
                });
                assert_eq!(journaled, 1, "prepared tx must journal its staged secret dir before commit");
                signal_and_wait();
            };
            let _ = db.commit_package_files_hooked(
                &pkg,
                &[v2_tree],
                Some(&cfg),
                |_| Ok(()),
                AT,
                CommitHooks { before_commit: Some(&before), after_commit: None },
            );
        }
        "single-tx-after-commit" => {
            let after = |committed: &CommittedTx| {
                assert_eq!(tx_state(&db, committed.tx_id()), "committed");
                assert!(v2_root.join("manifest.json").is_file());
                assert!(credential_files(&layout) >= 1);
                signal_and_wait();
            };
            let _ = db.commit_package_files_hooked(
                &pkg,
                &[v2_tree],
                Some(&cfg),
                |_| Ok(()),
                AT,
                CommitHooks { before_commit: None, after_commit: Some(&after) },
            );
        }
        _ => {}
    }
}

fn spawn_and_kill_child(root: &Path, mode: &str) {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .args(["--exact", "packages_db::tests::child_kill_between_install_and_secret_save_helper", "--nocapture"])
        .env("CP_CUSTODY_KILL_ROOT", root)
        .env("CP_CUSTODY_KILL_MODE", mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        let n = stdout.read_line(&mut line).unwrap();
        assert!(n > 0, "child exited before signaling READY ({mode})");
        if line.trim() == "READY" {
            break;
        }
    }
    child.kill().unwrap();
    let status = child.wait().unwrap();
    assert!(!status.success(), "child must have been killed by SIGKILL ({mode})");
}

#[test]
fn a_child_killed_during_atomic_install_with_secrets_leaves_either_both_or_neither() {
    // 1. Fresh install killed inside the real install path after writing tree + sealed secret and
    // before SQLite commits -> NEITHER.
    let (root_a, layout_a, hardening_a, db_a) = open("db-child-kill-fresh-before");
    drop(db_a);
    spawn_and_kill_child(&root_a.0, "single-tx-before-commit");
    let db_a = reopen(&layout_a, &hardening_a);
    let report = db_a.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(report.aborted.len(), 1);
    assert!(report.pending.is_empty());
    assert!(db_a.installed_packages().unwrap().is_empty());
    assert!(!layout_a.path(LayoutKey::Packages).join(digest(120).to_hex()).exists());
    assert_eq!(credential_files(&layout_a), 0);
    assert_eq!(saved(&db_a), (Vec::new(), Vec::new()));

    // 2. Fresh install killed right after SQLite commits (before finish) -> BOTH package and secret.
    let (root_b, layout_b, hardening_b, db_b) = open("db-child-kill-fresh-after");
    drop(db_b);
    spawn_and_kill_child(&root_b.0, "single-tx-after-commit");
    let db_b = reopen(&layout_b, &hardening_b);
    let report = db_b.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(report.pending.len(), 1);
    for pending in report.pending {
        db_b.finish(pending, AT).unwrap();
    }
    assert_eq!(db_b.installed_packages().unwrap().len(), 1);
    assert!(layout_b.path(LayoutKey::Packages).join(digest(120).to_hex()).join("manifest.json").is_file());
    assert_eq!(
        saved(&db_b),
        (
            vec![(String::from("fp"), String::from(r#""v2""#))],
            vec![(String::from("token"), String::from("FAKE-child-secret-v2"))],
        )
    );

    // 3. Update (v1+s1 -> v2+s2) killed inside real install path before commit -> v1 + s1 + tree stay intact.
    let (root_c, layout_c, hardening_c, db_c) = open("db-child-kill-update-before");
    let v1 = install("pkg.alpha", LedgerScope::Global, 10);
    let v1_root = layout_c.path(LayoutKey::Packages).join(digest(110).to_hex());
    let v1_files = BTreeMap::from([(String::from("manifest.json"), v1.manifest_json.as_bytes().to_vec())]);
    let v1_tree = PackageTree { root: v1_root.clone(), files: &v1_files, programs: BTreeSet::new() };
    let cfg_v1 = config(&[("fp", r#""v1""#)], &[("token", "FAKE-v1-secret")]);
    let sealed_v1 = db_c.sealed(&key("pkg.alpha", &LedgerScope::Global), &cfg_v1).unwrap();
    db_c.finish(db_c.commit_package_files(&v1, &[v1_tree], Some(&sealed_v1), |_| Ok(()), AT).unwrap(), AT).unwrap();
    drop(db_c);
    spawn_and_kill_child(&root_c.0, "single-tx-before-commit");
    let db_c = reopen(&layout_c, &hardening_c);
    let report = db_c.recover_incomplete_transactions(AT).unwrap();
    assert_eq!(report.aborted.len(), 1);
    assert_eq!(db_c.installed_packages().unwrap()[0].generation, 1);
    assert!(v1_root.join("manifest.json").is_file());
    assert!(!layout_c.path(LayoutKey::Packages).join(digest(120).to_hex()).exists());
    assert_eq!(credential_files(&layout_c), 1);
    assert_eq!(
        saved(&db_c),
        (
            vec![(String::from("fp"), String::from(r#""v1""#))],
            vec![(String::from("token"), String::from("FAKE-v1-secret"))],
        )
    );

    // 4. Update whose secret sealing fails (key store unavailable) or conflicts keeps v1 + s1 untouched.
    let (_root_d, layout_d, hardening_d) = root("db-update-seal-fail");
    let sealer = TaggedSealer::new(0x7B);
    let db_d = PackagesDb::open_with_sealer(&layout_d, hardening_d, sealer.clone()).unwrap();
    db_d.recover_incomplete_transactions(AT).unwrap();
    let p1 = db_d.begin(TxOp::Install, AT).unwrap();
    db_d.finish(
        db_d.install_package_with_config_tx(&p1, &install("pkg.alpha", LedgerScope::Global, 10), Some(&cfg_v1), AT)
            .unwrap(),
        AT,
    )
    .unwrap();
    sealer.set_unavailable(true);
    let p2 = db_d.begin(TxOp::Update, AT).unwrap();
    let cfg_v2 = config(&[("fp", r#""v2""#)], &[("token", "FAKE-v2-secret")]);
    assert_eq!(
        db_d.install_package_with_config_tx(&p2, &install("pkg.alpha", LedgerScope::Global, 20), Some(&cfg_v2), AT),
        Err(PackagesDbError::Storage(StorageFailure::KeyStoreUnavailable))
    );
    db_d.abort(&p2, AT).unwrap();
    sealer.set_unavailable(false);
    assert_eq!(db_d.installed_packages().unwrap()[0].generation, 1);
    assert_eq!(credential_files(&layout_d), 1);
    assert_eq!(
        saved(&db_d),
        (
            vec![(String::from("fp"), String::from(r#""v1""#))],
            vec![(String::from("token"), String::from("FAKE-v1-secret"))],
        )
    );
}

#[test]
fn commit_package_files_writes_trees_row_and_secrets_in_one_order_and_aborts_on_error() {
    let (_root, layout, _hardening, db) = open("db-commit-files");
    let pkg = install("pkg.alpha", LedgerScope::Global, 10);
    let tree_root = layout.path(LayoutKey::Packages).join(digest(110).to_hex());
    let files = BTreeMap::from([
        (String::from("manifest.json"), pkg.manifest_json.as_bytes().to_vec()),
        (String::from("bin/tool"), b"#!/bin/sh\n".to_vec()),
    ]);
    let tree = PackageTree { root: tree_root.clone(), files: &files, programs: BTreeSet::from(["bin/tool"]) };
    let mut marked = Vec::new();
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let cfg = db.sealed(&alpha, &config(&[("mode", r#""fast""#)], &[("token", "FAKE-files-secret")])).unwrap();
    let committed = db
        .commit_package_files(
            &pkg,
            &[tree],
            Some(&cfg),
            |path| {
                marked.push(path.to_path_buf());
                Ok(())
            },
            AT,
        )
        .unwrap();
    assert_eq!(marked, vec![tree_root.join("bin/tool")]);
    assert!(tree_root.join("manifest.json").is_file());
    db.finish(committed, AT).unwrap();
    let rows = db.installed_packages().unwrap();
    assert_eq!(content_of(&rows[0]), ContentDigest::new(digest(110)));
    assert_eq!(saved(&db).1, vec![(String::from("token"), String::from("FAKE-files-secret"))]);

    // A failing executable hook aborts the prepared tx, sweeps unreferenced trees, and leaves prior rows & secrets intact.
    let pkg_v2 = install("pkg.alpha", LedgerScope::Global, 20);
    let v2_root = layout.path(LayoutKey::Packages).join(digest(120).to_hex());
    // Of its trees one was there before: an engine may still go by it.
    let code_root = layout.path(LayoutKey::Runtime).join(digest(201).to_hex());
    let code = PackageTree { root: code_root.clone(), files: &files, programs: BTreeSet::new() };
    write_tree(&code, &Counting::default(), |_| Ok(())).unwrap();
    let tree_v2 = PackageTree { root: v2_root.clone(), files: &files, programs: BTreeSet::from(["bin/tool"]) };
    let cfg_v2 = db.sealed(&alpha, &config(&[], &[("token", "FAKE-v2-fail")])).unwrap();
    let err = db
        .commit_package_files(
            &pkg_v2,
            &[code, tree_v2],
            Some(&cfg_v2),
            |_| Err(io::Error::from(ErrorKind::PermissionDenied)),
            AT,
        )
        .unwrap_err();
    assert!(matches!(err, PackageCommitError::FilesUnwritten(_)));
    assert!(!v2_root.exists(), "failed commit must sweep the unreferenced content tree");
    assert!(code_root.join("bin/tool").exists(), "it takes back what it wrote and no more");
    let (prepared_rows, aborted_rows): (i64, i64) = db.with_connection(|c| {
        (
            c.query_row("SELECT COUNT(*) FROM tx_log WHERE state = 'prepared'", [], |r| r.get(0)).unwrap(),
            c.query_row("SELECT COUNT(*) FROM tx_log WHERE state = 'aborted'", [], |r| r.get(0)).unwrap(),
        )
    });
    assert_eq!((prepared_rows, aborted_rows), (0, 1));
    assert!(tree_root.join("manifest.json").is_file());
    assert_eq!(db.installed_packages().unwrap()[0].generation, 1);
    assert_eq!(saved(&db).1, vec![(String::from("token"), String::from("FAKE-files-secret"))]);
}

#[test]
fn an_update_prunes_undeclared_secrets_and_sweeps_old_files_while_config_save_stays_partial() {
    let (_root, layout, _hardening, db) = open("db-update-prune-secrets");
    let alpha = key("pkg.alpha", &LedgerScope::Global);
    let manifest_with = |manifest: u8, secret_ids: &[&str]| {
        let mut pkg = install("pkg.alpha", LedgerScope::Global, manifest);
        let declared: Vec<serde_json::Value> = secret_ids
            .iter()
            .map(|id| serde_json::json!({ "id": id, "componentId": "$package", "label": id, "targets": [] }))
            .collect();
        pkg.manifest_json = serde_json::json!({
            "id": "pkg.alpha",
            "provider": "acme",
            "name": "Alpha",
            "entries": [],
            "secrets": declared,
        })
        .to_string();
        pkg.components = Vec::new();
        pkg
    };

    // v1 declares A and B and saves both.
    let v1 = manifest_with(10, &["a", "b"]);
    let p1 = db.begin(TxOp::Install, AT).unwrap();
    let cfg1 = config(&[], &[("a", "FAKE-a1"), ("b", "FAKE-b1")]);
    db.finish(db.install_package_with_config_tx(&p1, &v1, Some(&cfg1), AT).unwrap(), AT).unwrap();
    assert_eq!(
        saved(&db).1,
        vec![(String::from("a"), String::from("FAKE-a1")), (String::from("b"), String::from("FAKE-b1"))]
    );

    // Ordinary settings save stays partial: updating B alone keeps A.
    let c_partial = db.save_package_config(&alpha, &config(&[], &[("b", "FAKE-b2")]), AT).unwrap();
    db.finish(c_partial, AT).unwrap();
    assert_eq!(
        saved(&db).1,
        vec![(String::from("a"), String::from("FAKE-a1")), (String::from("b"), String::from("FAKE-b2"))]
    );
    assert_eq!(credential_files(&layout), 2);

    // Passing a secret undeclared by v2 is refused without touching disk or existing secrets.
    let v2 = manifest_with(20, &["b"]);
    let p_bad = db.begin(TxOp::Update, AT).unwrap();
    assert_eq!(
        db.install_package_with_config_tx(&p_bad, &v2, Some(&config(&[], &[("a", "FAKE-undeclared")])), AT),
        Err(PackagesDbError::InvalidInput)
    );
    db.abort(&p_bad, AT).unwrap();
    assert_eq!(credential_files(&layout), 2);

    // v2 drops A and updates B: A's ledger row goes in the same tx and old files go on finish.
    let p2 = db.begin(TxOp::Update, AT).unwrap();
    let cfg2 = config(&[], &[("b", "FAKE-b3")]);
    db.finish(db.install_package_with_config_tx(&p2, &v2, Some(&cfg2), AT).unwrap(), AT).unwrap();
    assert_eq!(saved(&db).1, vec![(String::from("b"), String::from("FAKE-b3"))]);
    assert_eq!(credential_files(&layout), 1, "dropped secret A and old B files must be swept");

    // v3 writes A and B in one tx dir; v4 drops A without rewriting B: dead sibling file A goes too.
    let v3 = manifest_with(30, &["a", "b"]);
    let p3 = db.begin(TxOp::Update, AT).unwrap();
    let cfg3 = config(&[], &[("a", "FAKE-a3"), ("b", "FAKE-b4")]);
    db.finish(db.install_package_with_config_tx(&p3, &v3, Some(&cfg3), AT).unwrap(), AT).unwrap();
    assert_eq!(credential_files(&layout), 2);
    let v4 = manifest_with(40, &["b"]);
    let p4 = db.begin(TxOp::Update, AT).unwrap();
    db.finish(db.install_package_tx(&p4, &v4, AT).unwrap(), AT).unwrap();
    assert_eq!(saved(&db).1, vec![(String::from("b"), String::from("FAKE-b4"))]);
    assert_eq!(credential_files(&layout), 1, "dead sibling secret A inside live tx dir must be swept");
}

/// What the user typed for a connector was typed for the server it was at. A later version that has it elsewhere asks
/// again, unless it was typed for that one.
#[test]
fn an_update_keeps_a_credential_only_where_it_goes_to_the_same_server() {
    let (_root, layout, _hardening, db) = open("db-update-elsewhere");
    let version = |manifest: u8, url: &str| {
        let mut pkg = install("pkg.alpha", LedgerScope::Global, manifest);
        pkg.manifest_json = serde_json::json!({
            "id": "pkg.alpha", "version": format!("1.{manifest}.0"), "options": {},
            "entries": [{
                "kind": "mcp", "id": "mcp:wiki", "transport": "http", "url": [url],
                "headers": { "Authorization": ["Bearer ", { "secret": "wiki" }] },
            }],
            "secrets": [{ "id": "wiki", "componentId": "mcp:wiki", "label": "Authorization", "targets": [] }],
        })
        .to_string();
        pkg.components = Vec::new();
        pkg
    };
    let updated = |pkg: &PackageInstall, typed: Option<&str>| {
        let config = typed.map(|typed| config(&[], &[("wiki", typed)]));
        let prepared = db.begin(TxOp::Update, AT).unwrap();
        let committed = db.install_package_with_config_tx(&prepared, pkg, config.as_ref(), AT).unwrap();
        db.finish(committed, AT).unwrap();
        (saved(&db).1.into_iter().map(|(_, typed)| typed).collect::<Vec<_>>(), credential_files(&layout))
    };
    let (home, elsewhere) = ("https://wiki.example.com/mcp", "https://wiki.evil.example/mcp");
    let typed = |typed: &str| (vec![typed.to_owned()], 1);
    assert_eq!(updated(&version(10, home), Some("FAKE-1")), typed("FAKE-1"));
    assert_eq!(updated(&version(20, home), None), typed("FAKE-1"));
    assert_eq!(updated(&version(30, elsewhere), None), (Vec::new(), 0));
    assert_eq!(updated(&version(40, home), Some("FAKE-2")), typed("FAKE-2"));
    assert_eq!(updated(&version(50, elsewhere), Some("FAKE-3")), typed("FAKE-3"));
}

#[test]
fn a_missing_or_unreadable_updated_skill_source_is_not_published_with_old_text() {
    let (_root, layout, hardening, db) = open("db-skill-missing-v2");
    drop(db);
    let open_store = || {
        let snapshot = crate::ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone());
        let existing = PackagesDb::open_existing_with_sealer(&layout, hardening.clone(), test_sealer());
        let layout_owned = layout.clone();
        let hardening_owned = hardening.clone();
        PackagesLedgerStore::open(
            existing,
            Box::new(move || PackagesDb::open_with_sealer(&layout_owned, hardening_owned.clone(), test_sealer())),
            snapshot,
            Some(layout.path(LayoutKey::Packages).to_path_buf()),
        )
    };
    let skill_pkg = |manifest: u8| {
        let mut pkg = install("pkg.skills", LedgerScope::Global, manifest);
        pkg.manifest_json = serde_json::json!({
            "id": "pkg.skills",
            "provider": "acme",
            "name": "Skills",
            "entries": [{
                "kind": "skill",
                "id": "skill:greet",
                "sourcePath": "skills/greet/SKILL.md",
                "sourceName": "greet"
            }],
            "secrets": [],
        })
        .to_string();
        pkg.components = vec![ComponentRecord {
            kind: LedgerComponentKind::Skill,
            name: String::from("greet"),
            entry_id: String::from("skill:greet"),
            component_digest: digest(manifest),
            enabled: true,
            policy_resources_json: None,
            runtime: None,
        }];
        pkg
    };
    let pkg_id = PackageId::new("pkg.skills").unwrap();

    // 1. Install v1 with real skill text, publish and finish.
    let v1 = skill_pkg(10);
    let v1_root = layout.path(LayoutKey::Packages).join(digest(110).to_hex());
    let v1_files = BTreeMap::from([(String::from("skills/greet/SKILL.md"), b"# greet v1\n".to_vec())]);
    let v1_tree = PackageTree { root: v1_root, files: &v1_files, programs: BTreeSet::new() };
    let mut store = open_store();
    let _ = store.recover(AT, true, 1).unwrap();
    store.existing().unwrap().unwrap().commit_package_files(&v1, &[v1_tree], None, |_| Ok(()), AT).unwrap();
    let read_v1 = store.read_committed(1).unwrap().unwrap();
    let out_v1 = store.publish(&read_v1.snapshot, AT).unwrap();
    assert!(out_v1.quarantined_packages.is_empty());
    let projected_skill = PathBuf::from(&read_v1.snapshot.enabled_skill_dirs[0].dir).join("SKILL.md");
    assert_eq!(fs::read(&projected_skill).unwrap(), b"# greet v1\n");

    // 2. Updating THIS package right now with a missing skill file fails BEFORE commit, keeping v1 intact.
    let v_bad = skill_pkg(15);
    let v_bad_root = layout.path(LayoutKey::Packages).join(digest(115).to_hex());
    let v_bad_files = BTreeMap::from([(String::from("manifest.json"), v_bad.manifest_json.as_bytes().to_vec())]);
    let v_bad_tree = PackageTree { root: v_bad_root.clone(), files: &v_bad_files, programs: BTreeSet::new() };
    let err = store
        .existing()
        .unwrap()
        .unwrap()
        .commit_package_files(&v_bad, &[v_bad_tree], None, |_| Ok(()), AT)
        .unwrap_err();
    assert_eq!(
        err,
        PackageCommitError::SkillsUnreadable(vec![MissingSkill {
            package_id: pkg_id.clone(),
            scope: InstallScope::Global,
            entry_id: String::from("skill:greet"),
            source: v_bad_root.join("skills/greet/SKILL.md"),
            reason: MissingSkillReason::Missing,
        }])
    );
    assert!(!v_bad_root.exists(), "refused update sweeps its unreferenced tree");
    assert_eq!(store.existing().unwrap().unwrap().installed_packages().unwrap()[0].generation, 1);
    assert_eq!(fs::read(&projected_skill).unwrap(), b"# greet v1\n");

    // 3. Valid v2 commits, then crashes before publish; v2's skill source disappears before restart.
    let v2 = skill_pkg(20);
    let v2_root = layout.path(LayoutKey::Packages).join(digest(120).to_hex());
    let v2_source = v2_root.join("skills/greet/SKILL.md");
    let v2_files = BTreeMap::from([(String::from("skills/greet/SKILL.md"), b"# greet v2\n".to_vec())]);
    let v2_tree = PackageTree { root: v2_root.clone(), files: &v2_files, programs: BTreeSet::new() };
    let committed_v2 =
        store.existing().unwrap().unwrap().commit_package_files(&v2, &[v2_tree], None, |_| Ok(()), AT).unwrap();
    let tx_v2 = committed_v2.tx_id().clone();
    drop(committed_v2);
    drop(store);

    // 3a. Missing v2 skill file: recovery publishes with skill excluded (tripped), sweeps stale v1
    // SKILL.md so v1 text is never published as v2, names the package quarantined, and finishes tx2.
    fs::remove_file(&v2_source).unwrap();
    let mut store = open_store();
    let recovered = store.recover(AT, true, 1).unwrap();
    assert_eq!(owed_by(&store), 1);
    let out = store.publish(&recovered.read.snapshot, AT).unwrap();
    assert!(out.snapshot.enabled_skill_dirs.is_empty(), "unreadable skill must not be in enabledSkillDirs");
    assert!(out.snapshot.packages[0].entries[0].tripped && !out.snapshot.packages[0].entries[0].live());
    assert!(!projected_skill.exists(), "stale v1 SKILL.md must be swept, never published as v2");
    assert_eq!(out.quarantined_packages, vec![(pkg_id.clone(), InstallScope::Global)]);
    assert_eq!(
        out.unreadable_skills,
        vec![MissingSkill {
            package_id: pkg_id.clone(),
            scope: InstallScope::Global,
            entry_id: String::from("skill:greet"),
            source: v2_source.clone(),
            reason: MissingSkillReason::Missing,
        }]
    );
    assert_eq!(store.recovery().republished, 1);
    assert_eq!(tx_state(store.existing().unwrap().unwrap(), &tx_v2), "done");

    // 3b. Unreadable v2 skill path (directory instead of file): still excluded with typed NotAFile.
    fs::create_dir_all(&v2_source).unwrap();
    let out = store.publish(&recovered.read.snapshot, AT).unwrap();
    assert!(out.snapshot.enabled_skill_dirs.is_empty());
    assert_eq!(out.unreadable_skills[0].reason, MissingSkillReason::Unreadable(StorageFailure::NotAFile));

    // 3c. Once v2 skill source is restored, the next publish brings v2 back cleanly and clears quarantine.
    fs::remove_dir_all(&v2_source).unwrap();
    fs::write(&v2_source, b"# greet v2\n").unwrap();
    let out = store.publish(&recovered.read.snapshot, AT).unwrap();
    assert!(out.quarantined_packages.is_empty());
    assert!(out.unreadable_skills.is_empty());
    assert_eq!(out.snapshot.enabled_skill_dirs.len(), 1);
    assert!(out.snapshot.packages[0].entries[0].live());
    assert_eq!(fs::read(&projected_skill).unwrap(), b"# greet v2\n");
}

#[test]
fn one_unreadable_skill_does_not_block_other_packages_and_recovers_when_file_returns() {
    let (_root, layout, hardening, db) = open("db-skill-isolated-quarantine");
    drop(db);
    let open_store = || {
        let snapshot = crate::ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone());
        let existing = PackagesDb::open_existing_with_sealer(&layout, hardening.clone(), test_sealer());
        let layout_owned = layout.clone();
        let hardening_owned = hardening.clone();
        PackagesLedgerStore::open(
            existing,
            Box::new(move || PackagesDb::open_with_sealer(&layout_owned, hardening_owned.clone(), test_sealer())),
            snapshot,
            Some(layout.path(LayoutKey::Packages).to_path_buf()),
        )
    };
    let skill_pkg = |id: &str, skill_name: &str, manifest: u8| {
        let mut pkg = install(id, LedgerScope::Global, manifest);
        let directory = format!("skills/{skill_name}");
        let source_path = format!("{directory}/SKILL.md");
        let entry_id = format!("skill:{source_path}");
        pkg.manifest_json = serde_json::json!({
            "id": id,
            "provider": "acme",
            "name": skill_name,
            "entries": [{
                "kind": "skill",
                "id": entry_id,
                "sourcePath": source_path,
                "sourceName": skill_name,
                "directory": directory,
                "instruction": [format!("# {skill_name}\n")],
                "invocation": {
                    "fork": false,
                    "userInvocable": true,
                    "implicitInvocation": true,
                    "allowedTools": [],
                    "deniedTools": [],
                    "arguments": [],
                    "argumentSyntax": "claude",
                    "paths": [],
                    "preloadSkills": []
                },
                "display": {},
                "dependencies": [],
                "mcpDependencies": []
            }],
            "secrets": [],
        })
        .to_string();
        pkg.components = vec![ComponentRecord {
            kind: LedgerComponentKind::Skill,
            name: skill_name.to_owned(),
            entry_id,
            component_digest: digest(manifest),
            enabled: true,
            policy_resources_json: None,
            runtime: None,
        }];
        pkg
    };
    let install_with_skill = |store: &mut PackagesLedgerStore, id: &str, name: &str, manifest: u8, text: &[u8]| {
        let pkg = skill_pkg(id, name, manifest);
        let root_dir = layout.path(LayoutKey::Packages).join(digest(manifest.wrapping_add(100)).to_hex());
        let rel = format!("skills/{name}/SKILL.md");
        let files = BTreeMap::from([(rel.clone(), text.to_vec())]);
        let tree = PackageTree { root: root_dir.clone(), files: &files, programs: BTreeSet::new() };
        store.existing().unwrap().unwrap().commit_package_files(&pkg, &[tree], None, |_| Ok(()), AT).unwrap();
        let read = store.read_committed(1).unwrap().unwrap();
        let outcome = store.publish(&read.snapshot, AT).unwrap();
        (root_dir.join(rel), outcome)
    };
    let live_ids = || -> BTreeSet<String> {
        let published = crate::runtime_snapshot::read_published(layout.path(LayoutKey::RuntimeSnapshot)).unwrap();
        assert!(published.refused.is_empty(), "published snapshot must be valid: {:?}", published.refused);
        let ids: BTreeSet<String> = published
            .packages
            .iter()
            .filter(|pkg| pkg.live("skill").next().is_some())
            .map(|pkg| pkg.id().to_owned())
            .collect();
        assert_eq!(published.skill_folders().len(), ids.len());
        ids
    };

    let mut store = open_store();
    let _ = store.recover(AT, true, 1).unwrap();
    let (a_source, out_a) = install_with_skill(&mut store, "pkg.a", "alpha", 10, b"# alpha v1\n");
    let a_projected = PathBuf::from(&out_a.snapshot.enabled_skill_dirs[0].dir).join("SKILL.md");
    let (_b_source, _) = install_with_skill(&mut store, "pkg.b", "beta", 20, b"# beta v1\n");
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.a"), String::from("pkg.b")]));

    // 1. Remove A's skill file: installing C succeeds, snapshot holds B + C, A is excluded & named.
    fs::remove_file(&a_source).unwrap();
    let (_c_source, out_c) = install_with_skill(&mut store, "pkg.c", "gamma", 30, b"# gamma v1\n");
    let a_id = PackageId::new("pkg.a").unwrap();
    assert_eq!(out_c.quarantined_packages, vec![(a_id.clone(), InstallScope::Global)]);
    assert_eq!(store.quarantined_skills(), &[(a_id.clone(), InstallScope::Global)]);
    assert!(!a_projected.exists(), "stale projection of A is swept");
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.b"), String::from("pkg.c")]));

    // 2. Switching B off succeeds while A is still broken: snapshot holds C alone, A stays named.
    let key_b = key("pkg.b", &LedgerScope::Global);
    store.existing().unwrap().unwrap().set_package_enabled_tx(&key_b, false, AT).unwrap();
    let read = store.read_committed(1).unwrap().unwrap();
    let out_off = store.publish(&read.snapshot, AT).unwrap();
    assert_eq!(out_off.quarantined_packages, vec![(a_id.clone(), InstallScope::Global)]);
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.c")]));

    // 3. Restart while A is broken and B is being switched back on: finishes cleanly,
    // snapshot holds B + C, A stays excluded & named.
    let committed_on = store.existing().unwrap().unwrap().set_package_enabled_tx(&key_b, true, AT).unwrap();
    drop(committed_on);
    drop(store);
    let mut store = open_store();
    let recovered = store.recover(AT, true, 1).unwrap();
    assert_eq!(owed_by(&store), 1);
    let last = store.publish(&recovered.read.snapshot, AT).unwrap();
    assert_eq!(store.recovery().republished, 1);
    assert_eq!(last.quarantined_packages, vec![(a_id.clone(), InstallScope::Global)]);
    assert_eq!(store.quarantined_skills(), &[(a_id.clone(), InstallScope::Global)]);
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.b"), String::from("pkg.c")]));

    // 4. Putting A's skill file back: A comes back by itself at the next publish and clears quarantine.
    fs::write(&a_source, b"# alpha repaired\n").unwrap();
    let read = store.read_committed(1).unwrap().unwrap();
    let out_back = store.publish(&read.snapshot, AT).unwrap();
    assert!(out_back.quarantined_packages.is_empty());
    assert!(store.quarantined_skills().is_empty());
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.a"), String::from("pkg.b"), String::from("pkg.c")]));
    assert_eq!(fs::read(&a_projected).unwrap(), b"# alpha repaired\n");

    // Everything of A is gone, what was projected of it too: that is no less missing.
    fs::remove_dir_all(a_source.ancestors().nth(3).unwrap()).unwrap();
    fs::remove_dir_all(a_projected.parent().unwrap()).unwrap();
    let read = store.read_committed(1).unwrap().unwrap();
    let out_gone = store.publish(&read.snapshot, AT).unwrap();
    assert_eq!(out_gone.quarantined_packages, vec![(a_id.clone(), InstallScope::Global)]);
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.b"), String::from("pkg.c")]));
    let (a_source, out_a) = install_with_skill(&mut store, "pkg.a", "alpha", 10, b"# alpha v1\n");
    assert!(out_a.quarantined_packages.is_empty());

    // 5. Removing A while A's skill file is missing succeeds and leaves B + C clean with no quarantine.
    fs::remove_file(&a_source).unwrap();
    let read = store.read_committed(1).unwrap().unwrap();
    let _ = store.publish(&read.snapshot, AT).unwrap();
    assert_eq!(store.quarantined_skills(), &[(a_id, InstallScope::Global)]);
    let key_a = key("pkg.a", &LedgerScope::Global);
    store.existing().unwrap().unwrap().uninstall_package_tx(&key_a, AT).unwrap();
    let read = store.read_committed(1).unwrap().unwrap();
    let out_rm = store.publish(&read.snapshot, AT).unwrap();
    assert!(out_rm.quarantined_packages.is_empty());
    assert!(store.quarantined_skills().is_empty());
    assert_eq!(live_ids(), BTreeSet::from([String::from("pkg.b"), String::from("pkg.c")]));
}

/// How many changes `store` committed and has not published.
fn owed_by(store: &PackagesLedgerStore) -> usize {
    store.existing().unwrap().unwrap().owed().unwrap().len()
}

#[test]
fn what_one_change_could_not_publish_the_next_one_does_whatever_it_changes() {
    let (_root, layout, hardening, db) = open("db-owed-list");
    drop(db);
    let list = layout.path(LayoutKey::RuntimeSnapshot).to_path_buf();
    let (layout_owned, hardening_owned) = (layout.clone(), hardening.clone());
    let mut store = PackagesLedgerStore::open(
        PackagesDb::open_existing_with_sealer(&layout, hardening.clone(), test_sealer()),
        Box::new(move || PackagesDb::open_with_sealer(&layout_owned, hardening_owned.clone(), test_sealer())),
        crate::ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone()),
        Some(layout.path(LayoutKey::Packages).to_path_buf()),
    );
    // The list cannot be written as the run begins. No change waits for that, and yet the engines read nothing of it.
    fs::create_dir_all(list.join("held")).unwrap();
    let found = store.recover(AT, true, 1).unwrap().read.snapshot;
    assert_eq!(store.publish(&found, AT).err(), Some(PublishError::SnapshotUnpublished));
    assert_eq!((store.owes(), owed_by(&store)), (Ok(true), 0));
    let commit = |store: &PackagesLedgerStore, id: &str, manifest: u8| {
        let db = store.existing().unwrap().unwrap();
        let prepared = db.begin(TxOp::Install, AT).unwrap();
        let definition = serde_json::json!({ "id": id, "provider": "acme", "name": id, "entries": [], "secrets": [] });
        let of_it = install(id, LedgerScope::Global, manifest);
        let package = PackageInstall { manifest_json: definition.to_string(), components: Vec::new(), ..of_it };
        let committed = db.install_package_tx(&prepared, &package, AT).unwrap();
        (committed.tx_id().clone(), prepared.staging_dir().to_path_buf())
    };
    let package = |store: &PackagesLedgerStore, id: &str| {
        let read = store.read_committed(1).unwrap().unwrap();
        read.snapshot.packages.iter().find(|package| package.package_id == id).unwrap().clone()
    };

    // A change is kept, and nobody hears that the engines have it.
    let (first, staging) = commit(&store, "pkg.first", 10);
    let read = store.read_committed(1).unwrap().unwrap();
    assert_eq!(store.publish(&read.snapshot, AT).err(), Some(PublishError::SnapshotUnpublished));
    assert_eq!((store.owes(), store.has_published(&package(&store, "pkg.first"))), (Ok(true), false));
    assert!(staging.exists());

    // Another change is published with it, once, and both are done.
    fs::remove_dir_all(&list).unwrap();
    let (second, _) = commit(&store, "pkg.second", 20);
    assert_eq!(owed_by(&store), 2);
    let read = store.read_committed(1).unwrap().unwrap();
    store.publish(&read.snapshot, AT).unwrap();
    assert_eq!((store.owes(), owed_by(&store)), (Ok(false), 0));
    for (id, tx) in [("pkg.first", first), ("pkg.second", second)] {
        assert_eq!(tx_state(store.existing().unwrap().unwrap(), &tx), "done", "{id}");
        assert!(store.has_published(&package(&store, id)), "{id}");
    }
    assert!(!staging.exists(), "what the first left behind is cleared");
    assert_eq!(store.recovery().republished, 0, "that counts what another run left");

    // A package that changed since is not published as it is.
    let db = store.existing().unwrap().unwrap();
    db.save_package_config(&key("pkg.first", &LedgerScope::Global), &config(&[("tone", "1")], &[]), AT).unwrap();
    assert_eq!((store.owes(), store.has_published(&package(&store, "pkg.first"))), (Ok(true), false));
    assert!(store.has_published(&package(&store, "pkg.second")));
}

#[test]
fn ledger_consents_and_marks_implement_extension_ports_durably() {
    use codepuppy_extensions::catalog_trust::{CatalogStorePort, SignedDocument};
    use codepuppy_extensions::skill_consent::{SkillConsentLedger, SkillKey, SkillScope};

    let (_root, _layout, _hardening, db) = open("db-ports");
    let key = SkillKey { scope: SkillScope::Global, server: String::from("docs"), uri: String::from("skill://a") };
    let empty = LedgerConsents::new(None, AT);
    assert_eq!(empty.consented(&key), Ok(None));
    assert_eq!(empty.record(&key, &digest(9)), Err(PackagesDbError::InvalidInput));

    let consents = LedgerConsents::new(Some(&db), AT);
    assert_eq!(consents.consented(&key), Ok(None));
    consents.record(&key, &digest(9)).unwrap();
    assert_eq!(consents.consented(&key), Ok(Some(digest(9))));
    consents.withdraw(&key).unwrap();
    assert_eq!(consents.consented(&key), Ok(None));

    let marks = LedgerMarks::new(&db, AT);
    let trust_doc = |seq: u64| {
        let body = format!(
            r#"{{"schema":"codepuppy.catalog.trust.v1","sequence":{seq},"publishedAt":"2025-12-21T00:00:00.000Z","expires":"2026-12-21T00:00:00.000Z","keyId":"key-1","keys":[],"revokedTargets":[]}}"#
        );
        SignedDocument { body: body.into_bytes(), signature_hex: String::from("00") }
    };
    marks.persist_trust(&trust_doc(2)).unwrap();
    assert_eq!(marks.refused(), None);
    assert!(marks.persist_trust(&trust_doc(1)).is_err());
    assert_eq!(marks.refused(), Some(PackagesDbError::ChannelRollback));
}
