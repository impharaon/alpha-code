//! What the Customization Center asks of connectors, on the engine.
//!
//! The managed engine is the one sandboxed host that runs connectors (ADR-040#host-code): this
//! process neither starts one beside it nor signs in for it. A sign-in is the engine's own as well;
//! it keeps the token under the name and address it reaches the connector by, so no credential comes
//! here. This side finds the connector, opens the service's page and waits for the user.
//!
//! An engine finds no connector of a package by itself: it is told of those that are on, in every folder it
//! has open where their package applies, and once more whenever it opens one or a package changes
//! (`packages/ui-mac/src/main/package-mcp-activation.ts` does the same). None is started for that. A prompt
//! does not overtake that: before one goes to a folder the engine has there what is on. What a
//! package changes is what an engine was told of it here: a connector the user set up under the same name, or
//! the one of another package, goes on as it is.
//!
//! What an engine connects its conversations use, so it stays. A connector that was switched off is
//! switched on for whoever uses it here, and off again when nobody does any more.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_engine::configuration::HandOver;
use codepuppy_engine::sidecar_wire::{CredentialRefEntry, CredentialUse};
use codepuppy_engine::{
    ConnectorSignIn, ConnectorState, ConnectorTimeouts, EngineConnectionHandle, EngineConnector, EngineReadError,
    ExchangeFailure, LocalConnector, SignInRefusal, SignInState, prepare_engine_directory,
};
use codepuppy_extensions::change::{
    ConnectorPlace, ConnectorRegistrations, ConnectorSpec, ConnectorSteps, EnableReason, FollowUp, ListedConnector,
    PrepareAction, SendOutcome, StartSteps, WantedConnector, start_and_wait,
};
use codepuppy_extensions::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectorAuthorizerPort, ConnectorOf, SignedIn,
};
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::connector_verdict::{CONNECTOR_NEEDS_SIGN_IN, CONNECTOR_OUT_OF_REACH};
use codepuppy_extensions::definition::ConnectorEndpoint;
use codepuppy_extensions::key::counts_in;
use codepuppy_extensions::local_app::NeededApp;
use codepuppy_extensions::mirrors::OwnSettings;
use codepuppy_extensions::process::{AppPlaces, LocalProcess, ProcessPackage, Surroundings, local_process};
use codepuppy_extensions::reach::{ConnectorReach, ConnectorService};
use codepuppy_extensions::sign_in::{
    AddressRefusal, SignInCourse, SignInFailure, SignInFault, SignInProgress, SignInSteps, SignInTurns,
};
use codepuppy_extensions::standing::Works;
use codepuppy_extensions::start::Starts;
use codepuppy_extensions::written::signed_in_by;
use codepuppy_platform::filesystem::read_named_file;
use codepuppy_platform::{BrowserOpener, HttpUrl, SystemClock};

use super::engine::{ConnectorCredentials, ConnectorCredentialsUnavailable, EngineDemand, LazyEngine};
use super::launches::ConnectorPrograms;
use crate::application::SidecarAnswers;
use crate::application::approval_desk::EgressDesk;
use crate::application::extensions_host::{
    ConnectorInstance, ConnectorLaunch, ConnectorLauncher, ConnectorTurn, ListedConnectors, PackageCredential,
};
use crate::runtime::{StartContext, StartFailure, StopReport};

/// The credentials of the installed packages and their connectors, for the one table an engine gets
/// (`execution-permissions.md` §3). The extensions host keeps them and knows of no engine; the account,
/// whose credentials are in the same table, knows of neither.
pub(super) struct PackagedCredentials(pub(super) SidecarAnswers);

impl ConnectorCredentials for PackagedCredentials {
    /// Whoever is signed in: a package is installed for everybody who uses this data root.
    fn entries(&self, _epoch: AccountEpoch) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
        self.0.package_credentials().map(named).ok_or(ConnectorCredentialsUnavailable)
    }

    fn entries_at_a_start(
        &self,
        _epoch: AccountEpoch,
    ) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
        self.0.package_credentials_at_a_start().map(named).ok_or(ConnectorCredentialsUnavailable)
    }
}

/// What is `held`, as the table of an engine names it. One that it cannot name is left out, and its connector says that it
/// is missing.
fn named(held: Vec<PackageCredential>) -> Vec<CredentialRefEntry> {
    let named = held.into_iter().filter_map(|credential| {
        let given_to = CredentialUse::Package { key: credential.package };
        CredentialRefEntry::new(credential.path, credential.value, given_to).ok()
    });
    named.collect()
}

/// The authorizer the ledger's connection records name for the engine's own sign-ins.
const HANDLER: &str = "mcp-oauth";
/// No file of settings of a package manager is larger.
const SETTINGS_MAX: u64 = 1024 * 1024;
/// Where a connector with a sign-in points while its package is out of use. Nothing answers there, and the
/// extension takes the address for a connector that is switched off (`NEUTRALIZED_MCP_SERVER` of
/// `packages/ext/host/main/mcp-default-deny.ts`). To disconnect it would sign the user out.
const NOWHERE: &str = "http://127.0.0.1:1/codepuppy-mcp-disabled";

/// The connectors of the user's engine. Every call waits, so never on the UI thread.
pub struct EngineConnectors {
    engine: Arc<LazyEngine>,
    browser: Arc<dyn BrowserOpener>,
    /// The sign-ins the user asked for.
    sign_ins: SignInTurns,
    /// How long is waited for an answer goes by it.
    clock: SystemClock,
    /// The connectors this process switched on, each once for every instance that uses it.
    switched_on: Mutex<Vec<SwitchedOn>>,
    /// The connectors engines were told of here; [`ConnectorRegistrations`] owns the decision on
    /// whether one is already registered, connects, looks again, or stays unclear.
    registrations: Mutex<ConnectorRegistrations>,
    /// Who goes on as soon as a name is free that was to change hands.
    when_free: OnceLock<Box<dyn Fn() + Send + Sync>>,
    reach: Mutex<Reach>,
    /// What lets connections through to where the connectors reach; `None` where nothing is asked about.
    egress: Option<Arc<EgressDesk>>,
}

/// Where connections of the engine and of commands go without a question for the sake of a connector.
#[derive(Default)]
struct Reach {
    of: ConnectorReach,
    /// The engine whose folders [`ConnectorReach::worked_in`] are.
    generation: u64,
}

fn place_of(engine: &EngineConnectionHandle, name: &str, folder: &CanonicalDirectory) -> ConnectorPlace {
    ConnectorPlace { generation: engine.generation(), name: name.to_owned(), folder: folder.clone() }
}

