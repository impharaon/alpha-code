//! What the Customization Center asks of connectors, on the engine.
//!
//! The managed engine is the one sandboxed host that runs connectors (ADR-040#host-code): this
//! process neither starts one beside it nor signs in for it. A sign-in is the engine's own as well;
//! it keeps the token under the name and address it reaches the connector by, so no credential comes
//! here. This side finds the connector, opens the service's page and waits for the user.
//!
//! An engine finds no connector of a package by itself: it is told of those that are on, in every folder it
//! has open where their package applies, and once more whenever it opens one or a package changes
//! (`packages/ui-mac/src/main/package-mcp-activation.ts` does the same). None is started for that.
//!
//! What an engine connects its conversations use, so it stays. A connector that was switched off is
//! switched on for whoever uses it here, and off again when nobody does any more.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::{CredentialRefEntry, CredentialUse};
use codepuppy_engine::{
    ConnectorSignIn, ConnectorState, ConnectorTimeouts, EngineConnectionHandle, EngineConnector, EngineReadError,
    LocalConnector, SignInState, prepare_engine_directory,
};
use codepuppy_extensions::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectorAuthorizerPort,
};
use codepuppy_extensions::definition::ConnectorEndpoint;
use codepuppy_extensions::process::{LocalProcess, ProcessPackage, Surroundings, local_process};
use codepuppy_platform::{BrowserOpener, HttpUrl};
use codepuppy_storage::ExtensionRuntimeSnapshotStore;
use serde_json::Value;

use super::engine::{ConnectorCredentials, ConnectorCredentialsUnavailable, EngineDemand, LazyEngine};
use crate::application::SidecarAnswers;
use crate::application::extensions_host::{
    CONNECTOR_NEEDS_SIGN_IN, CONNECTOR_OUT_OF_REACH, ConnectorInstance, ConnectorLaunch, ConnectorLauncher,
    ConnectorSignIns, ConnectorTurn,
};
use crate::runtime::{StartContext, StartFailure, StopReport};

/// The credentials of the installed packages and their connectors, for the one table an engine gets
/// (`execution-permissions.md` §3). The extensions host keeps them and knows of no engine; the account,
/// whose credentials are in the same table, knows of neither.
pub(super) struct PackagedCredentials(pub(super) SidecarAnswers);

impl ConnectorCredentials for PackagedCredentials {
    /// Whoever is signed in: a package is installed for everybody who uses this data root. One that the
    /// table cannot name is left out, and its connector says that it is missing.
    fn entries(&self, _epoch: AccountEpoch) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
        let held = self.0.package_credentials().ok_or(ConnectorCredentialsUnavailable)?;
        let named = held.into_iter().filter_map(|credential| {
            let given_to = CredentialUse::Package { key: credential.package };
            CredentialRefEntry::new(credential.path, credential.value, given_to).ok()
        });
        Ok(named.collect())
    }
}

/// The authorizer the ledger's connection records name for the engine's own sign-ins.
const HANDLER: &str = "mcp-oauth";
/// How often the engine is asked how far a sign-in is, as V1 does.
const SIGN_IN_POLL: Duration = Duration::from_secs(1);
/// The engine lets an attempt expire well before this.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How often a connector that is connecting is looked at.
const CONNECT_POLL: Duration = Duration::from_millis(200);
/// How long the engine may take to connect one (`packages/core/src/mcp/client.ts`).
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// Where a connector with a sign-in points while its package is out of use. Nothing answers there, and the
/// extension takes the address for a connector that is switched off (`NEUTRALIZED_MCP_SERVER` of
/// `packages/ui-mac/src/main/mcp-default-deny.ts`). To disconnect it would sign the user out.
const NOWHERE: &str = "http://127.0.0.1:1/codepuppy-mcp-disabled";

/// The connectors of the user's engine. Every call waits, so never on the UI thread.
pub struct EngineConnectors {
    engine: Arc<LazyEngine>,
    browser: Arc<dyn BrowserOpener>,
    /// The packages as the engine is given them: it knows a connector by the name in there.
    packages: ExtensionRuntimeSnapshotStore,
    /// The turn of the sign-in the user asked for last.
    turn: AtomicU64,
    /// The connectors this process switched on, each once for every instance that uses it.
    switched_on: Mutex<Vec<SwitchedOn>>,
    /// The connectors that were ended with their package, for when it is in use again.
    ended: Mutex<Vec<(Listing, SwitchedOn)>>,
    /// The connectors engines run because this process told them to.
    added: Mutex<BTreeSet<Added>>,
}

