//! The Production profile: every capability on its real adapter (ADR-060, `capability-wiring.json`).
//!
//! [`production_ports`] constructs the adapters, [`HostEnvironment::production`] refuses a set in
//! which a capability has no provider or stands on something other than its production adapter, and
//! names the capability. Building it starts nothing: no process, no connection, no key store read.
//! Those happen when a capability is first used, off the UI thread.

use std::any::type_name;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use codepuppy_account::{EnvironmentKey, EnvironmentTier, GatewayError, ProcessEndpointOverrides};
use codepuppy_automation::AutomationEnginePort;
use codepuppy_cloud::CloudTransportPort;
use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, WindowId};
use codepuppy_contracts::layout::{BuildChannel, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, StartupPhase};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_engine::{FileRegistrationSource, resolve_engine_storage};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::ApprovalReplyPort;
use codepuppy_platform::network::UploadShelf;
use codepuppy_platform::proxy::UserProxyDialer;
use codepuppy_platform::system::SystemFailure;
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFiles, SystemFilesPort};
use codepuppy_platform::web_surface::{
    BackendOperation, EpochWipeReport, PageEvents, PreviewSurfaces, SurfaceBounds, ViewContainer, WebsiteSession,
};
use codepuppy_platform::{
    BrowserError, BrowserOpener, CatalogSignatureVerifier, CloudRouteTable, DrawingDesk, DrawingPagePort,
    Ed25519Verifier, EgressProxyHost, EndpointSource, HttpExchangePort, HttpRequest, HttpResponse, HttpUrl,
    KeyStoreLabel, ManagedWebSurfaceCarrier, MasterKey, MasterKeyStore, OsMasterKeyStore, OsSecretSource,
    PlatformAccountGateway, PlatformCloudTransport, PlatformCredentialSealer, PlatformModelCatalog,
    PlatformWebSurfaceBackend, PlatformWorkspaceFs, PreviewDocumentSource, ProxyFence, PtySupervisor, RunningInstance,
    SecretSource, ServiceProbe, SignInClient, SystemBrowserOpener, SystemClock, SystemHttpClient, TransportFailure,
    WalletOwner, WebOrigin, WebPictures, WebSurfaceCarrier, WebSurfaceError, WebSurfaceHandle, own_executable,
    packaged_resources,
};
use codepuppy_preview::{PageFormat, PreviewReadPort, SlidesPort, Snapshot};
use codepuppy_session::EngineControlPort;
use codepuppy_settings::runtimes::RuntimesPort;
use codepuppy_storage::usage::StoragePlaces;
use codepuppy_storage::{
    CredentialSealer, PolicyJsonStores, SealError, SettingsFileStore, WantedEndsFileStore, relative_path,
    resolve_data_layout,
};
use codepuppy_workspace::WorkspaceFsPorts;

use super::account_link::{AccountCatalog, AccountLink, CatalogFeedPort, SignInEndpoints};
use super::chats::database_of;
use super::connector_apps::{ConnectorApps, SharedApps};
use super::connectors::{EngineConnectorLauncher, EngineConnectors};
use super::documents::EngineSlides;
use super::egress::{EgressListener, EngineDestinations, EngineEgress};
use super::engine::{EngineActivatorPort, EngineSite, LazyEngine, LazyRegistration};
use super::local::{SharedRegistration, workspace_file_reader};
use super::profiles::{ComposedHost, CompositionProfile};
use super::terminals::{outside_terms, terminals};
use super::{
    AccountEpochSink, Composition, CompositionError, HostEnvironment, PlatformWriteHardening, StartOrder,
    WalletPagePort, boot_id_mint, compose_with_sealer, host_crew,
};
use crate::application::ConnectorAppsPort;
use crate::application::approval_desk::EgressDesk;
use crate::application::extensions_host::{CatalogSource, ConnectorLauncher, CustomizationServices};
use crate::application::system::SystemPorts;
use crate::application::{PreviewViewsPort, UserFiles};
use crate::bindings::account::{AccountGateway, environment_keys, process_endpoints};
use crate::runtime::resource_registry::DataRootKey;
use crate::runtime::{Crew, RuntimeDiagnostics, lock};

/// The engine generation and account epoch a host starts at; a restored sign-in moves the epoch on.
const FIRST_GENERATION: EngineGeneration = EngineGeneration::new(1);
const FIRST_EPOCH: AccountEpoch = AccountEpoch::new(1);
/// The publication of the plugin catalog this version comes with, as `sync-catalog-snapshot.mjs` took it.
const SHIPPED_CATALOG: &[u8] = include_bytes!("../../assets/catalog.json");

// ── what lies outside ────────────────────────────────────────────────────────────────────────

/// Everything a composition takes from outside this process: the operating system, the network and
/// the engine. The adapters above these seams are the same in a test and in the application.
pub struct HostSeams {
    pub clock: Arc<dyn ClockPort>,
    pub ids: Arc<dyn IdMintPort>,
    pub secrets: Arc<dyn SecretSource>,
    /// Where the key that seals the login credentials is filed.
    pub key_store: Arc<dyn MasterKeyStore>,
    pub http: Arc<dyn HttpExchangePort>,
    pub browser: Arc<dyn BrowserOpener>,
    /// What starts an engine when one is first needed.
    pub engine: Option<Arc<dyn EngineActivatorPort>>,
    /// What serves the engines' egress proxies on loopback ports; `None` leaves a fenced engine
    /// without a network.
    pub egress_listener: Option<Arc<dyn EgressListener>>,
    pub process_endpoints: ProcessEndpointOverrides,
    /// The names the keys of providers have in the environment, with what this process found there.
    pub environment_keys: Vec<EnvironmentKey>,
    /// The user's folders and the applications that open their files.
    pub user_files: UserFiles,
    /// The release that runs, and what the application does for itself.
    pub system: SystemPorts,
}

impl HostSeams {
    /// The seams of this computer: its key store (the macOS keychain, DPAPI on Windows), its
    /// browser and its network. Nothing is opened yet. Process endpoint pins and the keys the user has in the
    /// environment come from `read_variable`.
    pub fn system(
        layout: &DataRootLayout,
        engine: Arc<dyn EngineActivatorPort>,
        read_variable: impl Fn(&str) -> Option<String>,
    ) -> Result<HostSeams, CompositionError> {
        let clock: Arc<dyn ClockPort> =
            Arc::new(SystemClock::new().on_a_wall(codepuppy_ui::system::local_offset_seconds));
        let ids: Arc<dyn IdMintPort> = Arc::new(boot_id_mint(clock.as_ref()));
        let resolved = resolve_data_layout(layout)?;
        let sealed_key = resolved.path(LayoutKey::Credentials).to_path_buf();
        // Names this run in the pass log. Without a random source no engine gets a way out, so there
        // is nothing to name.
        let mut run = [0_u8; 16];
        OsSecretSource.fill(&mut run).ok();
        let documents = PolicyJsonStores::new(&resolved, Arc::new(PlatformWriteHardening));
        let egress =
            EgressDesk::new(documents, Arc::clone(&clock), Arc::clone(&ids), Arc::new(UserProxyDialer::default()), run);
        let system = SystemPorts::of_this_computer(&resolved, &clock);
        Ok(HostSeams {
            ids,
            clock,
            secrets: Arc::new(OsSecretSource),
            key_store: Arc::new(OsMasterKeyStore::for_host(None, Some(sealed_key))),
            http: Arc::new(SystemHttpClient::default()),
            browser: Arc::new(SystemBrowserOpener::default()),
            engine: Some(engine),
            egress_listener: Some(egress),
            process_endpoints: process_endpoints(&read_variable),
            environment_keys: environment_keys(&read_variable),
            user_files: UserFiles {
                system: Some(Arc::new(SystemFiles::with_store(super::system_disk(&resolved).store))),
                default_folder: None,
            },
            system,
        })
    }