/// Translates what the engine listed for a connector into the domain's read-only fact.
const fn listed_of(listed: Option<&EngineConnector>) -> ListedConnector {
    match listed {
        None => ListedConnector::Absent,
        Some(listed) => match listed.state {
            ConnectorState::Disabled => ListedConnector::Disabled { signs_in: listed.signs_in() },
            ConnectorState::Pending => ListedConnector::Pending,
            ConnectorState::Connected => ListedConnector::Connected,
            ConnectorState::NeedsAuth => ListedConnector::NeedsSignIn,
            ConnectorState::Failed => ListedConnector::Failed,
        },
    }
}

/// How the engine says that the connector is which it lists as `found`.
fn said_by(found: &EngineConnector) -> Works {
    match found.state {
        ConnectorState::Connected => Works::Yes,
        ConnectorState::Pending => Works::Loading,
        ConnectorState::NeedsAuth => Works::NeedsSignIn,
        ConnectorState::Failed => Works::Failed(found.why().and_then(ConnectorFailure::in_words)),
        ConnectorState::Disabled => Works::Unseen,
    }
}

/// Translates the transport result of one write (`PUT` or `POST /connect`) into a domain fact.
const fn outcome_of(result: &Result<(), EngineReadError>) -> SendOutcome {
    match result {
        Ok(()) => SendOutcome::Ok,
        Err(EngineReadError::Unavailable(ExchangeFailure::NotSent(_)) | EngineReadError::Opening) => {
            SendOutcome::NotSent
        }
        Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(_))) => SendOutcome::Unconfirmed,
        Err(EngineReadError::Refused | EngineReadError::Malformed | EngineReadError::SessionNotFound) => {
            SendOutcome::Refused
        }
    }
}

fn remote_config_digest(address: &str) -> Sha256Digest {
    Sha256Digest::hash_bytes(format!("remote:{address}").as_bytes())
}

fn local_config_digest(process: &LocalConnector) -> Sha256Digest {
    let bytes = serde_json::to_vec(process).unwrap_or_default();
    Sha256Digest::hash_bytes(&bytes)
}

/// What a [`ConnectorLaunch`] resolves to for one engine folder.
enum ResolvedTarget {
    Remote(String),
    Local(LocalConnector),
    Skip,
    MissingLocal,
}

/// Whether the connector of `launch` is a service elsewhere, and no process of the engine's.
const fn is_remote(launch: &ConnectorLaunch) -> bool {
    matches!(launch.connector.endpoint, ConnectorEndpoint::Http { .. })
}

/// What the engine calls the connector of `launch`.
fn name_of(launch: &ConnectorLaunch) -> Option<&str> {
    launch.entry()?.host_name.as_deref()
}

/// Whether the connector of `launch` is the one of `on` that counts in `folder`: of two under one name that is the
/// one the folder has for itself.
fn counts(launch: &ConnectorLaunch, folder: &CanonicalDirectory, on: &[ConnectorLaunch]) -> bool {
    let own = launch.project();
    let is_nearer = |other: &ConnectorLaunch| own.is_none() && other.project().as_ref() == Some(folder);
    counts_in(own.as_ref(), folder) && !on.iter().any(|other| name_of(other) == name_of(launch) && is_nearer(other))
}

/// What the package of the connector the engine calls `name` in `folder` says of it. `None` when none that is on
/// brings it, or when it is a service elsewhere.
pub(super) fn programs_of(answers: &SidecarAnswers, name: &str, folder: &str) -> Option<ConnectorPrograms> {
    let (on, folder) = (answers.connectors_on()?, CanonicalDirectory::new(folder).ok()?);
    let launch = on.iter().find(|launch| name_of(launch) == Some(name) && counts(launch, &folder, &on))?;
    match &launch.connector.endpoint {
        ConnectorEndpoint::Stdio { command } | ConnectorEndpoint::LocalApp { command, .. } => {
            let needed = answers.programs_needed_by(&launch.package);
            Some(ConnectorPrograms { needed, command: command.clone(), is_contained: false })
        }
        ConnectorEndpoint::Container { .. } => Some(ConnectorPrograms { is_contained: true, ..Default::default() }),
        ConnectorEndpoint::Http { .. } => None,
    }
}

