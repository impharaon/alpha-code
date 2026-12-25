//! The connectors of the installed packages, each by itself: what it waits for, the sign-in with its service and
//! whether it works.
//!
//! Whether one works is asked of whatever runs it: that has it start and answer now, and the page says what came
//! of it. What was found says nothing about whether the connector may run, and goes with whatever changes it.

use super::*;

/// What a connector waits for before it may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorWait {
    Key,
    SignIn,
}

/// A connector of an installed package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldConnector {
    /// Its id in the definition of the package.
    pub entry_id: String,
    pub transport: ConnectorTransport,
    pub waits: Option<ConnectorWait>,
    /// How it is by its last test; `None` while nobody tested it as it is now.
    pub health: Option<ConnectorHealth>,
    /// What it failed at then, where that is known.
    pub failure: Option<ConnectorFailure>,
}

/// What the last test of a connector found.
pub(super) struct Tested {
    verdict: Verdict,
    /// The instance that was asked.
    instance: ResourceKey,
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

/// A connector and the one instance of it.
pub(super) struct LaunchedConnector {
    pub(super) key: ResourceKey,
    pub(super) launch: Box<ConnectorLaunch>,
}

/// One test of connectors of a package on its way.
pub struct ConnectionTest {
    runtime: Option<ConnectorRuntime>,
    window: WindowId,
    key: PackageKey,
    connectors: Vec<LaunchedConnector>,
}

/// What it ended in, by the entry of each connector.
pub struct TestOutcome {
    key: PackageKey,
    found: Vec<(String, Tested)>,
}

impl ConnectionTest {
    /// Has each connector start and answer.
    pub fn run(self) -> TestOutcome {
        let Self { runtime, window, key, connectors } = self;
        let found = connectors.into_iter().map(|connector| {
            let verdict = runtime.as_ref().map_or(Verdict::Unknown, |runtime| runtime.test(&connector, window));
            let LaunchedConnector { key: instance, launch } = connector;
            (launch.connector.entry_id, Tested { verdict, instance })
        });
        TestOutcome { key, found: found.collect() }
    }
}

impl ExtensionsHost {
    /// The authorizations the ledger holds for the package of `key`, also from before it was removed
    /// and installed again.
    pub(super) fn connections_of(&self, key: &PackageKey) -> Vec<ConnectionRecordV1> {
        let own = |(package, record): &&(Option<PackageKey>, ConnectionRecordV1)| match package {
            Some(package) => package == key,
            None => record.was_made_for(&key.id, &key.scope),
        };
        self.committed.connections.iter().filter(own).map(|(_, record)| record.clone()).collect()
    }

    /// The connectors of the package that wait for something, and for what.
    pub(super) fn unmet(&self, key: &PackageKey) -> Vec<(ConnectorDefinition, ConnectorNeeds)> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let connections = self.connections_of(key);
        let connectors = connectors_of(package).into_iter().filter_map(|connector| {
            let held = package.secret_refs.keys();
            let needs = outstanding(&connector.entry_id, &connector.needs, held, &connections, self.last_seen);
            (!needs.is_empty()).then_some((connector, needs))
        });
        connectors.collect()
    }

    /// How the connector `entry` of the package `key` is by its last test. One that answered through an instance
    /// which was reclaimed since is dormant, not failed and not unauthorized (ADR-059#runtime).
    fn health_of(&self, key: &PackageKey, entry: &str) -> Option<ConnectorHealth> {
        let tested = self.tested.get(&(key.clone(), entry.to_owned()))?;
        let health = tested.verdict.health()?;
        let runs = || self.runtime.as_ref().is_some_and(|runtime| runtime.runs(&tested.instance));
        Some(if health == ConnectorHealth::Connected && !runs() { ConnectorHealth::Dormant } else { health })
    }