    /// The same computer without its network: requests fail as unreachable and no browser opens.
    pub(super) fn without_network(self) -> HostSeams {
        HostSeams { http: Arc::new(NoNetwork), browser: Arc::new(NoNetwork), egress_listener: None, ..self }
    }
}

/// The network of the Offline profile. Every request fails the way it does without a connection.
struct NoNetwork;

impl HttpExchangePort for NoNetwork {
    fn exchange(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        Err(TransportFailure::Unreachable)
    }
}

impl BrowserOpener for NoNetwork {
    fn open(&self, _url: &HttpUrl) -> Result<(), BrowserError> {
        Err(BrowserError::Unavailable)
    }
}

/// Counts a seam's use on the UI thread, where none of these may run (ADR-059, zero per run).
pub(super) struct Watched<S: ?Sized> {
    pub(super) seam: Arc<S>,
    pub(super) diagnostics: Arc<RuntimeDiagnostics>,
}

impl HttpExchangePort for Watched<dyn HttpExchangePort> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        self.diagnostics.frame().note_network();
        self.seam.exchange(request)
    }
}

impl BrowserOpener for Watched<dyn BrowserOpener> {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
        self.diagnostics.frame().note_blocking();
        self.seam.open(url)
    }
}

impl SystemFilesPort for Watched<dyn SystemFilesPort> {
    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.open(handed, with)
    }

    fn look(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.look(handed)
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.reveal(handed)
    }

    fn save_copy(&self, from: Handed<'_>, to: &CopyPlace) -> Result<(), SystemFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.save_copy(from, to)
    }

    fn editors(&self) -> Vec<InstalledEditor> {
        self.diagnostics.frame().note_blocking();
        self.seam.editors()
    }
}

impl MasterKeyStore for Watched<dyn MasterKeyStore> {
    fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
        self.diagnostics.frame().note_blocking();
        self.seam.load_key(label)
    }

    fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
        self.diagnostics.frame().note_blocking();
        self.seam.load_or_create_key(label, source)
    }
}

impl WorkspaceFsPorts for Watched<dyn WorkspaceFsPorts> {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.resolve_realpath(raw)
    }
}

impl RegistrationSource for Watched<dyn RegistrationSource> {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.diagnostics.frame().note_blocking();
        self.seam.snapshot()
    }

    fn keep(&self) -> Result<(), CatalogError> {
        self.diagnostics.frame().note_blocking();
        self.seam.keep()
    }
}

// ── the ports and what provides them ─────────────────────────────────────────────────────────

/// A port together with the name of the adapter behind it.
pub struct Wired<P: ?Sized> {
    port: Arc<P>,
    adapter: &'static str,
}

impl<P: ?Sized> Wired<P> {
    fn into_port(self) -> Arc<P> {
        self.port
    }
}

/// `Wired::<dyn Port>::of(adapter)` for each port: the name is the adapter's own type, so nothing can
/// pass for another adapter.
macro_rules! wired {
    ($($port:path),+ $(,)?) => {
        $(impl Wired<dyn $port> {
            pub fn of<A: $port + 'static>(adapter: Arc<A>) -> Self {
                Self { port: adapter, adapter: type_name::<A>() }
            }
        })+
    };
}

wired!(
    AccountGateway,
    CredentialSealer,
    RegistrationSource,
    codepuppy_session::Ports,
    EngineControlPort,
    ApprovalReplyPort,
    AutomationEnginePort,
    WorkspaceFsPorts,
    PreviewReadPort,
    CloudTransportPort,
);

/// The ports of one host. `None` is a capability without a provider, which Production refuses. The
/// stores of the data root (settings, policy, approval journal, extensions ledger) and its web
/// surfaces are the composition's own types and cannot be replaced here.
pub struct ProductionPorts {
    pub clock: Arc<dyn ClockPort>,
    pub ids: Arc<dyn IdMintPort>,
    pub secrets: Arc<dyn SecretSource>,
    pub process_endpoints: ProcessEndpointOverrides,
    pub diagnostics: Arc<RuntimeDiagnostics>,
    /// What waits for somebody outside is done by it. The host ends it.
    pub crew: Crew,
    pub account_link: Arc<AccountLink>,
    /// The isolated web surfaces, on the storage partitions of this data root.
    pub web_surfaces: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    pub web_pictures: WebPictures,
    /// Where the wallet sends the user for a page of another website.
    pub browser: Arc<dyn BrowserOpener>,
    pub catalog_feed: Arc<dyn CatalogFeedPort>,
    pub uploads: Arc<UploadShelf>,
    pub egress: Arc<EngineEgress>,
    /// Runs the terminals of every window.
    pub pty: Arc<dyn PtySupervisor>,
    pub user_files: UserFiles,
    pub system: SystemPorts,
    /// The published catalog, and the engine that runs connectors and signs in to them.
    pub customization: CustomizationServices,
    pub settings: SettingsFileStore,
    pub wanted_ends: WantedEndsFileStore,
    pub account_gateway: Option<Wired<dyn AccountGateway>>,
    pub credential_sealer: Option<Wired<dyn CredentialSealer>>,
    /// The engine every engine port below starts on first use.
    pub engine: Option<Arc<LazyEngine>>,
    pub registration: Option<Wired<dyn RegistrationSource>>,
    pub prompts: Option<Wired<dyn codepuppy_session::Ports>>,
    pub engine_control: Option<Wired<dyn EngineControlPort>>,
    pub approvals: Option<Wired<dyn ApprovalReplyPort>>,
    pub automation_engine: Option<Wired<dyn AutomationEnginePort>>,
    pub workspace_fs: Option<Wired<dyn WorkspaceFsPorts>>,
    pub preview_reader: Option<Wired<dyn PreviewReadPort>>,
    pub cloud_transport: Option<Wired<dyn CloudTransportPort>>,
    /// The large parts the installation of the engine fetches.
    pub runtimes: Option<Arc<dyn RuntimesPort>>,
}

/// What one capability runs on in Production.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provider {
    pub capability: &'static str,
    pub port: &'static str,
    /// The production adapter of the port.
    pub expected: &'static str,
    /// The adapter that is wired, by its type; `None` when there is none.
    pub wired: Option<&'static str>,
}

/// The last segment of a type path, without its generic arguments.
fn short_name(path: &str) -> &str {
    let plain = path.split('<').next().unwrap_or(path);
    plain.rsplit("::").next().unwrap_or(plain)
}