/// The connector of `launch` as a process that works in `folder`, with what `app` has for it. `None` when it is
/// none, or when something it needs was not entered or is not on this computer. `variable` reads what it may have of
/// the environment.
fn process_of(
    launch: &ConnectorLaunch,
    folder: &CanonicalDirectory,
    app: &AppPlaces,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Option<LocalConnector> {
    let ConnectorLaunch { package, connector, credentials, mirrors, .. } = launch;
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
    let text = |file: &Path| {
        let (_, content) = read_named_file(file, SETTINGS_MAX).ok()?;
        String::from_utf8(content).ok()
    };
    let user = OwnSettings { folder: Path::new(folder.as_str()), variable, file: &text };
    let mirrors = mirrors.map(|mirrors| mirrors.left_open_by(&user));
    let around = Surroundings {
        project: folder.as_str(),
        version: package
            .mcp_versions
            .as_ref()
            .and_then(|versions| versions.get(&connector.entry_id))
            .map(String::as_str),
        credentials,
        variable,
        app,
        mirrors: mirrors.as_ref(),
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
    let sends = entry.get("headers").and_then(serde_json::Value::as_object).is_some_and(|headers| !headers.is_empty());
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

impl EngineConnectors {
    pub fn new(engine: Arc<LazyEngine>, browser: Arc<dyn BrowserOpener>, egress: Option<Arc<EgressDesk>>) -> Self {
        Self {
            engine,
            browser,
            sign_ins: SignInTurns::default(),
            clock: SystemClock::new(),
            switched_on: Mutex::default(),
            registrations: Mutex::default(),
            when_free: OnceLock::new(),
            reach: Mutex::default(),
            egress,
        }
    }

    /// Runs `call` on the user's engine, which is not reclaimed meanwhile. `None` when there is none
    /// to ask.
    fn on_engine<T>(&self, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        self.engine.on_connection(EngineDemand::user("customization.connector"), call)
    }

    /// The same where `call` uses the connector of `launch`. A process works inside the fence of its engine.
    fn on_engine_for<T>(&self, launch: &ConnectorLaunch, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        if is_remote(launch) {
            return self.on_engine(call);
        }
        self.engine.on_connection_inside_the_fence(EngineDemand::user("customization.connector"), call)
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

    /// What is missing of the application on this computer that the connector of `launch` works in.
    fn missed_app(&self, generation: EngineGeneration, launch: &ConnectorLaunch) -> Option<ConnectorFailure> {
        let app = NeededApp::of(&launch.entry()?.entry)?;
        self.engine.app_state_in(generation, &app)?.fault().and_then(ConnectorFailure::of_code)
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
        if self.registrations().gives_way(&listing.name) {
            // The one that goes by it now is the user's.
            return StopReport::Released;
        }
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::Recovery,
            ..EngineDemand::user("customization.connector")
        };
        let is_off = self.engine.on_connection_of(switched.generation, demand, |engine| {
            match self.tell_of_ours(&listing.name, || engine.disconnect_connector(&switched.connector)) {
                Ok(()) => true,
                Err(EngineReadError::Refused) if self.registrations().gives_way(&listing.name) => true,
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

    fn reach(&self) -> MutexGuard<'_, Reach> {
        self.reach.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `is_there` is so of the service of a connector that is on, in a project that is open. Waits for
    /// neither the ledger nor the engine.
    pub fn reaches(&self, is_there: impl FnMut(&str) -> bool) -> bool {
        let mut reach = self.reach();
        if self.engine.running_generation().is_none_or(|runs| runs.get() != reach.generation) {
            reach.of.worked_in.clear();
        }
        reach.of.urls().any(is_there)
    }

    /// Has the connectors reach what `change` leaves them. Returns whether that is not all they did before.
    fn change_reach(&self, change: impl FnOnce(&mut Reach)) -> bool {
        let mut reach = self.reach();
        let before = reach.of.clone();
        change(&mut reach);
        before.urls().any(|url| reach.of.urls().all(|now| now != url))
    }

    /// Has connections that are open to a service no connector reaches any more end.
    fn end_unreached(&self) {
        self.egress.iter().for_each(|desk| desk.close_refused());
    }

    /// `engine` works in `folder` from now on. It is told of a connector there only after that: it may connect at
    /// once.
    fn works_in(&self, engine: &EngineConnectionHandle, folder: &CanonicalDirectory) {
        let generation = engine.generation().get();
        let leaves_any = self.change_reach(|reach| {
            if reach.generation != generation {
                reach.generation = generation;
                reach.of.worked_in.clear();
            }
            reach.of.worked_in.insert(folder.clone());
        });
        if leaves_any {
            self.end_unreached();
        }
    }

    fn registrations(&self) -> MutexGuard<'_, ConnectorRegistrations> {
        self.registrations.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `tell` tell an engine something of the connector called `name`, which an engine does to whatever goes by that
    /// then. So whose it is, is looked at once more right before, and nobody else gets it until the engine has answered:
    /// whoever gives it away meanwhile waits for nothing and hears when it is free. `Refused`, and nothing is told, where it
    /// `is_still` that one no more.
    pub(crate) fn tell<T, E: From<EngineReadError>>(
        &self,
        name: &str,
        is_still: impl FnOnce(&mut ConnectorRegistrations) -> bool,
        tell: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let _telling = {
            let mut known = self.registrations();
            if !is_still(&mut known) {
                return Err(EngineReadError::Refused.into());
            }
            known.tells(name);
            Telling { connectors: self, name }
        };
        tell()
    }

    /// Has an engine sign the user out of the connector of `request` as `sign_out` asks for it, where that `is_still` what
    /// goes by its name. No other is registered under that until it has answered.
    pub(crate) fn leave<T, E: From<EngineReadError>>(
        &self,
        request: &AuthorizationRequest,
        is_still: &dyn Fn() -> bool,
        sign_out: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let leaves = |known: &mut ConnectorRegistrations| {
            let leaves = is_still() && known.is_still(&request.name, &request.of);
            if leaves {
                known.leaves(&request.name);
            }
            leaves
        };
        self.tell(&request.name, leaves, sign_out)
    }

    /// The same of the connector of a package that goes by `name` for as long as the user has none of that name.
    fn tell_of_ours<T>(
        &self,
        name: &str,
        tell: impl FnOnce() -> Result<T, EngineReadError>,
    ) -> Result<T, EngineReadError> {
        self.tell(name, |known| !known.gives_way(name), tell)
    }

    /// Has `engine` connect the `connector` of a package, unless its name is the user's by now. An engine answers that once
    /// the start is over, and asks here for what it needs on the way. So nobody waits for it who gives the name away: one
    /// of theirs that is on is connected anyway.
    fn start(&self, engine: &EngineConnectionHandle, name: &str, connector: &EngineConnector) -> SendOutcome {
        outcome_of(&self.tell_of_ours(name, || Ok(())).and_then(|()| engine.connect_connector(connector)))
    }

    fn resolve_target(
        &self,
        engine: &EngineConnectionHandle,
        launch: &ConnectorLaunch,
        name: &str,
        folder: &CanonicalDirectory,
    ) -> ResolvedTarget {
        if let Some(address) = plain_address(launch) {
            ResolvedTarget::Remote(address.to_owned())
        } else if is_remote(launch) {
            ResolvedTarget::Skip
        } else if let Some(process) =
            process_of(launch, folder, &self.engine.app_places_in(engine.generation(), name), &|var| {
                self.engine.variable_of(engine.generation(), var)
            })
        {
            ResolvedTarget::Local(process)
        } else {
            ResolvedTarget::MissingLocal
        }
    }

    /// The connector of `launch` as it is started from `target`.
    fn wanted_of(launch: &ConnectorLaunch, target: &ResolvedTarget) -> WantedConnector {
        let setup = launch.turned_on().map(|turn| turn.setup);
        match target {
            ResolvedTarget::Remote(address) => WantedConnector::As(ConnectorSpec {
                project: launch.project(),
                setup,
                config: remote_config_digest(address),
                is_remote: true,
            }),
            ResolvedTarget::Local(process) => WantedConnector::As(ConnectorSpec {
                project: launch.project(),
                setup,
                config: local_config_digest(process),
                is_remote: false,
            }),
            ResolvedTarget::MissingLocal => WantedConnector::Incomplete,
            ResolvedTarget::Skip => WantedConnector::Untold,
        }
    }

    /// The folders `engine` has open. What was registered in one that is not any more went with it.
    fn folders(&self, engine: &EngineConnectionHandle) -> Result<Vec<CanonicalDirectory>, EngineReadError> {
        let before = self.registrations().places_of(engine.generation());
        let worked_in = self.reach().of.worked_in.clone();
        let mut folders = engine.folders()?;
        // The one it works in when it is told none may not be listed.
        let own = engine.default_directory().filter(|own| !folders.contains(own));
        folders.extend(own.filter(|own| before.iter().any(|place| place.folder == **own)).cloned());
        self.registrations().retain_folders(engine.generation(), &folders);
        let leaves_any = self.change_reach(|reach| {
            // One it opened since is not among them.
            reach.of.worked_in.retain(|folder| !worked_in.contains(folder) || folders.contains(folder));
        });
        if leaves_any {
            self.end_unreached();
        }
        Ok(folders)
    }

    /// Has `engine` have the connector of `launch` in `folder`, in the steps [`ConnectorRegistrations`] says.
    fn add(
        &self,
        engine: &EngineConnectionHandle,
        launch: &ConnectorLaunch,
        folder: &CanonicalDirectory,
        reason: EnableReason,
    ) -> Result<FollowUp, EngineReadError> {
        let Some(name) = name_of(launch) else { return Ok(FollowUp::Done) };
        self.works_in(engine, folder);
        let place = place_of(engine, name, folder);
        let mut steps =
            InFolder { connectors: self, engine, launch, name, folder, target: ResolvedTarget::Skip, listed: None };
        ConnectorRegistrations::enable(&self.registrations, &place, reason, &mut steps)
    }

    /// Has `engine` end the `connector` of a package it has under `name`, and forget what it was added with.
    fn take_off(
        &self,
        engine: &EngineConnectionHandle,
        name: &str,
        connector: &EngineConnector,
    ) -> Result<(), EngineReadError> {
        self.tell_of_ours(name, || {
            if connector.state != ConnectorState::Disabled {
                engine.disconnect_connector(connector)?;
            }
            engine.remove_connector(connector)
        })
    }

    /// Ends the process `engine` was told to run at `place`, and has it forget the credentials it got with it.
    fn take_back(
        &self,
        engine: &EngineConnectionHandle,
        place: &ConnectorPlace,
        listed: Option<&EngineConnector>,
    ) -> Result<(), EngineReadError> {
        if let Some(connector) = listed {
            self.take_off(engine, &place.name, connector)?;
        }
        self.registrations().remove(place);
        Ok(())
    }

    /// Ends the remote connector `engine` was told of at `place`, which keeps its sign-in.
    fn turn_off(
        &self,
        engine: &EngineConnectionHandle,
        place: &ConnectorPlace,
        listed: Option<&EngineConnector>,
    ) -> Result<(), EngineReadError> {
        let Some(connector) = listed else {
            self.registrations().remove(place);
            return Ok(());
        };
        self.tell_of_ours(&place.name, || {
            if connector.signs_in() {
                engine.point_connector(connector, NOWHERE)
            } else if connector.state != ConnectorState::Disabled {
                engine.disconnect_connector(connector)
            } else {
                Ok(())
            }
        })?;
        self.registrations().record_off(place);
        Ok(())
    }

    /// Has `engine` run in each of `folders` those of `on` that [count](counts) there and are `wanted` there.
    /// Returns only those whose domain decision asks for another check on a later turn.
    fn run<'a>(
        &self,
        engine: &EngineConnectionHandle,
        folders: &[CanonicalDirectory],
        on: &'a [ConnectorLaunch],
        wanted: impl Fn(&ConnectorLaunch, &CanonicalDirectory) -> bool,
    ) -> Vec<&'a ConnectorLaunch> {
        let mut ask_again = Vec::new();
        for folder in folders {
            let mut is_opening = false;
            for launch in on.iter().filter(|launch| counts(launch, folder, on) && wanted(launch, folder)) {
                // Who waited for the folder once need not wait for each connector.
                let step = if is_opening {
                    Err(EngineReadError::Opening)
                } else {
                    self.add(engine, launch, folder, EnableReason::Automatic)
                };
                match step {
                    Ok(FollowUp::AskAgain) => ask_again.push(launch),
                    Err(error) if error.is_silence() => {
                        is_opening |= error == EngineReadError::Opening;
                        ask_again.push(launch);
                    }
                    Ok(FollowUp::Done | FollowUp::Unclear) | Err(_) => {}
                }
            }
        }
        ask_again
    }

    /// What `engine` says of each of `on` as it is set now, by the folders it was told of it in, and of each connector
    /// that is there under a name of `written` and came with no package, by the folders it has open.
    fn listed(&self, engine: &EngineConnectionHandle, on: &[ConnectorLaunch], written: &[String]) -> ListedConnectors {
        let (mut said, mut own) = (vec![Vec::new(); on.len()], vec![(Vec::new(), Vec::new()); written.len()]);
        let folders = self.folders(engine);
        if folders.is_err() {
            own.iter_mut().for_each(|(_, accounts)| accounts.push(None));
        }
        for folder in folders.unwrap_or_default() {
            let is_owned = |launch: &ConnectorLaunch| {
                let Some(name) = name_of(launch) else { return false };
                let setup = launch.turned_on().map(|turn| turn.setup);
                self.registrations().is_owned_for_setup(
                    &place_of(engine, name, &folder),
                    launch.project().as_ref(),
                    setup,
                )
            };
            let here = on.iter().zip(&mut said).filter(|(launch, _)| counts(launch, &folder, on) && is_owned(launch));
            let mut here = here.peekable();
            // One request for all of them, and none where there is nothing to hear of.
            if here.peek().is_none() && written.is_empty() {
                continue;
            }
            let Ok(listed) = engine.connectors(&folder) else {
                own.iter_mut().for_each(|(_, accounts)| accounts.push(None));
                continue;
            };
            for (launch, said) in here {
                let Some(name) = name_of(launch) else { continue };
                let found = listed.get(name);
                let setup = launch.turned_on().map(|turn| turn.setup);
                let place = place_of(engine, name, &folder);
                let confirmed =
                    self.registrations().observe_listed(&place, launch.project().as_ref(), setup, listed_of(found));
                if confirmed && let Some(found) = found {
                    said.push(self.works(engine.generation(), launch, found));
                }
            }
            for (name, (said, accounts)) in written.iter().zip(&mut own) {
                let is_the_users = |found: &&EngineConnector| {
                    self.registrations().is_the_users(&place_of(engine, name, &folder), listed_of(Some(found)))
                };
                let Some(found) = listed.get(name).filter(is_the_users) else { continue };
                said.push(said_by(found));
                // No ledger has that, and it is so in every folder.
                if found.signs_in() && found.state != ConnectorState::NeedsAuth {
                    accounts.push(engine.is_signed_in(found).ok());
                }
            }
        }
        let own = own.into_iter().map(|(said, accounts)| (Works::of_folders(said), signed_in_by(accounts)));
        ListedConnectors {
            by: engine.generation(),
            of_packages: said.into_iter().map(Works::of_folders).collect(),
            written: own.collect(),
        }
    }

    /// How the connector of `launch` is that the engine of `generation` lists as `found`. A program that waits for its
    /// first use it lists as connected: what it offers is there, and it starts with that use
    /// (`packages/core/src/mcp/codepuppy-first-use.ts`).
    fn works(&self, generation: EngineGeneration, launch: &ConnectorLaunch, found: &EngineConnector) -> Works {
        // It answers without the application it works in, too, which the user may open any time.
        let misses_app = found.state == ConnectorState::Connected && self.missed_app(generation, launch).is_some();
        if misses_app { Works::Unseen } else { said_by(found) }
    }

    /// Runs `call` on the engine that runs now, if any does.
    fn on_running<T>(&self, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        let generation = self.engine.running_generation()?;
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::Recovery,
            ..EngineDemand::user("customization.connector")
        };
        self.engine.on_connection_of(generation, demand, call)
    }

    /// Ends the connector `name` of the package installed for `project` in `folder`, if `engine` runs it there.
    /// With its transport the engine ends every call that is under way in it, and every form it asked the user
    /// to fill in (`packages/core/src/mcp`).
    fn end(
        &self,
        engine: &EngineConnectionHandle,
        name: &str,
        project: Option<&CanonicalDirectory>,
        folder: &CanonicalDirectory,
    ) -> Result<(), EngineReadError> {
        let place = place_of(engine, name, folder);
        let Some(is_remote) = self.registrations().active_is_remote(&place, project) else {
            return Ok(());
        };
        let gives_way = || self.registrations().gives_way(name);
        if !gives_way() {
            let listed = engine.connector(name, Some(folder))?;
            let ended = if is_remote {
                self.turn_off(engine, &place, listed.as_ref())
            } else {
                self.take_back(engine, &place, listed.as_ref())
            };
            // The user may have given the name to one of theirs since.
            if ended.is_ok() || !gives_way() {
                return ended;
            }
        }
        engine.leave_connector(name, NOWHERE, folder)?;
        self.registrations().remove(&place);
        Ok(())
    }

    /// Has `engine` run in `folder` what of `on` [counts](counts) there, and nothing it was told of here that is
    /// not on any more. One request as long as it has all of that already, and none when there is nothing to have.
    fn prepare(&self, engine: &EngineConnectionHandle, folder: &CanonicalDirectory, on: &[ConnectorLaunch]) {
        let here: Vec<_> = on.iter().filter(|launch| counts(launch, folder, on)).collect();
        let active_here = self.registrations().active_in_folder(engine.generation(), folder);
        if here.is_empty() && active_here.is_empty() {
            return;
        }
        for (name, project) in &active_here {
            if !here.iter().any(|launch| name_of(launch) == Some(name.as_str()) && launch.project() == *project) {
                // One that cannot be ended now is told of again with the others that turned.
                self.end(engine, name, project.as_ref(), folder).ok();
            }
        }
        let Ok(listed) = engine.connectors(folder) else { return };
        for launch in here {
            let Some(name) = name_of(launch) else { continue };
            let target = self.resolve_target(engine, launch, name, folder);
            let place = place_of(engine, name, folder);
            let spec = match Self::wanted_of(launch, &target) {
                WantedConnector::As(spec) => spec,
                WantedConnector::Incomplete => {
                    self.add(engine, launch, folder, EnableReason::Automatic).ok();
                    continue;
                }
                WantedConnector::Untold => continue,
            };
            let action = self.registrations().decide_prepare(&place, &spec, listed_of(listed.get(name)));
            match action {
                PrepareAction::Skip => {}
                PrepareAction::Replace => {
                    if let Some(over) = listed.get(name) {
                        self.tell_of_ours(name, || engine.remove_connector(over)).ok();
                    }
                    self.add(engine, launch, folder, EnableReason::Automatic).ok();
                }
                PrepareAction::Enable => {
                    self.add(engine, launch, folder, EnableReason::Automatic).ok();
                }
            }
        }
    }

    /// Has `engine` follow `turned`, where `on` are all that are on now. Returns those that the domain
    /// says still need another pass in some folder.
    fn turn(
        &self,
        engine: &EngineConnectionHandle,
        turned: &[ConnectorTurn],
        on: &[ConnectorLaunch],
    ) -> Vec<ConnectorTurn> {
        let Ok(folders) = self.folders(engine) else { return turned.to_vec() };
        for turn in turned.iter().filter(|turn| !turn.is_on) {
            for folder in &folders {
                // One that cannot be ended here stays active in registrations, and says nothing about other folders.
                self.end(engine, &turn.name, turn.project.as_ref(), folder).ok();
            }
        }
        let is_of = |turn: &ConnectorTurn, launch: &ConnectorLaunch| {
            name_of(launch) == Some(&turn.name) && launch.project() == turn.project
        };
        let ask_again = self.run(engine, &folders, on, |launch, folder| {
            let Some(name) = name_of(launch) else { return false };
            let runs = self.registrations().is_owned_active(&place_of(engine, name, folder), launch.project().as_ref());
            // One that went off may have stood in the way of another package's of the same name.
            turned.iter().any(|turn| {
                let is_there = turn.name == name && counts_in(turn.project.as_ref(), folder);
                is_there && (!runs || turn.is_on && is_of(turn, launch))
            })
        });
        turned
            .iter()
            .filter(|turn| {
                if turn.is_on {
                    ask_again.iter().any(|launch| is_of(turn, launch))
                } else {
                    self.registrations().still_active_anywhere(
                        engine.generation(),
                        &folders,
                        &turn.name,
                        turn.project.as_ref(),
                    )
                }
            })
            .cloned()
            .collect()
    }

    /// The connector a sign-in is for. An engine that runs since before the package was installed
    /// does not list it yet; it takes it as it runs, under the same name and address, so what is
    /// signed in to now is what it finds when it starts anew (`package-mcp-oauth.ts` does the same).
    /// One that is off points nowhere, so it is switched on for the time
    /// of the sign-in; that it has to be ended again is said by its place. The engine is told of it only while it
    /// `is_still` what goes by its name.
    fn to_sign_in(
        &self,
        engine: &EngineConnectionHandle,
        request: &AuthorizationRequest,
        is_still: &dyn Fn() -> bool,
    ) -> Result<(EngineConnector, Option<ConnectorPlace>), EngineReadError> {
        let AuthorizationRequest { of, name, project, .. } = request;
        let ConnectorOf::Package { login, .. } = of else { return Ok((self.of_the_users(engine, name)?, None)) };
        if self.registrations().gives_way(name) {
            // It was asked for before the user gave the name to one of theirs, which it would be done with now.
            return Err(EngineReadError::Refused);
        }
        let url = login.server_url.as_str();
        let find = || engine.connector(name, project.as_ref());
        let add = |folder| {
            let is_ours = |known: &mut ConnectorRegistrations| is_still() && !known.gives_way(name);
            self.tell(name, is_ours, || engine.add_remote_connector(name, url, folder))
        };
        let spec =
            ConnectorSpec { project: project.clone(), setup: None, config: remote_config_digest(url), is_remote: true };
        for folder in self.folders(engine).unwrap_or_default() {
            let place = place_of(engine, name, &folder);
            if self.registrations().is_off_for(&place, project.as_ref()) {
                add(Some(&folder))?;
                self.registrations().record_confirmed(place.clone(), spec);
                let found = engine.connector(name, Some(&folder))?;
                return Ok((found.ok_or(EngineReadError::Refused)?, Some(place)));
            }
        }
        let (found, folder) = (find()?, project.as_ref().or(engine.default_directory()));
        let place = folder.map(|folder| place_of(engine, name, folder));
        if place.as_ref().is_some_and(|place| self.registrations().is_the_users(place, listed_of(found.as_ref()))) {
            return Err(EngineReadError::Refused);
        }
        if let Some(found) = found.filter(EngineConnector::signs_in) {
            return Ok((found, None));
        }
        add(project.as_ref())?;
        if let Some(place) = place {
            self.registrations().record_confirmed(place, spec);
        }
        Ok((find()?.ok_or(EngineReadError::Refused)?, None))
    }

    /// A sign-in switches nothing on for good, nor does a sign-out: its package does that once it may run. What
    /// [was off](Self::to_sign_in) at `place` is so again, unless a package has a connector of that name run there by now.
    fn off_again(
        &self,
        engine: &EngineConnectionHandle,
        request: &AuthorizationRequest,
        place: Option<&ConnectorPlace>,
    ) {
        if let Some(place) = place.filter(|place| self.registrations().is_on_for_a_sign_in(place)) {
            self.end(engine, &request.name, request.project.as_ref(), &place.folder).ok();
        }
    }

    /// Why nothing came of `request`, which ended with this `error`: what it was asked of may have lost its name to somebody
    /// else meanwhile.
    fn unanswered(&self, request: &AuthorizationRequest, error: &EngineReadError) -> AuthorizationFailure {
        let is_still = self.registrations().is_still(&request.name, &request.of);
        if is_still { unanswered(error) } else { AuthorizationFailure::Gone }
    }

    /// The connector the user wrote themselves as `name`, as `engine` has it from the configuration: nothing of it is told to
    /// it anew. A sign-in counts in every folder; it goes by the first where its service asks for one, and with none open by
    /// the one it works in when it is told none.
    fn of_the_users(&self, engine: &EngineConnectionHandle, name: &str) -> Result<EngineConnector, EngineReadError> {
        let is_the_users = |folder: &CanonicalDirectory, found: &EngineConnector| {
            self.registrations().is_the_users(&place_of(engine, name, folder), listed_of(Some(found)))
        };
        let find = |folder: &CanonicalDirectory| {
            let found = engine.connector(name, Some(folder))?.filter(EngineConnector::signs_in);
            found.filter(|found| is_the_users(folder, found)).ok_or(EngineReadError::Refused)
        };
        let mut theirs: Vec<_> = self.folders(engine)?.iter().filter_map(|folder| find(folder).ok()).collect();
        if theirs.is_empty() {
            return find(engine.default_directory().ok_or(EngineReadError::Refused)?);
        }
        let asks = theirs.iter().position(|found| found.state == ConnectorState::NeedsAuth);
        Ok(theirs.swap_remove(asks.unwrap_or_default()))
    }
}

fn unanswered(error: &EngineReadError) -> AuthorizationFailure {
    SignInFailure::saying(SignInFault::OutOfReach, &error.to_string()).into()
}

/// A connector of a package in one folder of `engine`, as that is told of it.
struct InFolder<'a> {
    connectors: &'a EngineConnectors,
    engine: &'a EngineConnectionHandle,
    launch: &'a ConnectorLaunch,
    name: &'a str,
    folder: &'a CanonicalDirectory,
    /// What it is started from, once that was asked.
    target: ResolvedTarget,
    /// As the engine had it when it was looked at last.
    listed: Option<EngineConnector>,
}

impl ConnectorSteps for InFolder<'_> {
    type Error = EngineReadError;

    fn look(&mut self) -> Result<ListedConnector, EngineReadError> {
        self.listed = self.engine.connector(self.name, Some(self.folder))?;
        Ok(listed_of(self.listed.as_ref()))
    }

    fn is_silence(error: &EngineReadError) -> bool {
        error.is_silence()
    }

    fn wanted(&mut self) -> WantedConnector {
        self.target = self.connectors.resolve_target(self.engine, self.launch, self.name, self.folder);
        EngineConnectors::wanted_of(self.launch, &self.target)
    }

    fn has_what_was_taken_back(&mut self) -> bool {
        self.connectors.engine.keeps_out_of_the_fence_of(self.engine.generation())
    }

    fn take_off(&mut self) -> Result<(), EngineReadError> {
        let listed = self.listed.as_ref();
        listed.map_or(Ok(()), |connector| self.connectors.take_off(self.engine, self.name, connector))
    }

    fn put(&mut self) -> SendOutcome {
        let Self { connectors, engine, name, folder, .. } = *self;
        let put = || match &self.target {
            ResolvedTarget::Remote(address) => engine.add_remote_connector(name, address, Some(folder)),
            ResolvedTarget::Local(process) => engine.add_local_connector(name, process, folder),
            ResolvedTarget::Skip | ResolvedTarget::MissingLocal => Err(EngineReadError::Refused),
        };
        outcome_of(&connectors.tell_of_ours(name, put))
    }

    fn connect(&mut self) -> SendOutcome {
        let listed = self.listed.as_ref();
        listed.map_or(SendOutcome::NotSent, |found| self.connectors.start(self.engine, self.name, found))
    }
}

/// A sign-in with the service of `connector` that began in `engine`.
struct BegunSignIn<'a> {
    connectors: &'a EngineConnectors,
    engine: &'a EngineConnectionHandle,
    connector: &'a EngineConnector,
    sign_in: ConnectorSignIn,
}

impl BegunSignIn<'_> {
    fn page(&self) -> Result<HttpUrl, SignInFault> {
        HttpUrl::parse(&self.sign_in.page).map_err(|_| SignInFault::OutOfReach)
    }
}

