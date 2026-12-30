//! The host's part in the start of a connector (family 3 of the sidecar pipe): the launchers of the
//! installation, the programs of the user a package says it needs, a way out of the fence whose connections are
//! told apart from every other's, the pinned files, where the application of the user listens that a connector
//! works in, and the container another one runs in. The engine does the rest itself, inside its fence.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::{LeaseId, Redacted};
use codepuppy_engine::sidecar_wire::{
    AppEndpoints, ConnectorLaunchReply, ConnectorLaunchRequest, ConnectorWay, ConnectorWayOut, ConnectorWays,
    ContainerStart, EgressEvidence, LaunchHolding, LaunchIdentity, LaunchSnapshot, LauncherEnvironment,
    PinnedFileDelivery, PinnedFileProgress, PinnedFileRequest, PinnedFileSource, PreparationPhase, RuntimeDependencies,
};
use codepuppy_extensions::container::DockerState;
use codepuppy_extensions::local_app::{AppPlacesNow, AppState, NeededApp, let_to};
use codepuppy_extensions::process::AppPlaces;
use codepuppy_extensions::programs::brought_along;
use codepuppy_extensions::start::{Diagnosis, Starts};
use codepuppy_platform::addon_runners::AddonRunners;
use codepuppy_platform::filesystem::read_named_file;
use codepuppy_platform::process::EndState;
use codepuppy_platform::programs::locate_program;
use codepuppy_platform::proxy::{EgressHost, EgressProxyHost, LoopbackEndpoint, PluginMcpConnector, ProxyFence};
use codepuppy_settings::WrittenAddress;

use super::computer::ComputerDriver;
use super::containers::{ContainerSurroundings, LinePipe};
use super::local_reach::LocalReach;
use super::pinned_files::{NotThere, PinnedFiles};
use super::services::{Declared, Services};
use crate::runtime::lock;

/// What an installed package says of a connector of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ConnectorPrograms {
    /// The programs of the user it needs.
    pub needed: Vec<String>,
    pub command: Vec<Option<String>>,
    /// It runs in a container.
    pub is_contained: bool,
}

/// In place of the package of a connector the user wrote themselves. A package has its source in its name (`acme:notes`).
const OF_THE_USER: &str = "written";

/// The proxy the connectors of an engine leave through.
pub(super) struct Proxied {
    pub proxy: Arc<EgressProxyHost>,
    pub port: u16,
    /// Of the engine.
    pub fence: ProxyFence,
}

/// What an answer needs of the engine that asks.
pub(super) struct AskingLaunch<'a> {
    /// What its package says of a connector.
    pub programs: &'a dyn Fn(&LaunchIdentity) -> Option<ConnectorPrograms>,
    /// Hears what became of each connection of a start.
    pub report: Arc<dyn Fn(EgressEvidence) + Send + Sync>,
    /// Whether what runs in its fence may put something at a place.
    pub may_write: &'a dyn Fn(&Path) -> bool,
    /// Opens a stream to it.
    pub opens: &'a dyn Fn() -> Option<Arc<dyn LinePipe>>,
}

/// The way out of one start.
struct Leaving {
    lease: LeaseId,
    credential: Redacted<String>,
    /// Its connections are reported while it stands.
    is_reported: Arc<AtomicBool>,
    /// It is that of a container.
    is_contained: bool,
}

/// How much is read of what the engine wrote down of a start. Of one that said more than that the user is told what the
/// engine named.
const MOST_WRITTEN_DOWN: u64 = 16 * 1024 * 1024;