/// A connector the engine of `generation` was told to run in `folder`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Added {
    generation: u64,
    name: String,
    folder: String,
}

impl Added {
    fn new(engine: &EngineConnectionHandle, name: &str, folder: &CanonicalDirectory) -> Self {
        Self { generation: engine.generation().get(), name: name.to_owned(), folder: folder.as_str().to_owned() }
    }
}

/// Whether a package that is installed for `project` applies in `folder`.
fn applies(project: Option<&CanonicalDirectory>, folder: &CanonicalDirectory) -> bool {
    project.is_none_or(|project| Path::new(folder.as_str()).starts_with(project.as_str()))
}

/// Whether the engine runs nothing under the name of `listed`. That of a connector of an installed package it
/// knows from its start on, but switched off and pointing nowhere until it is told what the connector is
/// (`packages/ui-mac/src/main/codepuppy-config-injection.ts`).
fn is_free(listed: Option<&EngineConnector>) -> bool {
    listed.is_none_or(|listed| listed.state == ConnectorState::Disabled && !listed.signs_in())
}

/// What the engine calls the connector of `launch`.
fn name_of(launch: &ConnectorLaunch) -> Option<&str> {
    launch.entry()?.host_name.as_deref()
}

/// The connector of `launch` as a process that works in `folder`. `None` when it is none, or when
/// something it needs was not entered or is not on this computer.
fn process_of(launch: &ConnectorLaunch, folder: &CanonicalDirectory) -> Option<LocalConnector> {
    let ConnectorLaunch { package, connector, credentials, .. } = launch;
    let data = package.data_folder();
    let of = ProcessPackage {
        is_bundled: package.provider == "bundled",
        root: &package.package_root,
        data: data.to_str()?,
        executables: package.executables.as_ref(),
        option_defs: package.option_defs.as_ref(),
        options: &package.options,
        needs: &package.secrets,
    };
    let around = Surroundings {
        project: folder.as_str(),
        version: package
            .mcp_versions
            .as_ref()
            .and_then(|versions| versions.get(&connector.entry_id))
            .map(String::as_str),
        credentials,
        variable: &|name| std::env::var(name).ok(),
    };
    let LocalProcess { command, folder, environment, timeouts } =
        local_process(&launch.entry()?.entry, of, &around).ok()?;
    // It finds the folder there, as with the published host; one that cannot be made it may not even need.
    prepare_engine_directory(&data).ok();
    let timeouts = ConnectorTimeouts {
        startup: timeouts.startup_ms,
        catalog: timeouts.catalog_ms,
        execution: timeouts.execution_ms,
    };
    Some(LocalConnector { command, folder, environment, timeouts })
}

/// The address of a remote connector that is all there is to say about it: nothing is sent along, and it
/// needs no client of its own to sign in.
fn plain_address(launch: &ConnectorLaunch) -> Option<&str> {
    let ConnectorEndpoint::Http { url: Some(url), event_stream: false } = &launch.connector.endpoint else {
        return None;
    };
    let entry = &launch.entry()?.entry;
    let sends = entry.get("headers").and_then(Value::as_object).is_some_and(|headers| !headers.is_empty());
    (!sends && entry.pointer("/oauth/oauth").is_none()).then_some(url)
}

/// A connector that was off in the engine of `generation` until this process switched it on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SwitchedOn {
    generation: EngineGeneration,
    connector: EngineConnector,
}

/// How the engine knows a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listing {
    name: String,
    /// The project the package is installed for; `None` for one that applies everywhere.
    project: Option<CanonicalDirectory>,
}

/// How the engine knows the connector `entry` of `package` in the published `snapshot`.
fn listing(snapshot: &[u8], package: &str, entry: &str) -> Option<Listing> {
    let snapshot: Value = serde_json::from_slice(snapshot).ok()?;
    let packages = snapshot.get("packages")?.as_array()?;
    packages.iter().filter(|held| held.get("packageId").and_then(Value::as_str) == Some(package)).find_map(|held| {
        let entries = held.get("entries")?.as_array()?;
        let found = entries.iter().find(|held| held.pointer("/entry/id").and_then(Value::as_str) == Some(entry))?;
        let project = held.pointer("/scope/projectPath").and_then(Value::as_str);
        Some(Listing {
            name: found.get("hostName")?.as_str()?.to_owned(),
            project: project.and_then(|path| CanonicalDirectory::new(path).ok()),
        })
    })
}