impl SignInSteps for BegunSignIn<'_> {
    fn takes_address(&self) -> Result<bool, SignInFault> {
        self.page().map(|_| self.sign_in.takes_page)
    }

    fn open(&self) -> Result<(), SignInFault> {
        self.connectors.browser.open(&self.page()?).map_err(|_| SignInFault::NoBrowser)
    }

    fn hand_in(&self, address: &str) -> Option<AddressRefusal> {
        self.engine.hand_in_page(&self.sign_in, address).err().map(|refused| match refused {
            SignInRefusal::Said(words) => AddressRefusal::in_words(&words),
            SignInRefusal::Read(_) => AddressRefusal::Unsaid,
        })
    }

    fn progress(&self) -> Result<SignInProgress, AuthorizationFailure> {
        let state = self.engine.sign_in_state(&self.sign_in).map_err(|error| unanswered(&error))?;
        Ok(match state {
            SignInState::Pending => SignInProgress::Pending,
            SignInState::Complete => SignInProgress::Complete,
            SignInState::Failed(words) => SignInProgress::Failed(words),
            SignInState::Expired => SignInProgress::Expired,
        })
    }

    fn give_up(&self) -> bool {
        self.engine.give_up_sign_in(&self.sign_in) == Ok(true)
    }

    fn is_taken_back(&self) -> bool {
        self.engine.took_back_before(self.connector, &self.sign_in)
    }

    fn connector(&self) -> Option<(ListedConnector, Option<String>)> {
        let now = self.engine.look_again(self.connector).ok().flatten()?;
        Some((listed_of(Some(&now)), now.why().map(str::to_owned)))
    }

    fn now(&self) -> MonotonicInstant {
        self.connectors.clock.monotonic()
    }
}

