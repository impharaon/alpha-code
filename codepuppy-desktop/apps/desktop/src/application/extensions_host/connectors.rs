//! The connectors of the installed packages, each by itself: what it waits for, the sign-in with its service and
//! whether it works.
//!
//! Whether one works is asked of whatever runs it: that has it start and answer now, and the page says what came
//! of it. What was found says nothing about whether the connector may run, and goes with whatever changes it.
//! A start, a test and a sign-in take their time, so what they were begun of is asked for again before anything comes
//! of them ([`InUse::holds`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, PoisonError};

use codepuppy_extensions::sign_in::{SignIn, SignInFault, SignInWish};

use super::*;
use crate::runtime::task_supervisor::Waker;

/// A connector of an installed package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldConnector {
    /// Its id in the definition of the package.
    pub entry_id: String,
    pub transport: ConnectorTransport,
    /// It is on and allowed as its package is, and waits and works by itself.
    pub standing: Standing,
}

/// A connector's sign-in, ready to be asked of the user.
pub struct PendingAuthorization {
    authorizer: Arc<dyn ConnectorSignIns>,
    turn: u64,
    begun: Begun,
    request: AuthorizationRequest,
}

/// A sign-in the user finished.
pub struct GrantedAuthorization {
    begun: Begun,
    request: AuthorizationRequest,
    account: AuthorizedAccount,
}

impl PendingAuthorization {
    /// The entry of the connector it is for.
    pub fn entry_id(&self) -> &str {
        &self.request.entry_id
    }

    /// Waits for the user, who hears in `course` how it goes.
    pub fn run(self, course: &SignInCourse) -> Result<GrantedAuthorization, AuthorizationFailure> {
        let account = self.authorizer.authorize_in_turn(self.turn, &self.request, course)?;
        Ok(GrantedAuthorization { begun: self.begun, request: self.request, account })
    }
}

/// A sign-in that goes on, as the one who carries it out and the window that shows it have it together.
#[derive(Clone, Debug, Default)]
pub struct SignInCourse(Arc<SharedSignIn>);

#[derive(Debug, Default)]
struct SharedSignIn {
    sign_in: Mutex<SignIn>,
    /// Rings once the user wants something of it.
    wanted: Condvar,
    /// It is not any more as the window drew it.
    is_news: AtomicBool,
    waker: Waker,
}

impl PartialEq for SignInCourse {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SignInCourse {}

impl SignInCourse {
    /// `waker` has its news shown.
    pub fn new(sign_in: SignIn, waker: Waker) -> Self {
        Self(Arc::new(SharedSignIn { sign_in: Mutex::new(sign_in), waker, ..SharedSignIn::default() }))
    }

    /// How it is now.
    pub fn now(&self) -> SignIn {
        lock(&self.0.sign_in).clone()
    }

    /// Whoever carries it out says how it goes.
    pub fn tell(&self, how: impl FnOnce(&mut SignIn)) {
        how(&mut lock(&self.0.sign_in));
        self.0.is_news.store(true, Ordering::SeqCst);
        self.0.waker.wake();
    }

    /// The user wants `wish` of it. Whether that can be.
    pub fn ask(&self, wish: SignInWish) -> bool {
        let is_possible = lock(&self.0.sign_in).wants(wish);
        self.0.wanted.notify_all();
        is_possible
    }

    /// What the user wants of it next, which is waited for `at_most` so long.
    pub fn wait(&self, at_most: Duration) -> Option<SignInWish> {
        let idle = |sign_in: &mut SignIn| !sign_in.has_wish();
        let waited = self.0.wanted.wait_timeout_while(lock(&self.0.sign_in), at_most, idle);
        waited.unwrap_or_else(PoisonError::into_inner).0.next_wish()
    }

    /// Whether it went on since this was asked last.
    pub(in crate::application) fn take_news(&self) -> bool {
        self.0.is_news.swap(false, Ordering::SeqCst)
    }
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
            let revision = setup_of(&connector.launch.package, connector.launch.entry()?);
            Some((connector.begun.entry.clone(), verdict, Seen { by, revision, works: verdict.into() }))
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
        let held = self.committed.secrets.of(key).open_ids();
        connectors_of(package)
            .into_iter()
            .filter_map(|connector| {
                let needs =
                    outstanding(&connector.entry_id, &connector.needs, held.clone(), &connections, self.last_seen);
                (!needs.is_empty()).then_some((connector, needs))
            })
            .collect()
    }

