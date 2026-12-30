//! The connectors of the installed packages, each by itself: what it waits for, the sign-in with its service and
//! whether it works.
//!
//! Whether one works is asked of whatever runs it: that has it start and answer now, and the page says what came
//! of it. What was found says nothing about whether the connector may run, and goes with whatever changes it.
//! A start, a test and a sign-in take their time, so what they were begun of is asked for again before anything comes
//! of them ([`InUse::holds`]).

use codepuppy_extensions::connection::AuthorizationRequest;
use codepuppy_extensions::sign_in::SignInTo;

use super::*;

/// A connector of an installed package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldConnector {
    /// Its id in the definition of the package.
    pub entry_id: String,
    /// What the engine calls it.
    pub host_name: Option<String>,
    pub transport: ConnectorTransport,
    /// It is on and allowed as its package is, and waits, works and is signed in to by itself.
    pub standing: Standing,
    /// Its service did not confirm that it took back the account the user had there before.
    pub is_unconfirmed: bool,
}

/// A connector as it was on when somebody asked for it, and the one instance of it.
pub(super) struct LaunchedConnector {
    pub(super) key: ResourceKey,
    pub(super) begun: Begun,
    pub(super) launch: ConnectorLaunch,
}

/// One test of connectors of a package on its way.
pub struct ConnectionTest {
    window: WindowId,
    key: PackageKey,
    connectors: Vec<Arc<LaunchedConnector>>,
}

/// What it ended in, by the entry of each connector.
pub struct TestOutcome {
    key: PackageKey,
    found: Vec<(String, Verdict, Seen)>,
}

impl ConnectionTest {
    /// Has each connector start and answer that `host` still has on as it was, which it is asked right before.
    pub fn run(self, host: &Mutex<ExtensionsHost>) -> TestOutcome {
        let Self { window, key, connectors } = self;
        let found = connectors.into_iter().filter_map(|connector| {
            let runtime = lock(host).let_start(&connector);
            let tested = runtime.and_then(|runtime| {
                let tested = runtime.test(&connector, window);
                runtime.lets(&connector.key).then_some(tested)
            });
            let (verdict, by) = tested.unwrap_or((Verdict::Unknown, None));
            let revision = connector.launch.package.setup_of(connector.launch.entry()?);
            Some((connector.begun.entry.clone(), verdict, Seen { by, revision, works: verdict.into() }))
        });
        TestOutcome { key, found: found.collect() }
    }
}