impl ConnectorAuthorizerPort for EngineConnectors {
    fn sign_out(
        &self,
        request: &AuthorizationRequest,
        is_still: &dyn Fn() -> bool,
    ) -> Result<bool, AuthorizationFailure> {
        let is_out = self.on_engine(|engine| {
            let (connector, was_off_at) = self.to_sign_in(engine, request, is_still)?;
            let is_out = self.leave(request, is_still, || engine.sign_out(&connector));
            self.off_again(engine, request, was_off_at.as_ref());
            is_out
        });
        is_out
            .ok_or(SignInFault::OutOfReach)?
            .map_err(|error| if is_still() { self.unanswered(request, &error) } else { AuthorizationFailure::Gone })
    }

    fn take_turn(&self) -> u64 {
        self.sign_ins.take()
    }

    fn authorize_in_turn(
        &self,
        turn: u64,
        request: &AuthorizationRequest,
        course: &SignInCourse,
    ) -> Result<SignedIn, AuthorizationFailure> {
        self.sign_ins.still(turn)?;
        let ended = self.on_engine(|engine| {
            let is_its_turn = || self.sign_ins.still(turn).is_ok();
            let (connector, was_off_at) =
                self.to_sign_in(engine, request, &is_its_turn).map_err(|error| self.unanswered(request, &error))?;
            let start = || engine.start_sign_in(&connector, course.now().is_anew());
            let is_still = |known: &mut ConnectorRegistrations| known.is_still(&request.name, &request.of);
            let sign_in = self.tell(&request.name, is_still, start);
            let sign_in = sign_in.map_err(|refused| match refused {
                SignInRefusal::Read(error) => self.unanswered(request, &error),
                SignInRefusal::Said(words) => AuthorizationFailure::in_words(&words),
            });
            let ended = sign_in.and_then(|sign_in| {
                let begun = BegunSignIn { connectors: self, engine, connector: &connector, sign_in };
                self.sign_ins.carry_out(turn, course, &begun)
            });
            self.off_again(engine, request, was_off_at.as_ref());
            ended
        });
        let is_confirmed = ended.unwrap_or_else(|| Err(SignInFault::OutOfReach.into()))?;
        let account = AuthorizedAccount {
            handler_id: HANDLER.to_owned(),
            service_id: request.service_id().to_owned(),
            // The engine does not learn who signed in, and keeps one sign-in for each connector.
            account_label: request.connector.clone(),
            reuse_key: request.service_id().to_owned(),
            expires_at: None,
        };
        Ok(SignedIn { account, is_confirmed })
    }
}