impl ProductionPorts {
    /// Every replaceable port with the adapter behind it, by capability.
    pub fn providers(&self) -> Vec<Provider> {
        fn of<P: ?Sized>(
            capability: &'static str,
            port: &'static str,
            expected: &'static str,
            wired: Option<&Wired<P>>,
        ) -> Provider {
            Provider { capability, port, expected, wired: wired.map(|wired| wired.adapter) }
        }
        vec![
            of("account.sign-in", "AccountGateway", "PlatformAccountGateway", self.account_gateway.as_ref()),
            of("account.sign-in", "CredentialSealer", "PlatformCredentialSealer", self.credential_sealer.as_ref()),
            of("models.custom", "RegistrationSource", "LazyRegistration", self.registration.as_ref()),
            of("conversation.send", "PromptTransportPort", "LazyEngine", self.prompts.as_ref()),
            of("conversation.send", "PromptReconcilePort", "LazyEngine", self.prompts.as_ref()),
            of("conversation.send", "EngineControlPort", "LazyEngine", self.engine_control.as_ref()),
            of("conversation.approval", "ApprovalReplyPort", "LazyEngine", self.approvals.as_ref()),
            of("workspace.files", "WorkspaceFsPorts", "PlatformWorkspaceFs", self.workspace_fs.as_ref()),
            of("workspace.preview", "PreviewReadPort", "PlatformPreviewReader", self.preview_reader.as_ref()),
            of("automation.run", "AutomationEnginePort", "LazyAutomation", self.automation_engine.as_ref()),
            of("automation.cloud", "CloudTransportPort", "PlatformCloudTransport", self.cloud_transport.as_ref()),
        ]
    }

    /// Refuses the first capability without its production adapter.
    pub fn verify(&self) -> Result<(), CompositionError> {
        for Provider { capability, port, expected, wired } in self.providers() {
            match wired {
                None => return Err(CompositionError::MissingProvider { capability, port }),
                Some(adapter) if short_name(adapter) != expected => {
                    return Err(CompositionError::NotAProductionAdapter { capability, port, adapter });
                }
                Some(_) => {}
            }
        }
        // The engine ports are lazy: without what they start, each of them could only refuse.
        if self.engine.is_none() {
            return Err(CompositionError::MissingProvider {
                capability: "conversation.send",
                port: "EngineActivatorPort",
            });
        }
        Ok(())
    }
}

impl HostEnvironment {
    /// The Production environment over `ports`, refused when a capability is not on its production
    /// adapter.
    pub fn production(ports: ProductionPorts) -> Result<HostEnvironment, CompositionError> {
        ports.verify()?;
        HostEnvironment::connected(ports)
    }

    /// The environment over `ports` as they are.
    pub(crate) fn connected(ports: ProductionPorts) -> Result<HostEnvironment, CompositionError> {
        let gateway = ports
            .account_gateway
            .ok_or(CompositionError::MissingProvider { capability: "account.sign-in", port: "AccountGateway" })?;
        let laid_out = Arc::new(LaidOut::default());
        let mut previews = PaneViews {
            carrier: Arc::clone(&ports.web_surfaces),
            surfaces: Arc::new(PreviewSurfaces::new(Arc::clone(&ports.web_surfaces))),
            laid_out: laid_out.clone(),
            apps: None,
        };
        // The pages of its connectors go out as an engine does, and there is none without a way for it.
        let dialer = ports.egress.desk().map(|desk| desk.dialer());
        let apps = ports.engine.as_ref().zip(dialer).map(|(engine, dialer)| {
            ConnectorApps::new(
                Arc::clone(engine),
                Arc::clone(&previews.carrier),
                Arc::clone(&previews.surfaces),
                dialer,
                Arc::clone(&ports.clock),
                ports.wanted_ends,
                ports.crew.clone(),
            )
        });
        previews.apps.clone_from(&apps);
        let website = SignInEndpoints(Arc::clone(&ports.account_link));
        let pages = Arc::new(WalletPages {
            browser: ports.browser,
            crew: ports.crew.clone(),
            open: Mutex::default(),
            awaited: Mutex::default(),
            loaded: Mutex::default(),
            failed: Mutex::default(),
            titled: Mutex::default(),
        });
        let heard_by = apps.as_ref().map_or_else(Weak::new, Arc::downgrade);
        let news = PageNews { wallet: pages.clone(), laid_out: laid_out.clone(), apps: heard_by };
        ports.web_surfaces.backend().report_to(Arc::new(news));
        let draws = ports.web_surfaces.backend().draws_formulas();
        let page = draws.then(|| Arc::clone(&ports.web_surfaces) as Arc<dyn DrawingPagePort>);
        let drawings = DrawingDesk::new(page, Some(Arc::new(ports.web_pictures)));
        let wallet = Arc::new(WalletSurface { carrier: ports.web_surfaces, website, pages });
        Ok(HostEnvironment {
            clock: ports.clock,
            ids: ports.ids,
            engine_generation: FIRST_GENERATION,
            prompts: ports.prompts.map(Wired::into_port),
            gateway: gateway.into_port(),
            secrets: ports.secrets,
            process_endpoints: ports.process_endpoints,
            tier: EnvironmentTier::Prod,
            web_surfaces: Some(wallet.clone()),
            wallet_page: Some(wallet),
            catalog_feed: Some(ports.catalog_feed),
            uploads: ports.uploads,
            egress: Some(ports.egress),
            registration: ports
                .registration
                .map(|source| Box::new(SharedRegistration(source.into_port())) as Box<dyn RegistrationSource>),
            settings: Some(Box::new(ports.settings)),
            engine_control: ports.engine_control.map(Wired::into_port),
            approvals: ports.approvals.map(Wired::into_port),
            automation_engine: ports.automation_engine.map(Wired::into_port),
            cloud_transport: ports.cloud_transport.map(Wired::into_port),
            // The host's own authority: only files below the real directory of an open workspace.
            preview_authority: None,
            slides: ports
                .engine
                .as_ref()
                .and_then(EngineSlides::of)
                .map(|slides| Arc::new(slides) as Arc<dyn SlidesPort>),
            engine: ports.engine,
            workspace_fs: ports.workspace_fs.map(|folders| {
                let watched = Watched { seam: folders.into_port(), diagnostics: Arc::clone(&ports.diagnostics) };
                Arc::new(watched) as Arc<dyn WorkspaceFsPorts>
            }),
            workspace_disk: None,
            user_files: ports.user_files,
            system: ports.system,
            pty: Some(ports.pty),
            customization: Some(ports.customization),
            preview_reader: ports.preview_reader.map(Wired::into_port),
            preview_views: Some(Arc::new(previews)),
            connector_apps: apps.map(|apps| Arc::new(SharedApps(apps)) as Arc<dyn ConnectorAppsPort>),
            drawings: Some(drawings),
            account_link: Some(ports.account_link),
            runtimes: ports.runtimes,
            diagnostics: ports.diagnostics,
            crew: ports.crew,
            start: StartOrder::AfterFirstFrame,
        })
    }
}

// ── the previews ─────────────────────────────────────────────────────────────────────────────

/// The web views of the preview panes, on the carrier the wallet is on: a new account ends them all.
struct PaneViews {
    carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    surfaces: Arc<PreviewSurfaces<PlatformWebSurfaceBackend>>,
    laid_out: Arc<LaidOut>,
    /// The views of connectors; `None` without an engine that has any.
    apps: Option<Arc<ConnectorApps>>,
}

/// The views that finished a page, or gave up on its document, since the previews last asked.
#[derive(Default)]
struct LaidOut(Mutex<Vec<(WebSurfaceHandle, bool)>>);

impl LaidOut {
    fn note(&self, view: WebSurfaceHandle, is_drawn: bool) {
        lock(&self.0).push((view, is_drawn));
    }

    fn take(&self) -> Vec<(WebSurfaceHandle, bool)> {
        std::mem::take(&mut *lock(&self.0))
    }
}