/// The starts of the connectors of one engine, from before the engine runs until it is gone.
pub(super) struct Launches {
    files: Arc<PinnedFiles>,
    /// `None` for an installation without launchers: its packages run with what the user has.
    services: Option<Services>,
    home: PathBuf,
    /// `None` where connectors leave as the user set up.
    proxied: Option<Proxied>,
    computer: Arc<ComputerDriver>,
    /// The starts that may call the computer driver.
    drives: Mutex<HashSet<LaunchIdentity>>,
    reach: Arc<LocalReach>,
    /// The starts in a container.
    contained: Mutex<HashSet<LaunchIdentity>>,
    /// Where the last start of each connector stands.
    starts: Mutex<Arc<Starts>>,
    /// The starts whose connections are reported.
    leaving: Mutex<HashMap<LaunchIdentity, Leaving>>,
    /// The ways to connectors on this computer the engine was told of last, and how often it was.
    ways: Mutex<(u64, ConnectorWays)>,
    /// The requests for files that are not answered, each while its flag stands.
    wanted: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl Launches {
    pub fn new(
        files: Arc<PinnedFiles>,
        services: Option<Services>,
        home: PathBuf,
        proxied: Option<Proxied>,
        computer: Arc<ComputerDriver>,
        reach: Arc<LocalReach>,
    ) -> Self {
        Self {
            files,
            services,
            home,
            proxied,
            computer,
            drives: Mutex::default(),
            reach,
            contained: Mutex::default(),
            starts: Mutex::default(),
            leaving: Mutex::default(),
            ways: Mutex::default(),
            wanted: Mutex::default(),
        }
    }

    /// The launchers the engine is started with.
    pub fn launchers(&self) -> Option<&LauncherEnvironment> {
        self.services.as_ref().map(Services::launchers)
    }

    /// The same programs for the installation an extension declares, once they were found to be what was packed.
    pub fn addon_runners(&self) -> Option<AddonRunners> {
        self.services.as_ref().and_then(Services::addon_runners)
    }

    /// What the installation has for the process of `connector`.
    pub fn app_places(&self, connector: &str) -> AppPlaces {
        self.services.as_ref().map(|services| services.app_places(connector)).unwrap_or_default()
    }

    /// Notes where a start stands. Whether it stopped there: something may be written down of it then.
    pub fn changed(&self, snapshot: &LaunchSnapshot) -> bool {
        let start = snapshot.start();
        let has_stopped = start.obstacle().is_some();
        Arc::make_mut(&mut lock(&self.starts)).hear(start, snapshot.sequence) && has_stopped
    }

    /// Reads what the engine wrote down of the start `identity`, which stopped.
    pub fn look_into(&self, identity: &LaunchIdentity) {
        let Some(root) = self.launchers().map(LauncherEnvironment::runtime_root) else { return };
        let (file, of) = (identity.transcript(root), identity.start());
        let written = read_named_file(&file, MOST_WRITTEN_DOWN).ok();
        if let Some(diagnosis) = written.and_then(|(_, written)| Diagnosis::read(&written, file, &of)) {
            Arc::make_mut(&mut lock(&self.starts)).learn(&of, diagnosis);
        }
    }

    /// The last start of each connector.
    pub fn starts(&self) -> Arc<Starts> {
        Arc::clone(&lock(&self.starts))
    }

    /// Whether `identity` is the last start of its connector.
    fn is_current(&self, identity: &LaunchIdentity) -> bool {
        lock(&self.starts).is_last(&identity.start())
    }

    /// A start gave back what it had. A connector that runs goes on leaving the way it was started with, and
    /// only its connections are nobody's any more.
    pub fn ended(&self, holding: LaunchHolding, identity: &LaunchIdentity) {
        match holding {
            LaunchHolding::Egress => {
                let left = lock(&self.leaving).remove(identity);
                if let Some(leaving) = left {
                    self.leaves_no_more(&leaving);
                }
            }
            LaunchHolding::ComputerHost => {
                if lock(&self.drives).remove(identity) {
                    self.computer.take_back([identity]).tell_aside();
                }
            }
            LaunchHolding::Container => {
                if lock(&self.contained).contains(identity) {
                    self.reach.containers.give_back(|of| of == identity);
                }
            }
        }
    }

    /// The connections of a start are nobody's any more. One in a container gives its way out back when
    /// it ends, so nothing leaves by it from here on, and what it holds open is closed.
    fn leaves_no_more(&self, leaving: &Leaving) {
        leaving.is_reported.store(false, Ordering::SeqCst);
        if let Some(Proxied { proxy, .. }) = self.proxied.as_ref().filter(|_| leaving.is_contained) {
            proxy.revoke_lease(leaving.lease);
        }
    }

    /// Gives the engine a way to those of the user's connectors that `read` finds on this computer, which its fence
    /// keeps it from: to that one address and port each, by a pass no other program is shown. One that is not among
    /// them any more leads nowhere from here on. `tell` is not called when the engine knows them all. The user agreed
    /// to each by writing it. Read, bound and told one after another, so no older configuration comes last.
    pub fn ways_to(
        &self,
        read: impl FnOnce() -> Option<BTreeMap<String, WrittenAddress>>,
        tell: impl FnOnce(u64, ConnectorWays),
    ) {
        let (Some(Proxied { proxy, port, fence }), Ok(package)) = (&self.proxied, PackageId::new(OF_THE_USER)) else {
            return;
        };
        let mut told = lock(&self.ways);
        // The passes of an engine end with the start of the next one, which has its own by the same names.
        let Some(addresses) = read().filter(|_| proxy.current_fence() == *fence) else { return };
        let way = |(name, address): (&String, &WrittenAddress)| {
            // The engine opens no tunnel to one (`plugin-mcp-sender.ts`), so none by `https`.
            let url = Some(address.url.expose_secret()).filter(|url| url.starts_with("http:"))?;
            let endpoint = LoopbackEndpoint::parse(url).ok()?;
            let endpoint = LoopbackEndpoint { is_event_stream: address.is_event_stream, ..endpoint };
            let connector = PluginMcpConnector { package: package.clone(), entry: name.clone() };
            let bound = proxy.bind_plugin_mcp(*fence, connector, endpoint, address.revision).ok()?;
            let way = ConnectorWay {
                package_id: package.as_str().to_owned(),
                entry_id: name.clone(),
                generation: fence.engine_generation.get().to_string(),
                definition_digest: format!("sha256:{}", address.revision.to_hex()),
                server_url: address.url.clone(),
                proxy_url: format!("http://127.0.0.1:{port}"),
                proxy_authorization: bound.minted.proxy_authorization(),
            };
            Some((name.clone(), [way]))
        };
        let ways: ConnectorWays = addresses.iter().filter_map(way).collect();
        let (revision, known) = &mut *told;
        if *known == ways {
            return;
        }
        for gone in known.keys().filter(|name| !ways.contains_key(*name)) {
            proxy.revoke_connector(&package, Some(gone));
        }
        *revision = revision.saturating_add(1);
        known.clone_from(&ways);
        tell(*revision, ways);
    }

    /// The engine waits for the container of `identity` from here on, and may give it back.
    pub fn awaits_container(&self, identity: &LaunchIdentity) {
        let mut contained = lock(&self.contained);
        contained.retain(|known| self.reach.containers.holds(|of| of == known));
        contained.insert(identity.clone());
        if let Some(leaving) = lock(&self.leaving).get_mut(identity) {
            leaving.is_contained = true;
        }
        self.reach.containers.awaits(identity);
    }

    /// Whether a container is made or runs for the connector `name` in `folder`.
    pub fn contains(&self, folder: &str, name: &str) -> bool {
        let contained = lock(&self.contained);
        let is_it = |of: &LaunchIdentity| of.directory == folder && of.server == name && contained.contains(of);
        self.reach.containers.holds(is_it)
    }

    /// Takes away what a run of this app that crashed left in Docker, if a Docker answers.
    pub fn clean_up(&self, may_write: &dyn Fn(&Path) -> bool) {
        self.reach.containers.clean_up(may_write);
    }

    /// How it is with the Docker some connectors run in.
    pub fn docker_state(&self, may_write: &dyn Fn(&Path) -> bool) -> Option<DockerState> {
        self.reach.containers.state(may_write)
    }

    /// How it is with the application a connector works in.
    pub fn app_state(&self, app: &NeededApp<'_>, may_write: &dyn Fn(&Path) -> bool) -> Option<AppState> {
        self.reach.app_state(app, may_write)
    }

    /// The engine waits for the answer to its `request` for a file from here on.
    pub fn awaits(&self, request: u64) {
        lock(&self.wanted).insert(request, Arc::new(AtomicBool::new(true)));
    }

    /// It does not any more.
    pub fn cancelled(&self, request: u64) {
        if let Some(wanted) = lock(&self.wanted).get(&request) {
            wanted.store(false, Ordering::SeqCst);
        }
    }

    /// The engine is gone: nobody waits for anything. Ends what it has in hand and waits for that, each for as long as
    /// this app stays for it since it was told so first. What has not ended then is known here until it has.
    pub fn close(&self) -> EndState {
        // Whoever has one brought here has its flag as well, and lets go of it when that ends.
        let is_brought = |flag: &Arc<AtomicBool>| Arc::strong_count(flag) > 1;
        let files = {
            let mut wanted = lock(&self.wanted);
            wanted.values().for_each(|flag| flag.store(false, Ordering::SeqCst));
            wanted.retain(|_, flag| is_brought(flag));
            if wanted.is_empty() { EndState::Ended } else { EndState::StillThere }
        };
        for (_, leaving) in lock(&self.leaving).drain() {
            self.leaves_no_more(&leaving);
        }
        // Also those that were given back and are not gone yet.
        let contained = lock(&self.contained).clone();
        self.reach.containers.give_back(|of| contained.contains(of));
        let drives = std::mem::take(&mut *lock(&self.drives));
        let driver = self.computer.take_back(&drives).tell_all();
        files.and(driver).and(self.reach.containers.wait_gone(|of| contained.contains(of)))
    }

    /// Answers what the start of a connector asks.
    pub fn answer(&self, asked: &ConnectorLaunchRequest, by: &AskingLaunch<'_>) -> ConnectorLaunchReply {
        match asked {
            ConnectorLaunchRequest::ResolveAssets => self.assets(),
            ConnectorLaunchRequest::RuntimeDependencies { identity } => ConnectorLaunchReply::Dependencies(
                (by.programs)(identity).map_or_else(RuntimeDependencies::default, |of| {
                    dependencies(&of, |program| locate_program(program, &self.home))
                }),
            ),
            ConnectorLaunchRequest::BeginEgress { identity } => self.begin_egress(identity, Arc::clone(&by.report)),
            ConnectorLaunchRequest::AppEndpoints { identity, app } => self.app_endpoints(identity, &app.bundle_id, by),
            ConnectorLaunchRequest::ContainerStart { identity, start, asked } => {
                self.start_container(identity, start, *asked, by)
            }
            ConnectorLaunchRequest::CuaHostGrant { identity } => self.computer_host(identity),
        }
    }

    fn assets(&self) -> ConnectorLaunchReply {
        match self.services.as_ref().and_then(Services::checked) {
            Some(launchers) => ConnectorLaunchReply::Assets(Box::new(launchers.clone())),
            None => ConnectorLaunchReply::Failed(String::from("the bundled launchers are not what was packed")),
        }
    }

    /// Where the connector of `identity` [is let to](let_to), which works in the application `bundle`.
    fn app_endpoints(&self, identity: &LaunchIdentity, bundle: &str, by: &AskingLaunch<'_>) -> ConnectorLaunchReply {
        let is_contained = (by.programs)(identity).is_some_and(|of| of.is_contained);
        let docker = || self.reach.containers.answers_at(by.may_write);
        let places = let_to(is_contained, docker, || self.reach.listens(bundle, by.may_write));
        let Some(AppPlacesNow { ports, sockets }) = places else {
            return ConnectorLaunchReply::Failed(String::from("this system does not say what runs"));
        };
        ConnectorLaunchReply::AppEndpoints(AppEndpoints {
            loopback_ports: ports.into_iter().collect(),
            unix_sockets: sockets.into_iter().collect(),
        })
    }

    /// Runs the container of `identity`, which somebody waits for if it `is_asked_for`.
    fn start_container(
        &self,
        identity: &LaunchIdentity,
        start: &ContainerStart,
        is_asked_for: bool,
        by: &AskingLaunch<'_>,
    ) -> ConnectorLaunchReply {
        let leaving = lock(&self.leaving).get(identity).map(|leaving| leaving.credential.clone());
        let leaves_by = self.proxied.as_ref().map(|proxied| proxied.port).zip(leaving);
        let around = ContainerSurroundings { is_asked_for, may_write: by.may_write, leaves_by, opens: by.opens };
        match self.reach.containers.start(identity, start, &around) {
            Ok((started, channel_id)) => ConnectorLaunchReply::Container { started, channel_id },
            Err(why) => ConnectorLaunchReply::Failed(serde_json::to_string(&why).unwrap_or_default()),
        }
    }

    fn computer_host(&self, identity: &LaunchIdentity) -> ConnectorLaunchReply {
        match self.computer.grant(identity) {
            Ok(grant) => {
                lock(&self.drives).insert(identity.clone());
                ConnectorLaunchReply::ComputerHost(grant)
            }
            Err(why) => ConnectorLaunchReply::Failed(why),
        }
    }

    fn begin_egress(
        &self,
        identity: &LaunchIdentity,
        report: Arc<dyn Fn(EgressEvidence) + Send + Sync>,
    ) -> ConnectorLaunchReply {
        let Some(Proxied { proxy, port, fence }) = &self.proxied else {
            return ConnectorLaunchReply::WayOut(ConnectorWayOut::default());
        };
        self.ended(LaunchHolding::Egress, identity);
        let is_reported = Arc::new(AtomicBool::new(true));
        let (of, starts) = (identity.clone(), Arc::clone(&is_reported));
        let minted = proxy.mint_watched_lease(
            *fence,
            Arc::new(move |target, outcome| {
                if starts.load(Ordering::SeqCst) {
                    let host = match &target.host {
                        EgressHost::Name(name) => name.clone(),
                        EgressHost::Ipv4(address) => address.to_string(),
                        EgressHost::Ipv6(address) => address.to_string(),
                    };
                    report(EgressEvidence { identity: of.clone(), host, port: target.port, outcome });
                }
            }),
        );
        match minted {
            Ok(minted) => {
                let way_out = ConnectorWayOut::through(*port, &minted.token);
                lock(&self.leaving).insert(
                    identity.clone(),
                    Leaving { lease: minted.lease, credential: minted.token, is_reported, is_contained: false },
                );
                ConnectorLaunchReply::WayOut(way_out)
            }
            Err(error) => ConnectorLaunchReply::Failed(error.to_string()),
        }
    }

    /// Answers the `request` for a file, or for what is in it; `progress` hears how it goes. It takes as long as
    /// the file is on its way.
    pub fn file(
        &self,
        request: u64,
        asked: &PinnedFileRequest,
        progress: &dyn Fn(PinnedFileProgress),
    ) -> PinnedFileDelivery {
        let Some(wanted) = lock(&self.wanted).get(&request).cloned() else { return failed(NotThere::CANCELLED) };
        let is_wanted = || wanted.load(Ordering::SeqCst);
        let ended = match &asked.entry_for {
            Some(binding) => {
                let declared = self.services.as_ref().filter(|_| self.is_current(&binding.identity));
                let declared = declared.and_then(|services| services.declared(&binding.entry));
                let declared = declared.filter(|declared| declared.recipe_sha256 == binding.recipe_sha256);
                self.content(asked, declared.as_ref(), &is_wanted, progress)
            }
            None => self.whole(asked, &is_wanted, progress),
        };
        lock(&self.wanted).remove(&request);
        let delivered = ended.and_then(|(path, via)| {
            let path = path.into_os_string().into_string();
            path.map(|path| PinnedFileDelivery::Delivered { path, via })
                .map_err(|_| NotThere::unknown("the path of the file cannot be written down"))
        });
        delivered.unwrap_or_else(failed)
    }

    fn whole(
        &self,
        asked: &PinnedFileRequest,
        is_wanted: &dyn Fn() -> bool,
        progress: &dyn Fn(PinnedFileProgress),
    ) -> Result<(PathBuf, PinnedFileSource), NotThere> {
        let mut received = |received, total| progress(PinnedFileProgress::Received { received, total });
        let (path, via) = self.files.ensure(&asked.file, is_wanted, &mut received)?;
        let file = self.files.named(&asked.file);
        let mirror = self.services.as_ref().zip(file.as_ref());
        if let Some(place) = mirror.and_then(|(services, file)| services.python_mirror(file)) {
            // `uv` finds it by the place alone.
            file.map(|file| self.files.copy_to(&file, &path, &place)).transpose()?;
        }
        Ok((path, via))
    }

    fn content(
        &self,
        asked: &PinnedFileRequest,
        declared: Option<&Declared>,
        is_wanted: &dyn Fn() -> bool,
        progress: &dyn Fn(PinnedFileProgress),
    ) -> Result<(PathBuf, PinnedFileSource), NotThere> {
        let mut sequence = 0;
        let mut say = |phase, received, fault| {
            sequence += 1;
            let file = asked.file.clone();
            progress(PinnedFileProgress::Preparation { file, phase, sequence, received, fault });
        };
        let platform = self.launchers().map(|launchers| launchers.platform().as_str()).unwrap_or_default();
        let is_for = |file: &super::pinned_files::PinnedFile| file.is_for(platform);
        let recipe = declared.and_then(|declared| {
            let recipe = declared.recipe.iter().find(|recipe| recipe.id == asked.file)?;
            self.files.named(&asked.file).is_some_and(|file| is_for(&file)).then_some((recipe, declared))
        });
        let ended = match recipe {
            Some((recipe, declared)) => {
                let of = declared.recipe_sha256.as_str();
                let mut phase = |phase, received| say(phase, received, None);
                self.files.prepare(recipe, of, platform, is_wanted, &mut phase)
            }
            None => Err(NotThere::unknown("Managed pinned-file binding, declaration or recipe is not current")),
        };
        if let (Err(NotThere { error, failure }), true) = (&ended, is_wanted()) {
            say(PreparationPhase::Failed, None, Some((*error, failure.clone())));
        }
        ended
    }
}

fn failed(NotThere { error, failure }: NotThere) -> PinnedFileDelivery {
    PinnedFileDelivery::Failed { error, failure }
}

/// The programs of `of` as `find` has them. Those what runs the package brings itself are left to it.
fn dependencies(of: &ConnectorPrograms, find: impl Fn(&str) -> Option<PathBuf>) -> RuntimeDependencies {
    let brought = brought_along(&of.command);
    let mut found = RuntimeDependencies::default();
    for program in &of.needed {
        if found.runtime_dep.contains(program) {
            continue;
        }
        found.runtime_dep.push(program.clone());
        if brought.contains(&program.as_str()) {
            continue;
        }
        match find(program).and_then(|path| path.into_os_string().into_string().ok()) {
            Some(path) => drop(found.executables.insert(program.clone(), path)),
            None => found.missing.push(program.clone()),
        }
    }
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../tests/unit/connector_launches.rs"]
mod tests;