impl EngineConnectors {
    pub fn new(
        engine: Arc<LazyEngine>,
        browser: Arc<dyn BrowserOpener>,
        packages: ExtensionRuntimeSnapshotStore,
    ) -> Self {
        Self {
            engine,
            browser,
            packages,
            turn: AtomicU64::new(0),
            switched_on: Mutex::default(),
            ended: Mutex::default(),
            added: Mutex::default(),
        }
    }

    /// Runs `call` on the user's engine, which is not reclaimed meanwhile. `None` when there is none
    /// to ask.
    fn on_engine<T>(&self, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        self.engine.on_connection(EngineDemand::user("customization.connector"), call)
    }

    fn switched_on(&self) -> MutexGuard<'_, Vec<SwitchedOn>> {
        self.switched_on.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One more instance uses `connector`. What is to be switched off after it, if this process
    /// switched the connector on: just now, or for another instance that still uses it.
    fn use_also(&self, connector: SwitchedOn, just_now: bool) -> Option<SwitchedOn> {
        let mut switched_on = self.switched_on();
        if !just_now && !switched_on.contains(&connector) {
            return None;
        }
        switched_on.push(connector.clone());
        Some(connector)
    }

    /// An instance does not use `switched` any more. Switches it off after the last of them, in the
    /// engine it was switched on in: with another one it is off, or that engine's own.
    fn switch_off(&self, switched: &SwitchedOn, listing: &Listing) -> StopReport {
        {
            let mut switched_on = self.switched_on();
            if let Some(at) = switched_on.iter().position(|held| held == switched) {
                switched_on.swap_remove(at);
            }
            if switched_on.contains(switched) {
                return StopReport::Released;
            }
        }
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::Recovery,
            ..EngineDemand::user("customization.connector")
        };
        let is_off = self.engine.on_connection_of(switched.generation, demand, |engine| {
            match engine.disconnect_connector(&switched.connector) {
                Ok(()) => true,
                // One the engine does not have any more is off as well.
                Err(EngineReadError::Refused) => {
                    let found = engine.connector(&listing.name, listing.project.as_ref());
                    found.is_ok_and(|found| found.is_none_or(|connector| connector.state == ConnectorState::Disabled))
                }
                Err(_) => false,
            }
        });
        if is_off.unwrap_or(true) { StopReport::Released } else { StopReport::Unconfirmed }
    }

    fn added(&self) -> MutexGuard<'_, BTreeSet<Added>> {
        self.added.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `engine` run the connector of `launch` in `folder`, as it is set now. One that runs under the same
    /// name without this process having said so stays as it is: it is from the user's own settings.
    fn add(
        &self,
        engine: &EngineConnectionHandle,
        launch: &ConnectorLaunch,
        folder: &CanonicalDirectory,
    ) -> Result<(), EngineReadError> {
        let Some(name) = name_of(launch) else { return Ok(()) };
        let listed = engine.connector(name, Some(folder))?;
        if let ConnectorEndpoint::Http { .. } = launch.connector.endpoint {
            return match plain_address(launch) {
                Some(address) if is_free(listed.as_ref()) => engine.add_remote_connector(name, address, Some(folder)),
                _ => Ok(()),
            };
        }
        let added = Added::new(engine, name, folder);
        let is_ours = self.added().contains(&added);
        if !is_free(listed.as_ref()) && !is_ours {
            return Ok(());
        }
        let Some(process) = process_of(launch, folder) else {
            return if is_ours { self.take_back(engine, &added, listed.as_ref()) } else { Ok(()) };
        };
        engine.add_local_connector(name, &process, folder)?;
        self.added().insert(added);
        // The engine leaves one that was ended or broke as it is.
        match engine.connector(name, Some(folder))? {
            Some(now) if matches!(now.state, ConnectorState::Disabled | ConnectorState::Failed) => {
                engine.connect_connector(&now)
            }
            _ => Ok(()),
        }
    }

    /// Ends what `engine` was told to run as `added`, and has it forget the credentials it got with it.
    fn take_back(
        &self,
        engine: &EngineConnectionHandle,
        added: &Added,
        listed: Option<&EngineConnector>,
    ) -> Result<(), EngineReadError> {
        if let Some(connector) = listed {
            if connector.state != ConnectorState::Disabled {
                engine.disconnect_connector(connector)?;
            }
            engine.remove_connector(connector)?;
        }
        self.added().remove(added);
        Ok(())
    }

    /// Has `engine` run in each of `folders` those of `on` whose package applies there. Of two under one
    /// name the one of the project counts.
    fn run(&self, engine: &EngineConnectionHandle, folders: &[CanonicalDirectory], on: &[&ConnectorLaunch]) {
        for folder in folders {
            let here = |launch: &&&ConnectorLaunch| applies(launch.project().as_ref(), folder);
            let of_project = |name: &str| {
                on.iter().filter(here).any(|other| other.project().is_some() && name_of(other) == Some(name))
            };
            for launch in on.iter().filter(here) {
                if launch.project().is_some() || !name_of(launch).is_some_and(of_project) {
                    // One the engine cannot be asked about says nothing about the others.
                    self.add(engine, launch, folder).ok();
                }
            }
        }
    }

    /// Runs `call` on the engine that runs now, if any does.
    fn on_running(&self, call: impl FnOnce(&EngineConnectionHandle)) {
        let Some(generation) = self.engine.running_generation() else { return };
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::Recovery,
            ..EngineDemand::user("customization.connector")
        };
        self.engine.on_connection_of(generation, demand, call);
    }

    /// Ends the connector of `turn` wherever `engine` runs it. With its transport the engine ends every call
    /// that is under way in it, and every form it asked the user to fill in (`packages/core/src/mcp`).
    fn end(&self, engine: &EngineConnectionHandle, turn: &ConnectorTurn) -> Result<(), EngineReadError> {
        let mut folders = engine.folders()?;
        folders.extend(engine.default_directory().filter(|own| !folders.contains(own)).cloned());
        for folder in folders.iter().filter(|folder| applies(turn.project.as_ref(), folder)) {
            let listed = engine.connector(&turn.name, Some(folder))?;
            let added = Added::new(engine, &turn.name, folder);
            if self.added().contains(&added) {
                self.take_back(engine, &added, listed.as_ref())?;
                continue;
            }
            // A process this one did not add is the user's own, from their settings.
            let on = listed.filter(|connector| !turn.is_local && connector.state != ConnectorState::Disabled);
            let Some(connector) = on else { continue };
            if connector.signs_in() {
                engine.point_connector(&connector, NOWHERE)?;
            } else {
                engine.disconnect_connector(&connector)?;
            }
            let listing = Listing { name: turn.name.clone(), project: turn.project.clone() };
            let ended = SwitchedOn { generation: engine.generation(), connector };
            self.ended.lock().unwrap_or_else(PoisonError::into_inner).push((listing, ended));
        }
        Ok(())
    }

    /// Brings back what [`Self::end`] took out of `engine` of the connector of `turn`. The sign-in is still
    /// there: the engine keeps it by the name and address of the connector.
    fn bring_back(&self, engine: &EngineConnectionHandle, turn: &ConnectorTurn) -> Result<(), EngineReadError> {
        let ended: Vec<_> = {
            let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
            ended.retain(|(_, held)| held.generation == engine.generation());
            ended.extract_if(.., |(of, _)| of.name == turn.name && of.project == turn.project).collect()
        };
        for (_, SwitchedOn { connector, .. }) in ended {
            match &turn.address {
                Some(address) if connector.signs_in() => engine.point_connector(&connector, address)?,
                _ => engine.connect_connector(&connector)?,
            }
        }
        Ok(())
    }

    fn is_turn(&self, turn: u64) -> bool {
        self.turn.load(Ordering::SeqCst) == turn
    }

    /// The connector a sign-in is for. An engine that runs since before the package was installed
    /// does not list it yet; it takes it as it runs, under the same name and address, so what is
    /// signed in to now is what it finds when it starts anew (`package-mcp-oauth.ts` does the same).
    fn to_sign_in(
        engine: &EngineConnectionHandle,
        listing: &Listing,
        url: &str,
    ) -> Result<EngineConnector, EngineReadError> {
        let find = || engine.connector(&listing.name, listing.project.as_ref());
        if let Some(found) = find()?.filter(EngineConnector::signs_in) {
            return Ok(found);
        }
        engine.add_remote_connector(&listing.name, url, listing.project.as_ref())?;
        find()?.ok_or(EngineReadError::Refused)
    }

    /// Shows the page of `sign_in` and waits for the user.
    fn wait_for_user(
        &self,
        engine: &EngineConnectionHandle,
        sign_in: &ConnectorSignIn,
        turn: u64,
    ) -> Result<(), AuthorizationFailure> {
        let page = HttpUrl::parse(&sign_in.page).map_err(|_| AuthorizationFailure::Refused)?;
        self.browser.open(&page).map_err(|_| AuthorizationFailure::Unreachable)?;
        let until = Instant::now() + SIGN_IN_LIMIT;
        while Instant::now() < until && self.is_turn(turn) {
            match engine.sign_in_state(sign_in).map_err(unanswered)? {
                SignInState::Pending => thread::sleep(SIGN_IN_POLL),
                SignInState::Complete => return Ok(()),
                SignInState::Failed => return Err(AuthorizationFailure::Refused),
                SignInState::Expired => break,
            }
        }
        Err(AuthorizationFailure::Cancelled)
    }
}