/// What the pages of the carrier say, for the wallet and for the previews: each knows its own.
struct PageNews {
    wallet: Arc<WalletPages>,
    laid_out: Arc<LaidOut>,
    /// They have the carrier, and with it whoever tells of its pages.
    apps: Weak<ConnectorApps>,
}

impl PageEvents for PageNews {
    fn came(&self, handle: WebSurfaceHandle) {
        self.wallet.came(handle);
    }

    fn loaded(&self, handle: WebSurfaceHandle) {
        self.wallet.loaded(handle);
        self.laid_out.note(handle, true);
    }

    fn not_laid_out(&self, handle: WebSurfaceHandle) {
        self.laid_out.note(handle, false);
    }

    fn failed(&self, handle: WebSurfaceHandle) {
        self.wallet.failed(handle);
    }

    fn titled(&self, handle: WebSurfaceHandle, title: &str) {
        self.wallet.titled(handle, title);
    }

    fn leaves(&self, handle: WebSurfaceHandle, url: &str) {
        self.wallet.leaves(handle, url);
    }

    fn app_message(&self, handle: WebSurfaceHandle, message: &str) {
        if let Some(apps) = self.apps.upgrade() {
            apps.hears(handle, message);
        }
    }
}

impl PreviewViewsPort for PaneViews {
    fn serve_documents(&self, source: Arc<dyn PreviewDocumentSource>) {
        self.carrier.backend().serve_documents(source);
    }

    fn laid_out_formats(&self) -> Vec<PageFormat> {
        PageFormat::all().filter(|format| self.carrier.backend().lays_out(*format)).collect()
    }

    fn layouts_ended(&self) -> Vec<(WindowId, Sha256Digest, bool)> {
        let of_a_pane = |(view, is_drawn)| self.surfaces.document_in(view).map(|(window, of)| (window, of, is_drawn));
        self.laid_out.take().into_iter().filter_map(of_a_pane).collect()
    }

    fn follow_panes(&self, panes: &Snapshot) -> Vec<(WindowId, WebSurfaceError)> {
        match &self.apps {
            Some(apps) => apps.follow_panes(panes),
            None => self.surfaces.follow_panes(panes, |_| None),
        }
    }

    fn draw_in(&self, window: WindowId, container: &dyn ViewContainer) {
        if let Some(view) = self.surfaces.shown_in(window) {
            self.carrier.host(view, container).ok();
        }
    }

    fn play_from(&self, window: WindowId, seconds: u32) {
        self.surfaces.play_from(window, seconds).ok();
    }
}

/// The page that lays out Office documents, which is packaged with the application around `executable`. A
/// package without it shows their text.
fn office_page(executable: &Path) -> Option<PathBuf> {
    let page = packaged_runtimes(executable)?.join("engine").join("office-page");
    page.join("host.html").is_file().then_some(page)
}

/// The libraries that draw the formulas and diagrams of answers, packaged like that. A package without them shows
/// their source.
fn drawing_libraries(executable: &Path) -> Option<PathBuf> {
    let libraries = packaged_runtimes(executable)?.join("engine").join("drawing-page");
    libraries.join("mermaid.js").is_file().then_some(libraries)
}

fn packaged_runtimes(executable: &Path) -> Option<PathBuf> {
    Some(packaged_resources(executable)?.join(relative_path(LayoutKey::Runtimes)))
}

// ── the wallet ───────────────────────────────────────────────────────────────────────────────

/// The wallet of the account that is signed in: an isolated surface with a partition of its own, signed
/// in with the session the website answered with for that very account. The user's browser takes no part
/// in that: it may be signed in as somebody else.
struct WalletSurface {
    carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    /// Which website the account signed in to: the one that answers with its session.
    website: SignInEndpoints,
    pages: Arc<WalletPages>,
}

/// The wallet that is open, as its pages and the windows see it.
struct WalletPages {
    browser: Arc<dyn BrowserOpener>,
    crew: Crew,
    /// The surface that was opened last. The carrier closes it when its account goes.
    open: Mutex<Option<OpenWallet>>,
    /// The windows that asked for the wallet and did not close since. The answer of the website comes later,
    /// and only these get one.
    awaited: Mutex<BTreeSet<WindowId>>,
    /// The surface whose page was loaded last, until its window asks.
    loaded: Mutex<Option<WebSurfaceHandle>>,
    /// The surface whose page could not be loaded last, until its window asks.
    failed: Mutex<Option<WebSurfaceHandle>>,
    /// The surface whose page is called something new, and what, until its window asks.
    titled: Mutex<Option<(WebSurfaceHandle, String)>>,
}

#[derive(Clone, Copy)]
struct OpenWallet {
    surface: WebSurfaceHandle,
    /// The window that shows it; `None` until it is given to the one that asked.
    window: Option<WindowId>,
}

impl WalletPages {
    /// The next page is asked for. That the one before did not come is no news of it. That it is there is: it
    /// stays if the next one does not come, also when its window has not asked yet.
    fn goes_on(&self) {
        *lock(&self.failed) = None;
    }

    /// The surface `window` shows.
    fn shown_in(&self, window: WindowId) -> Option<WebSurfaceHandle> {
        lock(&self.open).filter(|open| open.window == Some(window)).map(|open| open.surface)
    }
}

impl PageEvents for WalletPages {
    /// The user may go on before it has all it asked for, and it stays below what is said of the next one.
    fn came(&self, handle: WebSurfaceHandle) {
        self.loaded(handle);
    }

    /// Whatever did not come before, this page did.
    fn loaded(&self, handle: WebSurfaceHandle) {
        lock(&self.failed).take_if(|failed| *failed == handle);
        // The pages beside a chat come here too.
        if lock(&self.open).is_none_or(|open| open.surface == handle) {
            *lock(&self.loaded) = Some(handle);
        }
    }

    /// It may come before the wallet is known here.
    fn failed(&self, handle: WebSurfaceHandle) {
        *lock(&self.failed) = Some(handle);
    }

    /// It may come before the wallet is known here, too.
    fn titled(&self, handle: WebSurfaceHandle, title: &str) {
        *lock(&self.titled) = Some((handle, title.to_owned()));
    }

    /// Another website's page opens in the user's browser. The launcher may take its time, and this is the
    /// thread that draws.
    fn leaves(&self, _: WebSurfaceHandle, url: &str) {
        if let Ok(url) = HttpUrl::parse(url) {
            let browser = Arc::clone(&self.browser);
            // Without a browser, or anybody to start one, the wallet stays where it is and the link can be pressed again.
            let opens = move || {
                browser.open(&url).ok();
            };
            self.crew.begin(opens, |_| ());
        }
    }
}

impl WalletSurface {
    /// Opens the page `session` asks for in the wallet of `epoch`. One that comes after its account is gone opens nothing
    /// and is no failure.
    fn open_with(&self, epoch: AccountEpoch, session: WebsiteSession) -> EpochWipeReport {
        let website = self.website.endpoints(None).map(|endpoints| endpoints.web.to_string());
        let url = website.map(|web| format!("{}{}", web.trim_end_matches('/'), session.page)).unwrap_or_default();
        self.pages.goes_on();
        let opened = self.carrier.open_wallet(epoch, &url, session);
        {
            let mut open = lock(&self.pages.open);
            // One that goes on with the new session stays where it is until it is given to another window.
            let window = |surface| open.filter(|open| open.surface == surface).and_then(|open| open.window);
            *open = opened.as_ref().ok().map(|surface| OpenWallet { surface: *surface, window: window(*surface) });
        }
        let failure = match opened {
            Ok(_) => return EpochWipeReport { wallet: Some(url), ..EpochWipeReport::default() },
            Err(WebSurfaceError::StaleAccountEpoch) => return EpochWipeReport::default(),
            Err(WebSurfaceError::Backend(operation)) => operation,
            Err(_) => BackendOperation::Create,
        };
        EpochWipeReport { failures: vec![failure], ..EpochWipeReport::default() }
    }
}