/// An engine is told something of the connector called `name`, for as long as this is there.
struct Telling<'a> {
    connectors: &'a EngineConnectors,
    name: &'a str,
}

impl Drop for Telling<'_> {
    fn drop(&mut self) {
        let is_free = self.connectors.registrations().answered(self.name);
        if let Some(go_on) = self.connectors.when_free.get().filter(|_| is_free) {
            go_on();
        }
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
        let ended = self.0.on_engine_for(launch, |engine| -> Result<_, EngineReadError> {
            let listed = engine.connector(&listing.name, listing.project.as_ref())?;
            let folder = listing.project.as_ref().or(engine.default_directory());
            if let Some(folder) = folder {
                let place = place_of(engine, &listing.name, folder);
                if self.0.registrations().is_the_users(&place, listed_of(listed.as_ref())) {
                    // That one works says nothing about this one.
                    return Ok(None);
                }
                let target = self.0.resolve_target(engine, launch, &listing.name, folder);
                let listed = listed_of(listed.as_ref());
                let needs_enable = match EngineConnectors::wanted_of(launch, &target) {
                    WantedConnector::As(spec) => self.0.registrations().launch_needs_enable(&place, &spec, listed),
                    WantedConnector::Incomplete | WantedConnector::Untold => listed.is_free(),
                };
                if needs_enable && self.0.add(engine, launch, folder, EnableReason::UserRequest)? == FollowUp::Unclear {
                    return Ok(None);
                }
            }
            let started = start_and_wait(&StartHere { connectors: &self.0, engine, listing: &listing, context })?;
            let switched_on = |connector| SwitchedOn { generation: engine.generation(), connector };
            Ok(started.map(|(connector, just_now)| (switched_on(connector), just_now)))
        });
        // The engine does not know it yet, or cannot be asked: that says nothing about it.
        let Some(Ok(Some((found, just_now)))) = ended else { return Err(out_of_reach()) };
        // It answers without the application it works in, too, and only its tools fail then.
        let missed = self.0.missed_app(found.generation, launch);
        let failure = found.connector.why().and_then(ConnectorFailure::in_words);
        match found.connector.state {
            ConnectorState::Connected => {
                let switched = self.0.use_also(found, just_now);
                if let Some(missed) = missed {
                    switched.map(|switched| self.0.switch_off(&switched, &listing));
                    return Err(StartFailure::clean(missed.code()));
                }
                Ok(Arc::new(Connected { connectors: Arc::clone(&self.0), listing, switched }))
            }
            ConnectorState::NeedsAuth => Err(StartFailure::clean(CONNECTOR_NEEDS_SIGN_IN)),
            ConnectorState::Failed | ConnectorState::Pending | ConnectorState::Disabled => {
                let first = ConnectorFailure::first_of(failure, missed);
                Err(StartFailure::clean(first.map_or("connector-not-connected", ConnectorFailure::code)))
            }
        }
    }

    fn present(&self) -> Option<EngineGeneration> {
        self.0.engine.running_generation()
    }

    fn engines(&self) -> Vec<EngineGeneration> {
        self.0.engine.there()
    }

    fn between_engines(&self, work: &mut dyn FnMut()) -> bool {
        self.0.engine.between_engines(work)
    }

    fn starts(&self) -> Arc<Starts> {
        self.present().map(|generation| self.0.engine.starts_in(generation)).unwrap_or_default()
    }

    /// The engine starts it anew whatever became of the start before, and answers once that is over. Nobody waits that
    /// long for one that takes minutes, and it goes on all the same.
    fn start_again(&self, name: &str, folder: &CanonicalDirectory) -> bool {
        let sent = self.0.on_running(|engine| {
            let connector = engine.connector(name, Some(folder)).ok().flatten()?;
            Some(outcome_of(&engine.connect_connector(&connector)))
        });
        matches!(sent.flatten(), Some(SendOutcome::Ok | SendOutcome::Unconfirmed))
    }

    fn listed(&self, on: &[ConnectorLaunch], written: &[String]) -> Option<ListedConnectors> {
        self.0.engine.glance(self.present()?, |engine| self.0.listed(engine, on, written))
    }

    /// An engine that starts later is told in every folder it opens ([`Self::opened`]).
    fn follow(&self, turned: &[ConnectorTurn], on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
        let connectors = &self.0;
        let left = connectors.on_running(|engine| connectors.turn(engine, turned, on));
        // One that runs and could not be asked has them all as they were.
        let is_gone = || connectors.engine.running_generation().is_none();
        left.unwrap_or_else(|| if is_gone() { Vec::new() } else { turned.to_vec() })
    }

    fn load_packages(&self, builtin: serde_json::Map<String, serde_json::Value>, is_new: bool) -> Option<u64> {
        self.0.engine.load_packages(builtin, is_new)
    }

    fn hand_over_configuration(
        &self,
        builtin: serde_json::Map<String, serde_json::Value>,
        written: &BTreeMap<String, Sha256Digest>,
    ) -> HandOver {
        self.0.engine.hand_over_configuration(builtin, written)
    }

    fn leave_to_the_user(&self, written: BTreeMap<String, Sha256Digest>) -> BTreeMap<String, Sha256Digest> {
        self.0.registrations().leave_to_the_user(written)
    }

    fn when_free(&self, go_on: Box<dyn Fn() + Send + Sync>) {
        // Whoever is there already goes on for all of them.
        self.0.when_free.set(go_on).ok();
    }

    fn runs(&self, turn: &ConnectorTurn, folder: &CanonicalDirectory) -> bool {
        self.0.engine.running_generation().is_some_and(|generation| {
            let place = ConnectorPlace { generation, name: turn.name.clone(), folder: folder.clone() };
            self.0.registrations().is_known_for(&place, turn.project.as_ref())
        })
    }

    fn opened(&self, folders: &[CanonicalDirectory], on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
        let ask_again = self.0.on_running(|engine| self.0.run(engine, folders, on, |_, _| true));
        ask_again.unwrap_or_default().into_iter().filter_map(ConnectorLaunch::turned_on).collect()
    }

    fn prepare(&self, folder: &CanonicalDirectory, on: &[ConnectorLaunch]) {
        self.0.on_running(|engine| {
            self.0.works_in(engine, folder);
            self.0.prepare(engine, folder, on);
        });
    }

    fn serve(&self, on: Vec<ConnectorService>) {
        if self.0.change_reach(|reach| reach.of.on = on) {
            self.0.end_unreached();
        }
    }

    fn show(&self, folders: BTreeSet<CanonicalDirectory>) -> bool {
        self.0.change_reach(|reach| reach.of.shown = folders)
    }

    fn end_unreached(&self) {
        self.0.end_unreached();
    }
}