const fn unanswered(error: EngineReadError) -> AuthorizationFailure {
    match error {
        EngineReadError::Refused | EngineReadError::SessionNotFound => AuthorizationFailure::Refused,
        EngineReadError::Unavailable(_) | EngineReadError::Malformed => AuthorizationFailure::Unreachable,
    }
}

impl ConnectorAuthorizerPort for EngineConnectors {
    fn authorize(&self, request: &AuthorizationRequest) -> Result<AuthorizedAccount, AuthorizationFailure> {
        self.authorize_in_turn(self.take_turn(), request)
    }

    /// The engine keeps it and sends it.
    fn bearer(&self, _account: &AuthorizedAccount) -> Option<Redacted<String>> {
        None
    }
}

impl ConnectorSignIns for EngineConnectors {
    fn take_turn(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn authorize_in_turn(
        &self,
        turn: u64,
        request: &AuthorizationRequest,
    ) -> Result<AuthorizedAccount, AuthorizationFailure> {
        if !self.is_turn(turn) {
            return Err(AuthorizationFailure::Cancelled);
        }
        let Ok(RawReadOutcome::Bytes(snapshot)) = self.packages.read() else {
            return Err(AuthorizationFailure::Unreachable);
        };
        let listing = listing(&snapshot, request.package.as_str(), &request.entry_id);
        let listing = listing.ok_or(AuthorizationFailure::Unreachable)?;
        self.on_engine(|engine| {
            let connector = Self::to_sign_in(engine, &listing, &request.login.server_url).map_err(unanswered)?;
            let sign_in = engine.start_sign_in(&connector).map_err(unanswered)?;
            let ended = self.wait_for_user(engine, &sign_in, turn);
            if ended.is_err() {
                // It may have ended by itself, and the engine lets one expire that this cannot reach.
                engine.cancel_sign_in(&sign_in).ok();
            }
            ended
        })
        .unwrap_or(Err(AuthorizationFailure::Unreachable))?;
        Ok(AuthorizedAccount {
            handler_id: HANDLER.to_owned(),
            service_id: request.login.service_id.clone(),
            // The engine does not learn who signed in, and keeps one sign-in for each connector.
            account_label: request.connector.clone(),
            reuse_key: request.login.service_id.clone(),
            expires_at: None,
        })
    }
}

/// A connector the engine runs.
struct Connected {
    connectors: Arc<EngineConnectors>,
    listing: Listing,
    /// Set when it is only on for those who use it here.
    switched: Option<SwitchedOn>,
}

impl ConnectorInstance for Connected {
    fn answers(&self) -> bool {
        let found =
            self.connectors.on_engine(|engine| engine.connector(&self.listing.name, self.listing.project.as_ref()));
        matches!(found, Some(Ok(Some(connector))) if connector.state == ConnectorState::Connected)
    }