impl AccountEpochSink for WalletSurface {
    fn account_epoch_changed(&self, epoch: AccountEpoch, owner: WalletOwner) -> EpochWipeReport {
        match owner {
            WalletOwner::Vouched(session) => self.open_with(epoch, session),
            owner => {
                let ended = self.carrier.account_epoch_changed(epoch, owner);
                // Its window may still be there. The page is not, whatever that said last.
                lock(&self.pages.open).take_if(|open| self.carrier.policy(open.surface).is_none());
                ended
            }
        }
    }

    fn wipe_ended_epochs(&self) -> EpochWipeReport {
        self.carrier.wipe_ended_epochs()
    }
}

impl WalletPagePort for WalletSurface {
    fn await_wallet_page(&self, window: WindowId) {
        lock(&self.pages.awaited).insert(window);
    }

    fn is_awaited_in(&self, window: WindowId) -> bool {
        lock(&self.pages.awaited).contains(&window)
    }

    /// The page is the one the session was handed over for. Without one there is no page of the account
    /// to show, here or anywhere else. A window that closed at the last moment gets none, and nobody else
    /// loses the one it has.
    fn open_wallet_page(&self, window: WindowId) -> Result<(), GatewayError> {
        let mut open = lock(&self.pages.open);
        // Asked with the wallet held: a window that closes now takes it back afterwards.
        if !self.is_awaited_in(window) {
            if let Some(nobodys) = open.take_if(|open| open.window.is_none()) {
                self.carrier.close(nobodys.surface).ok();
            }
            return Ok(());
        }
        let open = open.as_mut().filter(|open| self.carrier.policy(open.surface).is_some());
        open.ok_or(GatewayError::Unavailable)?.window = Some(window);
        Ok(())
    }

    fn draw_in(&self, window: WindowId, place: Option<(&dyn ViewContainer, SurfaceBounds)>) -> bool {
        // Not held for the carrier: it asks the web view, which may say at once that a page was loaded.
        let Some(surface) = self.pages.shown_in(window) else { return false };
        // An account that went took its wallet along, and nothing is drawn any more.
        self.carrier.set_bounds(surface, place.map(|(_, bounds)| bounds)).ok();
        if let Some((container, _)) = place {
            self.carrier.host(surface, container).ok();
        }
        lock(&self.pages.loaded).take_if(|loaded| *loaded == surface).is_some()
    }

    fn take_failure_in(&self, window: WindowId) -> bool {
        let shown = self.pages.shown_in(window);
        shown.is_some_and(|shown| lock(&self.pages.failed).take_if(|failed| *failed == shown).is_some())
    }

    fn take_title_in(&self, window: WindowId) -> Option<String> {
        let shown = self.pages.shown_in(window)?;
        lock(&self.pages.titled).take_if(|(titled, _)| *titled == shown).map(|(_, title)| title)
    }

    fn close_wallet_page(&self, window: WindowId) {
        lock(&self.pages.awaited).remove(&window);
        let closed = lock(&self.pages.open).take_if(|open| open.window == Some(window));
        if let Some(OpenWallet { surface, .. }) = closed {
            self.carrier.close(surface).ok();
        }
    }
}

// ── construction ─────────────────────────────────────────────────────────────────────────────

/// The name of the entries of this application in the system's key store. A clear leaves them, which the settings
/// page says with this name ([`codepuppy_ui::Message::SettingsClearKeepsKey`]).
pub const KEY_SERVICE: &str = "com.tide.codepuppy.desktop";

/// The key store entry of the data root of `layout`: neither channels nor data roots share a key. The root a
/// channel has by itself is named after the channel, any other also after its own path.
fn key_label(layout: &DataRootLayout) -> Result<KeyStoreLabel, CompositionError> {
    let channel = match layout.channel {
        BuildChannel::Dev => "dev",
        BuildChannel::Beta => "beta",
        BuildChannel::Prod => "prod",
    };
    let real = |root: &Path| root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let root = real(layout.root.as_path());
    let own = codepuppy_platform::default_data_root(layout.channel).is_ok_and(|own| real(own.root.as_path()) == root);
    let account = if own {
        channel.to_owned()
    } else {
        let digest = codepuppy_platform::crypto::sha256(root.as_os_str().as_encoded_bytes()).to_hex();
        format!("{channel}.{}", digest.get(..16).unwrap_or_default())
    };
    KeyStoreLabel::new(KEY_SERVICE, account)
        .map_err(|_| CompositionError::MissingProvider { capability: "account.sign-in", port: "CredentialSealer" })
}

/// This application as the platform's sign-in page knows it (ADR-017#callback).
fn sign_in_client() -> SignInClient {
    SignInClient {
        client_id: "codepuppy".to_owned(),
        redirect_uri: "codepuppy://auth/callback".to_owned(),
        scope: "openid profile platform".to_owned(),
    }
}

/// The sealer of this data root's login credentials.
pub(super) fn credential_sealer(
    layout: &DataRootLayout,
    seams: &HostSeams,
    diagnostics: &Arc<RuntimeDiagnostics>,
) -> Result<Arc<PlatformCredentialSealer>, CompositionError> {
    let keys = Watched { seam: Arc::clone(&seams.key_store), diagnostics: Arc::clone(diagnostics) };
    let label = key_label(layout)?;
    Ok(Arc::new(PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))))
}

/// The sealer of this data root's package and connector credentials: independent master key and
/// purpose from login credentials so signing out or losing the account key leaves plugin keys intact.
fn package_credential_sealer(
    layout: &DataRootLayout,
    seams: &HostSeams,
    diagnostics: &Arc<RuntimeDiagnostics>,
) -> Result<Arc<PlatformCredentialSealer>, CompositionError> {
    let keys = Watched { seam: Arc::clone(&seams.key_store), diagnostics: Arc::clone(diagnostics) };
    let account = key_label(layout)?;
    let label = KeyStoreLabel::new(KEY_SERVICE, format!("{}.packages", account.account()))
        .map_err(|_| CompositionError::MissingProvider { capability: "account.sign-in", port: "CredentialSealer" })?;
    let sealer = PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))
        .with_purpose("package-secrets");
    Ok(Arc::new(sealer))
}