    /// How the package is by the last tests of its connectors that are on.
    pub(super) fn connector_health(&self, key: &PackageKey) -> Option<ConnectorHealth> {
        let on = self.runtime_package(key).map(connectors_of).unwrap_or_default();
        health_of_package(on.iter().filter_map(|connector| self.health_of(key, &connector.entry_id)))
    }

    /// The connectors of the package `key` in its order, those that are switched off among them.
    pub(super) fn held_connectors(&self, key: &PackageKey) -> Vec<HeldConnector> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let unmet = self.unmet(key);
        let entries: Vec<Value> = package.entries.iter().map(|entry| entry.entry.clone()).collect();
        let held = connector_definitions(&entries, &package.secrets).into_iter().map(|connector| {
            let needs = unmet.iter().find(|(own, _)| own.entry_id == connector.entry_id).map(|(_, needs)| needs);
            let tested = self.tested.get(&(key.clone(), connector.entry_id.clone()));
            HeldConnector {
                transport: transport_of(&connector.endpoint),
                waits: needs.map(|needs| match needs.login {
                    Some(_) if needs.secrets.is_empty() => ConnectorWait::SignIn,
                    _ => ConnectorWait::Key,
                }),
                health: self.health_of(key, &connector.entry_id),
                failure: tested.and_then(|tested| match tested.verdict {
                    Verdict::Failed(failure) => failure,
                    Verdict::Healthy | Verdict::NeedsAuth | Verdict::Unknown => None,
                }),
                entry_id: connector.entry_id,
            }
        });
        held.collect()
    }

    /// Drops what was found of the connectors `is_meant` picks by package and entry, and ends their instances: what
    /// they were started from is replaced or switched off. Their authorization stays.
    pub(super) fn forget_connectors(&mut self, is_meant: impl Fn(&PackageKey, &str) -> bool) {
        self.tested.retain(|(key, entry), _| !is_meant(key, entry));
        if let Some(runtime) = &self.runtime {
            runtime
                .retire(|launch| key_of(&launch.package).is_some_and(|key| is_meant(&key, &launch.connector.entry_id)));
        }
    }

    /// [`Self::forget_connectors`] of those that are taken out of use. A sign-in for one that still waits for the
    /// user ends as cancelled.
    pub(super) fn end_connectors(&mut self, is_meant: impl Fn(&PackageKey, &str) -> bool) {
        self.forget_connectors(&is_meant);
        if self.signing_in.take_if(|(key, entry)| is_meant(key, entry)).is_some()
            && let Some(authorizer) = &self.services.authorizer
        {
            authorizer.take_turn();
        }
    }

    /// The sign-in the connector `part` of the package waits for, or without one the first that waits for any,
    /// ready to be asked of the user.
    pub fn authorization(
        &mut self,
        key: &PackageKey,
        part: Option<&str>,
    ) -> Result<PendingAuthorization, CustomizationError> {
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let is_meant = |connector: &ConnectorDefinition| part.is_none_or(|part| part == connector.entry_id);
        let mut unmet = self.unmet(key);
        unmet.retain(|(connector, _)| is_meant(connector));
        let declared = unmet.iter().find_map(|(connector, needs)| Some((connector.clone(), needs.login.clone()?)));
        // Its service refused what is held, or asks for a sign-in nobody announced.
        let asked_for = || {
            let mut wants = connectors_of(package).into_iter().filter(|connector| {
                is_meant(connector) && self.health_of(key, &connector.entry_id) == Some(ConnectorHealth::NeedsAuth)
            });
            wants.find_map(|connector| {
                let ConnectorEndpoint::Http { url: Some(server_url), .. } = connector.endpoint.clone() else {
                    return None;
                };
                let digest = Sha256Digest::hash_bytes(server_url.as_bytes()).to_hex();
                let unannounced = LoginNeed { service_id: format!("server-{}", &digest[..16]), server_url };
                let login = connector.needs.login.clone().unwrap_or(unannounced);
                Some((connector, login))
            })
        };
        let (connector, login) = declared.or_else(asked_for).ok_or(if unmet.is_empty() {
            CustomizationError::NothingToAuthorize
        } else {
            CustomizationError::SecretsMissing
        })?;
        let authorizer =
            self.services.authorizer.clone().ok_or(CustomizationError::NotConnected("connector sign-in"))?;
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let name = entry_of(package, &connector).and_then(|entry| entry.host_name.clone());
        let project = project_of(package);
        self.signing_in = Some((key.clone(), connector.entry_id.clone()));
        let request = AuthorizationRequest {
            package: key.id.clone(),
            entry_id: connector.entry_id,
            name: name.ok_or(CustomizationError::NothingToAuthorize)?,
            project,
            connector: connector.name,
            login,
        };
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
        self.forget_connectors(|own, entry| own == &key && entry == request.entry_id);
        self.reload()
    }

    /// A test of the connector `part` of the package, or without one of all that can run, for `window` with
    /// `project` open.
    pub fn connection_test(
        &self,
        key: &PackageKey,
        part: Option<&str>,
        window: WindowId,
        project: Option<&(WorkspaceId, CanonicalDirectory)>,
    ) -> Result<ConnectionTest, CustomizationError> {
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let (unmet, connections) = (self.unmet(key), self.connections_of(key));
        let mut connectors = connectors_of(package);
        connectors.retain(|connector| part.is_none_or(|part| part == connector.entry_id));
        let is_none_meant = connectors.is_empty();
        connectors.retain(|connector| unmet.iter().all(|(waits, _)| waits != connector));
        if connectors.is_empty() && !is_none_meant {
            return Err(CustomizationError::AwaitsAuthorization);
        }
        if !self.usable.contains(key) {
            // To ask one that is a process means to start it.
            return Err(CustomizationError::Untestable);
        }
        let launched = connectors.into_iter().filter_map(|connector| {
            let account = connector.needs.login.as_ref().and_then(|login| {
                connections.iter().find(|record| record.authorizes(&connector.entry_id, login, self.last_seen))
            });
            let identity = json!([key.id.as_str(), key.project(), connector.entry_id]).to_string();
            let connection = account.map_or("none", ConnectionRecordV1::id);
            let launch = self.launch_of(package, connector, project.map(|(_, path)| path.clone()));
            let instance = self.instance_key(&launch, &identity, connection, project.map(|(workspace, _)| workspace));
            Some(LaunchedConnector { key: instance?, launch: Box::new(launch) })
        });
        let connectors = launched.collect();
        Ok(ConnectionTest { runtime: self.runtime.clone(), window, key: key.clone(), connectors })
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

    /// Records what a test found of each connector and says what it found of all of them. What nobody could tell is
    /// refused by name rather than called failed.
    pub fn record_test(&mut self, outcome: TestOutcome) -> Result<Verdict, CustomizationError> {
        let TestOutcome { key, mut found } = outcome;
        // What was switched off meanwhile is not asked any more.
        let on = connectors_of(self.runtime_package(&key).ok_or(DomainError::NotInstalled)?);
        found.retain(|(entry, _)| on.iter().any(|connector| connector.entry_id == *entry));
        let verdict = Verdict::of_all(found.iter().map(|(_, tested)| tested.verdict));
        for (entry, tested) in found.into_iter().filter(|(_, tested)| tested.verdict != Verdict::Unknown) {
            self.tested.insert((key.clone(), entry), tested);
        }
        if verdict == Verdict::Unknown { Err(CustomizationError::Untestable) } else { Ok(verdict) }
    }

    /// Reclaims the connector instances nobody used for their idle limit. Returns whether this host
    /// may run any. It never waits: an instance that ends does so on its own thread.
    pub fn reclaim_idle_connectors(&self) -> bool {
        let Some(runtime) = &self.runtime else { return false };
        runtime.registry.tick();
        !self.tested.is_empty()
    }
}