    /// What the user agreed to and signed in to stays: the next use connects it without asking. One
    /// the engine connected by itself its conversations use, so that goes when the engine does.
    fn stop(&self, _within_ms: u32) -> StopReport {
        let switched = self.switched.as_ref();
        switched.map_or(StopReport::Released, |switched| self.connectors.switch_off(switched, &self.listing))
    }
}

/// Has the engine run the connectors this process wants to know about.
pub struct EngineConnectorLauncher(pub Arc<EngineConnectors>);

impl ConnectorLauncher for EngineConnectorLauncher {
    fn launch(
        &self,
        launch: &ConnectorLaunch,
        context: &StartContext,
    ) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let out_of_reach = || StartFailure::clean(CONNECTOR_OUT_OF_REACH);
        let name = name_of(launch).ok_or_else(out_of_reach)?.to_owned();
        let listing = Listing { name, project: launch.project().or_else(|| launch.directory.clone()) };
        let ended = self.0.on_engine(|engine| {
            let listed = engine.connector(&listing.name, listing.project.as_ref())?;
            let folder = listing.project.as_ref().or(engine.default_directory());
            if let Some(folder) = folder.filter(|_| is_free(listed.as_ref())) {
                self.0.add(engine, launch, folder)?;
            }
            connect(engine, &listing, &|| context.cancel.is_cancelled())
        });
        // The engine does not know it yet, or cannot be asked: that says nothing about it.
        let Some(Ok(Some((found, just_now)))) = ended else { return Err(out_of_reach()) };
        match found.connector.state {
            ConnectorState::Connected => {
                let switched = self.0.use_also(found, just_now);
                Ok(Arc::new(Connected { connectors: Arc::clone(&self.0), listing, switched }))
            }
            ConnectorState::NeedsAuth => Err(StartFailure::clean(CONNECTOR_NEEDS_SIGN_IN)),
            ConnectorState::Failed | ConnectorState::Pending | ConnectorState::Disabled => {
                Err(StartFailure::clean("connector-not-connected"))
            }
        }
    }