/// Constructs the adapter of every capability over `seams`. Starts and opens nothing.
pub fn production_ports(
    composition: &Composition,
    channel: BuildChannel,
    credential_sealer: Option<Wired<dyn CredentialSealer>>,
    seams: HostSeams,
    diagnostics: Arc<RuntimeDiagnostics>,
) -> ProductionPorts {
    let HostSeams {
        clock,
        ids,
        secrets,
        key_store: _,
        http,
        browser,
        engine,
        egress_listener,
        process_endpoints,
        environment_keys,
        user_files,
        system,
    } = seams;
    let watch = |seam| Arc::new(Watched { seam, diagnostics: Arc::clone(&diagnostics) }) as Arc<dyn SystemFilesPort>;
    let user_files = UserFiles { system: user_files.system.map(watch), ..user_files };
    let system = system.watched(&diagnostics);
    let http: Arc<dyn HttpExchangePort> = Arc::new(Watched { seam: http, diagnostics: Arc::clone(&diagnostics) });
    let browser: Arc<dyn BrowserOpener> = Arc::new(Watched { seam: browser, diagnostics: Arc::clone(&diagnostics) });
    let crew = host_crew();
    let link = Arc::new(AccountLink::with_keys_in(environment_keys));
    let sign_in = Arc::new(SignInEndpoints(Arc::clone(&link)));
    let gateway = PlatformAccountGateway::new(Arc::clone(&http), Arc::clone(&browser), sign_in, sign_in_client());
    let routes = CloudRouteTable::desktop_baseline();
    let uploads = Arc::new(UploadShelf::default());
    let catalog = PlatformModelCatalog::new(Arc::clone(&http), link.clone());
    let services = ServiceProbe::new(Arc::clone(&http));
    let web_pictures = WebPictures::new(Arc::clone(&http));
    let cloud = PlatformCloudTransport::new(Arc::clone(&http), link.clone(), link.clone(), routes, uploads.clone());
    // The one engine there is, for conversations and automation runs alike, leaves through one proxy.
    let fence = ProxyFence { account_epoch: FIRST_EPOCH, engine_generation: FIRST_GENERATION };
    let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
    let egress = Arc::new(EngineEgress::new(proxy, egress_listener));
    let engine = engine.map(|activator| {
        activator.leave_through(Arc::clone(&egress));
        activator.call_models_as(Arc::clone(&link));
        activator.work_beside(crew.clone());
        let site = EngineSite {
            channel,
            data_root: DataRootKey::of_path(composition.layout.root()),
            account_epoch: FIRST_EPOCH,
            generation: FIRST_GENERATION,
        };
        let engine = LazyEngine::new(activator, site, Arc::clone(&clock), Arc::clone(&ids), Arc::clone(&diagnostics));
        Arc::new(engine.with_models_at_rest(Arc::clone(&link), composition.layout.clone()))
    });
    let registration = engine.clone().map(|engine| {
        let (account, layout) = (Arc::clone(&link), composition.layout.clone());
        let now = Arc::new(move || account.registers_for(&layout));
        let file: Arc<dyn RegistrationSource> =
            Arc::new(FileRegistrationSource::new(&composition.layout, FIRST_GENERATION).fitting(now));
        let at_rest = Watched { seam: file, diagnostics: Arc::clone(&diagnostics) };
        Wired::<dyn RegistrationSource>::of(Arc::new(LazyRegistration::new(engine, Box::new(at_rest))))
    });
    let automation_engine = engine.as_ref().map(|engine| {
        let scheduled = engine.automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
        Wired::<dyn AutomationEnginePort>::of(Arc::new(scheduled))
    });
    // Wallet pages and the plugin catalog come from the locked registry's own web origin and from
    // nowhere else.
    let web = HostEnvironment::registry()
        .and_then(|registry| Some(registry.entry(EnvironmentTier::Prod).ok()?.direct.web.as_str().to_owned()));
    let wallet = web.as_deref().and_then(|origin| WebOrigin::parse(origin).ok());
    let preinstalled = engine.as_ref().and_then(|engine| engine.preinstalled_packages());
    let runtimes = engine.as_ref().and_then(|engine| engine.runtimes());
    let runtimes =
        runtimes.map(|seam| Arc::new(Watched { seam, diagnostics: Arc::clone(&diagnostics) }) as Arc<dyn RuntimesPort>);
    let connectors = engine.clone();
    let connectors =
        connectors.map(|engine| Arc::new(EngineConnectors::new(engine, Arc::clone(&browser), egress.desk())));
    if let Some(desk) = egress.desk() {
        desk.send_engines_to(Arc::new(EngineDestinations {
            account: Arc::clone(&link),
            custom_providers: composition.custom_providers.clone(),
            connectors: connectors.as_ref().map(Arc::downgrade).unwrap_or_default(),
        }));
    }
    let customization = CustomizationServices {
        http,
        catalog: web.and_then(|origin| {
            let verifier = Arc::new(CatalogSignatureVerifier::new(Arc::new(Ed25519Verifier)));
            Some(CatalogSource::published(&origin, verifier)?.shipping(SHIPPED_CATALOG))
        }),
        authorizer: connectors.clone().map(|connectors| connectors as _),
        launcher: connectors
            .map(|connectors| Arc::new(EngineConnectorLauncher(connectors)) as Arc<dyn ConnectorLauncher>),
        preinstalled,
        terms: Some(outside_terms(composition.layout.clone(), Arc::clone(&egress))),
        // The host says it, which knows the language.
        mirrors: None,
        code_tools: engine.as_ref().and_then(|engine| engine.code_tools()),
        has_document_runtime: engine.as_ref().and_then(|engine| Some(engine.slide_kit()?.has_runtime())),
    };
    let partitions = composition.layout.path(LayoutKey::Partitions).to_path_buf();
    let web_views = PlatformWebSurfaceBackend::new(partitions);
    let watched = Arc::clone(&diagnostics);
    web_views.watch_disk(move || watched.frame().note_blocking());
    if let Some(page) = own_executable().and_then(|own| office_page(&own)) {
        web_views.lay_out_with(page);
    }
    if let Some(libraries) = own_executable().and_then(|own| drawing_libraries(&own)) {
        web_views.draw_with(libraries);
    }
    let web_surfaces = Arc::new(ManagedWebSurfaceCarrier::new(web_views, wallet, FIRST_EPOCH));
    if let Some(engine) = &engine {
        engine.draw_pages_with(web_surfaces.clone());
    }
    ProductionPorts {
        clock,
        ids,
        secrets,
        process_endpoints,
        diagnostics,
        crew,
        web_surfaces,
        web_pictures,
        browser,
        catalog_feed: Arc::new(AccountCatalog { catalog, account: Arc::clone(&link), services }),
        uploads,
        pty: Arc::new(terminals(
            composition.layout.clone(),
            composition.policy.clone(),
            composition.projects.clone(),
            Arc::clone(&link),
            Arc::clone(&egress),
        )),
        account_link: link,
        user_files,
        system,
        egress,
        customization,
        settings: composition.settings.clone(),
        wanted_ends: WantedEndsFileStore::new(&composition.layout, composition.hardening.0.clone()),
        account_gateway: Some(Wired::<dyn AccountGateway>::of(Arc::new(gateway))),
        credential_sealer,
        registration,
        prompts: engine.clone().map(Wired::<dyn codepuppy_session::Ports>::of),
        engine_control: engine.clone().map(Wired::<dyn EngineControlPort>::of),
        approvals: engine.clone().map(Wired::<dyn ApprovalReplyPort>::of),
        automation_engine,
        engine,
        workspace_fs: Some(Wired::<dyn WorkspaceFsPorts>::of(Arc::new(PlatformWorkspaceFs))),
        preview_reader: Some(Wired::<dyn PreviewReadPort>::of(Arc::new(workspace_file_reader()))),
        cloud_transport: Some(Wired::<dyn CloudTransportPort>::of(Arc::new(cloud))),
        runtimes,
    }
}