impl ExtensionsHost {
    /// The connectors of the package that wait for something, and for what.
    pub(super) fn unmet(&self, key: &PackageKey) -> Vec<(ConnectorDefinition, ConnectorNeeds)> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let connections = self.committed.connections.of(key);
        let held = self.committed.secrets.of(key).open_ids();
        package
            .connectors()
            .into_iter()
            .filter_map(|connector| {
                let mut needs =
                    outstanding(&connector.entry_id, &connector.needs, held.clone(), &connections, self.last_seen);
                let mut read = self.keys_being_read(key, package, &connector.entry_id);
                read.retain(|id| !needs.secrets.contains(id));
                needs.secrets.extend(read);
                (!needs.is_empty()).then_some((connector, needs))
            })
            .collect()
    }

    /// Those of them that wait for the user, and for what. All there is to say of the others is that their keys are
    /// being read.
    pub(super) fn left_to_the_user(&self, key: &PackageKey) -> Vec<(ConnectorDefinition, ConnectorNeeds)> {
        let secrets = self.committed.secrets.of(key);
        let of_the_user = |(connector, needs): (ConnectorDefinition, ConnectorNeeds)| {
            let needs = needs.of_the_user(|id| secrets.is_being_read(id));
            (!needs.is_empty()).then_some((connector, needs))
        };
        self.unmet(key).into_iter().filter_map(of_the_user).collect()
    }

    /// The connectors of the package `key` in its order, those that are switched off among them.
    pub(super) fn held_connectors(&self, key: &PackageKey, of: Standing) -> Vec<HeldConnector> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let read = self.loads.read(key, self.present());
        let (waiting, connections) = (self.left_to_the_user(key), self.committed.connections.of(key));
        let held = package.connectors_among(|_| true).into_iter().map(|connector| {
            let needs = waiting.iter().find(|(own, _)| own.entry_id == connector.entry_id).map(|(_, needs)| needs);
            let entry = package.entry_of(&connector);
            let standing = Standing {
                waits: needs.map(ConnectorWait::from),
                is_signed_in: is_signed_in(&connector, &connections, self.last_seen),
                works: Works::of_package(read, entry.map(|entry| self.works(key, package, entry))),
                ..of
            };
            HeldConnector {
                host_name: entry.and_then(|entry| entry.host_name.clone()),
                transport: transport_of(&connector.endpoint),
                standing,
                is_unconfirmed: package
                    .account(&connector)
                    .is_some_and(|account| self.accounts.is_unconfirmed(&account.of)),
                entry_id: connector.entry_id,
            }
        });
        held.collect()
    }

    /// Drops what was found of the connectors `is_meant` picks by package and entry, and ends their instances: they
    /// were started without what the user signed in to since, or with what they took back.
    pub(super) fn forget_connectors(&mut self, is_meant: impl Fn(&PackageKey, &str) -> bool) {
        self.heard.forget(&is_meant);
        if let Some(runtime) = &self.runtime {
            runtime.retire(|begun| is_meant(&begun.package, &begun.entry));
        }
    }

    /// Lets `connector` start if it still is on as it was when that was asked for, until a change takes it out of use.
    /// Returns what starts it.
    fn let_start(&self, connector: &Arc<LaunchedConnector>) -> Option<ConnectorRuntime> {
        let runtime = self.runtime.clone().filter(|_| self.now_in_use().holds(&connector.begun))?;
        lock(&runtime.launches).insert(connector.key.clone(), Arc::clone(connector));
        Some(runtime)
    }

    /// Ends the instances of the connectors that are not on any more as they were started, drops what was found of
    /// them, and ends the sign-in that waits for the user as cancelled once nothing can come of it. The change that did
    /// it may be of any kind, and whether it could be published makes no difference.
    pub(super) fn end_what_is_out_of_use(&mut self) {
        let now = self.now_in_use();
        if let Some(runtime) = &self.runtime {
            runtime.retire(|begun| !now.holds(begun));
        }
        let live = |package: &RuntimePackage| {
            let live = package.entries.iter().filter(|entry| entry.live());
            let key = package.key();
            live.filter_map(|entry| Some((key.clone()?, entry.id()?.to_owned()))).collect::<Vec<_>>()
        };
        let in_use = self.in_use().flat_map(live).collect();
        self.heard.keep(&in_use);
        self.accounts.end_what_is_over(self.services.authorizer.as_ref(), &now);
    }

    fn authorizer(&self) -> Result<Authorizer, CustomizationError> {
        self.services.authorizer.clone().ok_or(CustomizationError::NotConnected("connector sign-in"))
    }

    /// The sign-in the user asks for, ready to be asked of them. `is_anew` for one that takes the place of what they are
    /// signed in with.
    pub fn authorization(&mut self, to: &SignInTo, is_anew: bool) -> Result<PendingSignIn, CustomizationError> {
        let (request, is_allowed) = match to {
            // To write it was to allow it.
            SignInTo::Written(name) => (self.written.account(name), true),
            SignInTo::Package(key, part) => {
                let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
                let mut meant = package.connectors();
                meant.retain(|connector| part.as_ref().is_none_or(|part| *part == connector.entry_id));
                let is_asked =
                    |one: &ConnectorDefinition| self.heard.wants_sign_in(&(key.clone(), one.entry_id.clone()));
                let next = next_sign_in(&meant, &self.left_to_the_user(key), is_asked, is_anew)?;
                (self.account_with(package, next)?, self.usable.contains(key))
            }
        };
        let request = request.ok_or(CustomizationError::NothingToAuthorize)?;
        Ok(self.accounts.sign_in(self.authorizer()?, request, is_allowed))
    }

    /// The way out of a connector, that of a package on or not, ready to be taken.
    pub fn sign_out(&mut self, of: &SignInTo) -> Result<PendingSignOut, CustomizationError> {
        let request = match of {
            SignInTo::Written(name) => self.written.account(name),
            SignInTo::Package(key, part) => {
                let connector = part.as_ref().and_then(|part| self.connector_of(key, part));
                let connector = connector.ok_or(DomainError::NotInstalled)?;
                self.account_with(self.runtime_package(key).ok_or(DomainError::NotInstalled)?, &connector)?
            }
        };
        let request = request.ok_or(CustomizationError::NothingToAuthorize)?;
        Ok(self.accounts.sign_out(self.authorizer()?, request))
    }

    /// What is asked of the account with the `connector` of `package`. One that could not give up its name to the
    /// user's own yet has none: whatever they did there an engine would do with theirs. They hear what is in the way.
    fn account_with(
        &self,
        package: &RuntimePackage,
        connector: &ConnectorDefinition,
    ) -> Result<Option<AuthorizationRequest>, CustomizationError> {
        let gives_way = package.entry_of(connector).is_some_and(|entry| self.gives_way(entry));
        match self.behind.as_ref().filter(|_| gives_way) {
            Some(why) => Err(why.clone()),
            None => Ok(package.account(connector)),
        }
    }

    fn connector_of(&self, key: &PackageKey, entry: &str) -> Option<ConnectorDefinition> {
        let connectors = self.runtime_package(key)?.connectors_among(|_| true);
        connectors.into_iter().find(|connector| connector.entry_id == entry)
    }

    /// Records what is `done` of an account with a connector, as far as it counts: that of a package in the ledger.
    pub fn record_account(&mut self, done: AccountDone, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let now = self.now_in_use();
        let booked = if let ConnectorOf::Package { package, entry, .. } = done.of().clone() {
            self.db(at)?;
            let ledger = self.store.existing().map_err(CustomizationError::LedgerUnavailable)?;
            let ledger = ledger.ok_or(CustomizationError::SnapshotUnpublished)?;
            let (accounts, mut booked) = (&mut self.accounts, Ok(None));
            ledger.change_connections_tx((&package, &entry), at, |connected, named| {
                booked = accounts.book(done, &now, (connected, named), at);
                booked.iter().flatten().flat_map(|change| change.records.clone()).collect()
            })?;
            booked
        } else {
            self.accounts.book(done, &now, (&Connections::default(), None), at)
        };
        let Some(change) = booked? else { return Ok(()) };
        self.written.account_changed(&change, self.present());
        let ConnectorOf::Package { package: key, entry, .. } = &change.of else { return Ok(()) };
        // Whatever was observed of the connector was observed with the account before.
        self.forget_connectors(|own, part| own == key && part == entry);
        if let Some(connector) = self.connector_of(key, entry).filter(|connector| change.leaves(connector))
            && let Some(package) = self.runtime_package(key)
            && let Some(part) = package.entry_of(&connector)
        {
            let revision = package.setup_of(part);
            let seen = Seen { by: self.present(), revision, works: Works::NeedsSignIn };
            self.heard.hear((key.clone(), entry.to_owned()), seen, self.present());
        }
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
        let (unmet, connections) = (self.unmet(key), self.committed.connections.of(key));
        let mut connectors = package.connectors();
        connectors.retain(|connector| part.is_none_or(|part| part == connector.entry_id));
        // Of one whose key is being read nobody can tell anything yet.
        let waiting = self.left_to_the_user(key);
        let wants_the_user = connectors.iter().any(|connector| waiting.iter().any(|(waits, _)| waits == connector));
        connectors.retain(|connector| unmet.iter().all(|(waits, _)| waits != connector));
        if connectors.is_empty() && wants_the_user {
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
            Some(Arc::new(LaunchedConnector { key: instance?, begun: launch.begun()?, launch }))
        });
        let connectors = launched.collect();
        Ok(ConnectionTest { window, key: key.clone(), connectors })
    }

    /// The identity of a connector's one instance: what it is started from, its authorization and the workspace.
    /// Whoever has the same of all of them shares it, anything else is another one.
    fn instance_key(
        &self,
        launch: &ConnectorLaunch,
        identity: &str,
        account: &str,
        workspace: Option<&WorkspaceId>,
    ) -> Option<ResourceKey> {
        let setup = launch.package.setup_of(launch.entry()?);
        let base = KeyBase {
            config_revision: KeyPart::Known(RevisionToken::from_digest(setup)),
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

    /// Records what a test found of each connector that still is what it was found of, and says what it found of all of
    /// them. What nobody could tell is refused by name rather than called failed.
    pub fn record_test(&mut self, outcome: TestOutcome) -> Result<Verdict, CustomizationError> {
        let TestOutcome { key, found } = outcome;
        self.runtime_package(&key).ok_or(DomainError::NotInstalled)?;
        let now = self.now_in_use();
        let verdict = Verdict::of_all(found.into_iter().filter_map(|(entry, verdict, seen)| {
            let word = Begun { package: key.clone(), entry, step: BegunStep::Word(seen) };
            if now.holds(&word) {
                self.heard.hear((key.clone(), word.entry.clone()), seen, self.present());
            }
            now.says(&word, verdict)
        }));
        if verdict == Verdict::Unknown { Err(CustomizationError::Untestable) } else { Ok(verdict) }
    }

    /// Reclaims the connector instances nobody used for their idle limit. Returns whether this host
    /// may run any. It never waits: an instance that ends does so on its own thread.
    pub fn reclaim_idle_connectors(&self) -> bool {
        let Some(runtime) = &self.runtime else { return false };
        runtime.registry.tick();
        !self.heard.is_empty()
    }
}