/// A connector that is started for whoever uses it here.
struct StartHere<'a> {
    connectors: &'a EngineConnectors,
    engine: &'a EngineConnectionHandle,
    listing: &'a Listing,
    context: &'a StartContext,
}

impl StartSteps for StartHere<'_> {
    type Found = EngineConnector;
    type Error = EngineReadError;

    fn find(&self) -> Result<Option<(ListedConnector, EngineConnector)>, EngineReadError> {
        let found = self.engine.connector(&self.listing.name, self.listing.project.as_ref())?;
        let ours = found.filter(|_| !self.connectors.registrations().gives_way(&self.listing.name));
        Ok(ours.map(|found| (listed_of(Some(&found)), found)))
    }

    fn start(&self, found: &EngineConnector) -> SendOutcome {
        self.connectors.start(self.engine, &self.listing.name, found)
    }

    fn end(&self, found: &EngineConnector) {
        self.connectors.tell_of_ours(&self.listing.name, || self.engine.disconnect_connector(found)).ok();
    }

    fn is_made(&self) -> bool {
        let folder = self.listing.project.as_ref().or(self.engine.default_directory());
        folder.is_some_and(|folder| {
            self.connectors.engine.contains_in(self.engine.generation(), folder.as_str(), &self.listing.name)
        })
    }

    fn is_given_up(&self) -> bool {
        self.context.cancel.is_cancelled()
    }

    fn now(&self) -> MonotonicInstant {
        self.connectors.clock.monotonic()
    }

    fn pause(&self, time: Duration) {
        thread::sleep(time);
    }
}