/// Composes the Production profile.
pub(super) fn compose_production(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    mut seams: HostSeams,
    instance: RunningInstance,
) -> Result<ComposedHost, CompositionError> {
    let diagnostics = Arc::new(RuntimeDiagnostics::default());
    let resolved = resolve_data_layout(layout)?;
    let storage = resolve_engine_storage(&resolved, engine_roots, None)?;
    seams.system = seams.system.kept_by(&diagnostics, &storage, database_of(&resolved, engine_roots)?);
    seams.system.storage = Some(StoragePlaces::new(resolved.clone(), storage.clone()));
    diagnostics.enter_phase(StartupPhase::L0);
    // The thread that composes the application is the one that draws it.
    diagnostics.frame().watch_current_thread();
    let sealer = credential_sealer(layout, &seams, &diagnostics)?;
    let package_sealer = package_credential_sealer(layout, &seams, &diagnostics)?;
    let composition = compose_with_sealer(layout, engine_roots, sealer.clone())?.with_package_sealer(package_sealer);
    let sealer = Some(Wired::<dyn CredentialSealer>::of(sealer));
    let ports = production_ports(&composition, layout.channel, sealer, seams, diagnostics);
    let environment = HostEnvironment::production(ports)?;
    Ok(ComposedHost { profile: CompositionProfile::Production, composition, environment, instance })
}

impl CompositionError {
    /// Whether the refusal names a capability that Production cannot serve.
    pub const fn capability(&self) -> Option<&'static str> {
        match self {
            Self::MissingProvider { capability, .. } | Self::NotAProductionAdapter { capability, .. } => {
                Some(capability)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::composition::terminals::tests::sh;

    fn account(channel: BuildChannel, root: &Path) -> String {
        let root = codepuppy_contracts::layout::DataRoot::new(root).unwrap();
        key_label(&DataRootLayout { channel, root }).unwrap().account().to_owned()
    }

    #[test]
    fn the_page_that_clears_names_the_entry_that_stays() {
        for locale in [codepuppy_ui::Locale::ZhCn, codepuppy_ui::Locale::EnUs] {
            let said = codepuppy_ui::I18nCatalog::new(locale).text(codepuppy_ui::Message::SettingsClearKeepsKey);
            assert!(said.contains(KEY_SERVICE), "{said}");
        }
    }

    #[test]
    fn every_data_root_has_a_key_of_its_own_and_the_default_one_that_of_its_channel() {
        for (channel, name) in [(BuildChannel::Dev, "dev"), (BuildChannel::Beta, "beta"), (BuildChannel::Prod, "prod")]
        {
            let default = codepuppy_platform::default_data_root(channel).unwrap();
            assert_eq!(account(channel, default.root.as_path()), name);
        }
        let make = "cd \"$(mktemp -d \"$1/cp-key-label.XXXXXX\")\" && mkdir one other && ln -s one link && pwd -P";
        let made = sh(make, &std::env::temp_dir());
        let base = Path::new(made.trim_end());
        let (one, other) = (base.join("one"), base.join("other"));
        let labels = [&one, &other].map(|root| account(BuildChannel::Prod, root));
        assert_ne!(labels[0], labels[1]);
        assert!(labels.iter().all(|label| label.starts_with("prod.")), "{labels:?}");
        // The same directory by another name is the same root, and another channel in it has another key.
        assert_eq!(account(BuildChannel::Prod, &base.join("link")), labels[0]);
        assert_ne!(account(BuildChannel::Beta, &one), labels[0]);
        sh("rm -r \"$1\"", base);
    }

    /// A wallet nothing was opened of yet.
    fn wallet() -> (WalletSurface, Arc<WalletPages>) {
        let views = PlatformWebSurfaceBackend::new(std::env::temp_dir().join("cp-no-wallet"));
        let origin = WebOrigin::parse("https://codepuppy.cn").unwrap();
        let pages = Arc::new(WalletPages {
            browser: Arc::new(NoNetwork),
            crew: host_crew(),
            open: Mutex::default(),
            awaited: Mutex::default(),
            loaded: Mutex::default(),
            failed: Mutex::default(),
            titled: Mutex::default(),
        });
        let wallet = WalletSurface {
            carrier: Arc::new(ManagedWebSurfaceCarrier::new(views, Some(origin), FIRST_EPOCH)),
            website: SignInEndpoints(Arc::default()),
            pages: Arc::clone(&pages),
        };
        (wallet, pages)
    }

    /// The account goes before the window of its wallet heard of the page, and the window is still there: it is told of
    /// no page any more, whatever that said last.
    #[test]
    fn a_window_hears_nothing_of_the_page_of_an_account_that_is_gone() {
        let (wallet, pages) = wallet();
        let (window, surface) = (WindowId::new(1), WebSurfaceHandle(1));
        *lock(&pages.open) = Some(OpenWallet { surface, window: Some(window) });
        pages.came(surface);
        wallet.account_epoch_changed(AccountEpoch::new(FIRST_EPOCH.get() + 1), WalletOwner::Nobody);
        // The page may say so only now.
        pages.titled(surface, "Wallet");
        pages.failed(surface);
        let told = (wallet.draw_in(window, None), wallet.take_failure_in(window), wallet.take_title_in(window));
        assert_eq!(told, (false, false, None));
    }

    /// A window of the wallet closed before it heard that its page was loaded. The next one, whose page does not come,
    /// hears nothing of that.
    #[test]
    fn a_page_that_was_loaded_is_no_news_of_the_window_after_its_own() {
        let (wallet, pages) = wallet();
        let [first, second] = [1, 2].map(WindowId::new);
        let opens = |surface, window| {
            *lock(&pages.open) = Some(OpenWallet { surface: WebSurfaceHandle(surface), window: Some(window) });
        };
        opens(1, first);
        pages.loaded(WebSurfaceHandle(1));
        assert_eq!([0; 2].map(|_| wallet.draw_in(first, None)), [true, false]);
        pages.loaded(WebSurfaceHandle(1));
        wallet.close_wallet_page(first);
        assert!(!wallet.draw_in(second, None), "it has no page yet");
        opens(2, second);
        assert!(!wallet.draw_in(second, None), "its own was not loaded");
        pages.loaded(WebSurfaceHandle(2));
        assert!(wallet.draw_in(second, None));

        // The user goes on before the window heard that its page is there, and the next one does not come.
        pages.failed(WebSurfaceHandle(2));
        pages.came(WebSurfaceHandle(2));
        pages.goes_on();
        assert!(!wallet.take_failure_in(second));
        pages.failed(WebSurfaceHandle(2));
        assert_eq!((wallet.draw_in(second, None), wallet.take_failure_in(second)), (true, true));
    }

    /// Repair #3: tests the real Production assembly (`compose_for_profile(Production)`): account and
    /// package credentials file under distinct `KeyStoreLabel`s, cannot open each other's sealed
    /// bytes, and deleting the account master key leaves package credentials readable after restart.
    #[test]
    fn production_assembly_uses_distinct_key_labels_and_survives_account_key_loss() {
        use std::collections::{BTreeMap, BTreeSet};
        use std::sync::Mutex;

        use codepuppy_account::{ByokKeyTable, CredentialRecord, Ports as AccountPorts, SealError};
        use codepuppy_contracts::entities::{ContentDigest, InstallScope, PackageId, ServerOwner};
        use codepuppy_contracts::layout::{DataRoot, LayoutKey};
        use codepuppy_contracts::models::ProviderId;
        use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
        use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
        use codepuppy_platform::credentials::{InMemoryMasterKeyStore, MasterKey, MasterKeyStore};
        use codepuppy_storage::packages_db::{
            DesiredState, LedgerScope, Materialization, PackageConfig, PackageInstall, PackageKey, TxOp,
        };
        use codepuppy_storage::{read_raw, write_durable};

        use crate::composition::engine::{Aspect, EngineInstanceId, EngineRuntimePorts, EngineStart};
        use crate::composition::profiles::compose_for_profile;
        use crate::runtime::{StartFailure, StopReport};

        #[derive(Default)]
        struct RecordingKeys {
            inner: InMemoryMasterKeyStore,
            created: Mutex<BTreeSet<KeyStoreLabel>>,
        }

        impl MasterKeyStore for RecordingKeys {
            fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
                self.inner.load_key(label)
            }

            fn load_or_create_key(
                &self,
                label: &KeyStoreLabel,
                source: &dyn codepuppy_platform::SecretSource,
            ) -> Result<MasterKey, SealError> {
                self.created.lock().unwrap().insert(label.clone());
                self.inner.load_or_create_key(label, source)
            }
        }

        struct DormantEngine;
        impl EngineActivatorPort for DormantEngine {
            fn engine_owner(&self) -> ServerOwner {
                ServerOwner::Managed
            }
            fn activate_engine(&self, _: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
                Err(StartFailure::clean("unavailable"))
            }
            fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
                StopReport::Released
            }
            fn disconnect_engine(&self, _: EngineInstanceId) {}
            fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
                false
            }
        }