    /// An engine that starts later is told in every folder it opens ([`Self::opened`]).
    fn follow(&self, turned: &[ConnectorTurn], on: &[ConnectorLaunch]) {
        let connectors = &self.0;
        connectors.on_running(|engine| {
            for turn in turned {
                // One the engine cannot be asked about says nothing about the others.
                if turn.is_on { connectors.bring_back(engine, turn) } else { connectors.end(engine, turn) }.ok();
            }
            let turned = |launch: &&ConnectorLaunch| turned.iter().any(|turn| name_of(launch) == Some(&turn.name));
            // One that went off may have stood in the way of another package's of the same name.
            let on: Vec<_> = on.iter().filter(turned).collect();
            if let (false, Ok(open)) = (on.is_empty(), engine.folders()) {
                connectors.run(engine, &open, &on);
            }
        });
    }

    fn opened(&self, folders: &[CanonicalDirectory], on: &[ConnectorLaunch]) {
        let connectors = &self.0;
        connectors.on_running(|engine| {
            connectors.run(engine, folders, &on.iter().collect::<Vec<_>>());
        });
    }
}

/// Has `engine` connect the connector and waits until it did or could not; says whether that switched
/// it on. `None` when the engine does not have it. One with a service to sign in with is the engine's
/// from then on: switching it off would sign the user out.
fn connect(
    engine: &EngineConnectionHandle,
    listing: &Listing,
    withdrawn: &dyn Fn() -> bool,
) -> Result<Option<(SwitchedOn, bool)>, EngineReadError> {
    let find = || engine.connector(&listing.name, listing.project.as_ref());
    let generation = engine.generation();
    let Some(connector) = find()? else { return Ok(None) };
    if connector.state == ConnectorState::Connected {
        return Ok(Some((SwitchedOn { generation, connector }, false)));
    }
    let was_off = connector.state == ConnectorState::Disabled && !connector.signs_in();
    if connector.state != ConnectorState::Pending {
        // Its state says how this ends, also when the answer does not come.
        engine.connect_connector(&connector).ok();
    }
    let until = Instant::now() + CONNECT_LIMIT;
    loop {
        let Some(connector) = find()? else { return Ok(None) };
        let is_connecting = connector.state == ConnectorState::Pending;
        if !is_connecting || withdrawn() || Instant::now() >= until {
            if is_connecting && was_off {
                // Nobody waits for it any more.
                engine.disconnect_connector(&connector).ok();
            }
            return Ok(Some((SwitchedOn { generation, connector }, was_off)));
        }
        thread::sleep(CONNECT_POLL);
    }
}