    /// The connectors of the package `key` in its order, those that are switched off among them.
    pub(super) fn held_connectors(&self, key: &PackageKey, of: Standing) -> Vec<HeldConnector> {
        let Some(package) = self.runtime_package(key) else { return Vec::new() };
        let read = self.loads.read(key, self.present());
        let unmet = self.unmet(key);
        let entries: Vec<Value> = package.entries.iter().map(|entry| entry.entry.clone()).collect();
        let held = connector_definitions(&entries, &package.secrets).into_iter().map(|connector| {
            let needs = unmet.iter().find(|(own, _)| own.entry_id == connector.entry_id).map(|(_, needs)| needs);
            let works = entry_of(package, &connector).map(|entry| self.works(key, package, entry));
            let standing = Standing { waits: needs.map(wait_of), works: Works::of_package(read, works), ..of };
            HeldConnector { transport: transport_of(&connector.endpoint), standing, entry_id: connector.entry_id }
        });
        held.collect()
    }

    /// Drops what was found of the connectors `is_meant` picks by package and entry, and ends their instances: they
    /// were started without what the user signed in to since, or with what they took back.
    pub(super) fn forget_connectors(&mut self, is_meant: impl Fn(&PackageKey, &str) -> bool) {
        self.seen.retain(|(key, entry), _| !is_meant(key, entry));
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
            let key = key_of(package);
            live.filter_map(|entry| Some((key.clone()?, id_of(entry)?.to_owned()))).collect::<Vec<_>>()
        };
        let in_use: HashSet<_> = self.in_use().flat_map(live).collect();
        self.seen.retain(|part, _| in_use.contains(part));
        if self.sign_ins.end_what_is_over(&now) {
            self.next_turn();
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
        let mut unmet = self.unmet(key);
        let meant = connectors_of(package).into_iter();
        let candidates =
            meant.filter(|connector| part.is_none_or(|part| part == connector.entry_id)).map(|connector| {
                let waits = unmet.iter().position(|(own, _)| *own == connector);
                let seen = self.seen.get(&(key.clone(), connector.entry_id.clone()));
                SignInCandidate {
                    waits_for: waits.map(|at| unmet.swap_remove(at).1).unwrap_or_default(),
                    // That stays so with another engine.
                    is_asked: seen.is_some_and(|seen| seen.works == Works::NeedsSignIn),
                    connector,
                }
            });
        let (connector, login) = next_sign_in(candidates.collect())?;
        let authorizer =
            self.services.authorizer.clone().ok_or(CustomizationError::NotConnected("connector sign-in"))?;
        let package = self.runtime_package(key).ok_or(DomainError::NotInstalled)?;
        let name = entry_of(package, &connector).and_then(|entry| entry.host_name.clone());
        let project = project_of(package);
        let turn = authorizer.take_turn();
        let step = BegunStep::SignIn { login: login.clone(), turn, was_allowed: self.usable.contains(key) };
        let begun = Begun { package: key.clone(), entry: connector.entry_id.clone(), step };
        self.sign_ins.asked(begun.clone());
        let request = AuthorizationRequest {
            package: key.id.clone(),
            entry_id: connector.entry_id,
            name: name.ok_or(CustomizationError::NothingToAuthorize)?,
            project,
            connector: connector.name,
            login,
        };
        Ok(PendingAuthorization { authorizer, turn, begun, request })
    }

    /// Records a finished sign-in in the ledger. The credential stays with the authorizer.
    pub fn record_authorization(
        &mut self,
        granted: GrantedAuthorization,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        let GrantedAuthorization { begun, request, account } = granted;
        // The package may have gone while the user was signing in, or be at another service by now.
        let now = self.now_in_use();
        if !self.sign_ins.book(&begun, &now) {
            return Err(AuthorizationFailure::Cancelled.into());
        }
        let key = begun.package;
        let record = ConnectionRecordV1::ready(account, (&key.id, &key.scope), &request.entry_id, at)?;
        if !record.authorizes(&request.entry_id, &request.login, at) {
            // An account of another service, or one that is over already, connects nothing.
            return Err(AuthorizationFailure::from(SignInFault::StillWanted).into());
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
        let setup = setup_of(&launch.package, launch.entry()?);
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
                self.hear(&key, &word.entry, seen);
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
        !self.seen.is_empty()
    }
}