        let made = sh("cd \"$1\" && cd \"$(mktemp -d ./cp-prod-sealer.XXXXXX)\" && pwd -P", &std::env::temp_dir());
        let root_path = PathBuf::from(made.trim_end());
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root_path.clone()).unwrap() };
        let keys = Arc::new(RecordingKeys::default());
        let assemble = || {
            let mut seams = HostSeams::system(&layout, Arc::new(DormantEngine), |_| None).unwrap();
            seams.key_store = keys.clone();
            let codepuppy_platform::InstanceClaim::First(instance) = codepuppy_platform::claim_instance(
                layout.root.as_path(),
                &codepuppy_platform::HandedLaunch::default(),
                std::time::Duration::from_secs(5),
            )
            .unwrap() else {
                panic!("expected fresh running instance claim");
            };
            compose_for_profile(
                CompositionProfile::Production,
                &layout,
                &EngineStorageRoots::IsolatedUnderDataRoot,
                seams,
                instance,
            )
            .unwrap()
        };

        let at = UtcTimestamp::from_epoch_millis(1_766_275_200_000);
        let pkg_key = PackageKey { id: PackageId::new("acme:notes").unwrap(), scope: InstallScope::Global };
        let secret_path = {
            let composed = assemble();
            let mut byok = ByokKeyTable::default();
            byok.set(ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("FAKE-prod-byok"))).unwrap();
            composed.composition.credentials.store(CredentialRecord::ByokKeys(&byok)).unwrap();

            let ledger = composed.composition.packages_source().open();
            let db = (ledger.create)().unwrap();
            db.recover_incomplete_transactions(at).unwrap();
            let digest = Sha256Digest::hash_bytes(b"prod-pkg");
            let prepared = db.begin(TxOp::Install, at).unwrap();
            let install = PackageInstall {
                package_id: pkg_key.id.clone(),
                scope: LedgerScope::Global,
                manifest_json: String::from(
                    r#"{"id":"acme:notes","provider":"acme","name":"Notes","entries":[],"secrets":[{"id":"token","componentId":"$package","label":"Token","targets":[]}]}"#,
                ),
                manifest_digest: digest,
                materialization: Materialization::Copy { content: ContentDigest::new(digest) },
                desired_state: DesiredState::Enabled,
                source_key: None,
                install_metadata_json: None,
                preinstalled: false,
                components: Vec::new(),
                grants: Vec::new(),
            };
            let config = PackageConfig {
                options: BTreeMap::new(),
                secrets: BTreeMap::from([(String::from("token"), Redacted::new(String::from("FAKE-prod-pkg")))]),
            };
            db.finish(db.install_package_with_config_tx(&prepared, &install, Some(&config), at).unwrap(), at).unwrap();
            let snapshot = db
                .runtime_snapshot(&codepuppy_storage::packages_db::RuntimeSnapshotInputs {
                    plugin_data: composed.composition.layout.path(LayoutKey::Packages),
                    platform: None,
                    trust_prompt_version: 1,
                    unavailable_entries: &std::collections::HashSet::new(),
                })
                .unwrap();
            let reference = snapshot.packages[0].secret_refs["token"].clone();
            let path = PathBuf::from(reference.strip_prefix("{file:").unwrap().strip_suffix('}').unwrap());

            // Cross-purpose opening fails even before removing any key.
            let RawReadOutcome::Bytes(byok_bytes) =
                read_raw(composed.composition.layout.path(LayoutKey::ByokKeys)).unwrap()
            else {
                panic!("missing byok")
            };
            let RawReadOutcome::Bytes(pkg_bytes) = read_raw(&path).unwrap() else { panic!("missing pkg secret") };
            assert_eq!(db.open_secret(&pkg_key, "token", &byok_bytes), Err(SealError::Unreadable));
            assert_eq!(db.open_secret(&pkg_key, "token", &pkg_bytes).unwrap().expose_secret(), "FAKE-prod-pkg");
            path
        };

        // Production assembly filed two distinct KeyStoreLabels under KEY_SERVICE.
        let account_label = key_label(&layout).unwrap();
        let package_label = KeyStoreLabel::new(KEY_SERVICE, format!("{}.packages", account_label.account())).unwrap();
        assert_ne!(account_label, package_label);
        let created: BTreeSet<KeyStoreLabel> = keys.created.lock().unwrap().clone();
        assert_eq!(created, BTreeSet::from([account_label.clone(), package_label.clone()]));

        // Deleting the account master key invalidates account BYOK after a fresh Production
        // assembly, while the package secret still opens cleanly.
        keys.inner.remove(&account_label);
        let reopened = assemble();
        let report = reopened.composition.credentials.read_restored();
        assert!(report.restored.byok.configured_providers().is_empty());
        assert!(report.unreadable.contains(&LayoutKey::ByokKeys));

        let ledger = reopened.composition.packages_source().open();
        let db = ledger.existing.unwrap().expect("existing packages.db");
        let RawReadOutcome::Bytes(pkg_bytes) = read_raw(&secret_path).unwrap() else { panic!("missing pkg secret") };
        assert_eq!(db.open_secret(&pkg_key, "token", &pkg_bytes).unwrap().expose_secret(), "FAKE-prod-pkg");

        // Package bytes placed into byok-keys.json cannot be opened as account BYOK either.
        write_durable(
            reopened.composition.layout.path(LayoutKey::ByokKeys),
            &pkg_bytes,
            Confidentiality::OwnerOnly,
            &PlatformWriteHardening,
        )
        .unwrap();
        let cross = reopened.composition.credentials.read_restored();
        assert!(cross.restored.byok.configured_providers().is_empty());
        assert!(cross.unreadable.contains(&LayoutKey::ByokKeys));
        drop(reopened);
        sh("rm -r \"$1\"", &root_path);
    }
}
