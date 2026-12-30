//! Customization Center use cases: page presses change the extensions ledger on the background
//! lane; programmatic changes and engine reports run off the frame.
//!
//! A press that needs the network, the user's browser or another process goes through three lanes'
//! work in turn: the host lane says what is needed, the part that waits runs on a lane of its own
//! without holding the extensions host, and the host lane checks and commits what came back. The
//! window says it is loading until the last step, and every step's failure is named there. Each step
//! carries the [`Press`] it belongs to and answers that one, whatever the window was asked since.

use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_contracts::entities::{InstallScope, ToolOrigin};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_engine::sidecar_wire::{HubInstallRequest, InstallSubjectScope, PackageLanguageOpen};
use codepuppy_engine::{ConnectorCalls, EngineApproval, EngineConnectionHandle};
use codepuppy_extensions::call_log::{CallLog, CallTurn, CallsOf};
use codepuppy_extensions::catalog::{CatalogFreshness, ReadingState};
use codepuppy_extensions::change::{WaitingCall, denied};
use codepuppy_extensions::chat_install::{AllowedInstalls, InstallCard, UnreadInstall};
use codepuppy_extensions::conversion::ConvertedPlugin;
pub use codepuppy_extensions::foreign_import::ForeignFailure;
use codepuppy_extensions::foreign_import::{
    ForeignBatchItem, ForeignBatchProgress, ForeignBatchRunner, ForeignImportSession, ForeignScanToken,
};
use codepuppy_extensions::install_desk::Joined;
use codepuppy_extensions::mirrors::DownloadMirrors;
use codepuppy_extensions::own_connector::{OwnConnector, OwnConnectorForm, OwnConnectorRefusal, OwnPackage};
use codepuppy_extensions::presses::{Awaited, Presses};
use codepuppy_extensions::rounds::Rounds;
use codepuppy_extensions::secrets::SecretNeed;
use codepuppy_extensions::sign_in::{SignIn, SignInDialog};
use codepuppy_extensions::sources::desk::{Asked, Inquiry, SourceDesk};
use codepuppy_extensions::sources::search::Refer;
use codepuppy_extensions::start::StartId;
use codepuppy_extensions::supervisor::SupervisorEvent;
use codepuppy_models::{BaseUrlRejection, classify_base_url};
pub use codepuppy_platform::ForeignSourceEnv;
use codepuppy_preview::PreviewReadError;
use codepuppy_settings::WrittenChange;
use codepuppy_storage::packages_db::{LedgerScope, PackageKey, SecretSealPlan};
use codepuppy_ui::Message;
use codepuppy_ui::components::ToastLook;
use codepuppy_ui::system::PowerChange;
use feature_customization::{
    BuiltinChange, CallsPress, CustomizationChannel, ItemRef, Opened, OptionRow, OwnConnectorField, PageDialog,
    PageLook, PageTab, Said, Shown, SkillRef, StartRef, Told, ToolsPress, Written,
};

use super::extensions_host::{
    AskedSkill, ConnectorRuntime, ConnectorTurn, ConnectorWord, CustomizationServices, ExtensionsLook, ForeignEntry,
    InstallEnd, InstallStep, PackageFetch, PackageFiles, ShownFile,
};
use super::local_import::read_import;
use super::receipts::{nothing, told};
use super::*;
use crate::bindings::package_tools;
use crate::bindings::sidebar::PackageList;
use crate::composition::engine::EngineDemand;
use crate::shell::SystemAsk;
use crate::windows::PageTextField;

mod project_trust;
mod sign_in;
mod sources;
mod starts;

use self::project_trust::ProjectAsked;
pub(crate) use self::project_trust::{ProjectAnswer, ProjectQuestion};

/// The extensions ledger and where it opens from; page presses change it on the background lane.
pub(super) struct ExtensionsScope {
    host: Arc<Mutex<ExtensionsHost>>,
    /// The installed packages after the last change, for pages and readers.
    view: ExtensionsView,
    /// Which look at the host that is.
    seen: u64,
    /// The ledger was opened: what is not in the view is not installed.
    is_read: bool,
    /// How the catalog was asked last what it has, for a page or for an engine.
    asked: Arc<Mutex<CatalogFreshness>>,
    /// The installs the user allowed on their cards in chats. An engine asks for each once it has the answer.
    allowed: Arc<Mutex<AllowedInstalls>>,
    /// Opens the ledger of a staged start, for the host or for an engine that asks first.
    restore: Arc<ExtensionsRestore>,
    /// Opens the ledger again after a data clear.
    source: PackagesLedgerSource,
    runtime_snapshot: ExtensionRuntimeSnapshotStore,
    clock: Arc<dyn ClockPort>,
    /// Writes down what failed, and says under which number.
    refers: Box<Refer<'static>>,
    /// When what runs is looked at again.
    rounds: Rounds,
    /// The folders of the windows as the connectors were last told of them.
    shown: BTreeSet<CanonicalDirectory>,
    /// Connections may still be open to the service of a connector that went with one of those folders.
    leaves_open: bool,
    /// The computer went to sleep or woke, which the supervisor hears of with the next look.
    power: Option<PowerChange>,
    /// The packages whose files are on their way.
    fetching: usize,
    /// The presses that wait for an install another one began.
    joined: Joined<(Press, Installing), CustomizationError>,
    /// An account change not yet submitted to the extensions host because the host lane was full.
    account_due: Option<(
        AccountEpoch,
        Option<codepuppy_contracts::entities::AccountId>,
        Option<codepuppy_contracts::entities::AccountId>,
    )>,
    /// The connectors that are on in the configuration as it was read last, while no lane took them for the extensions
    /// host.
    configuration_due: Option<BTreeMap<String, Sha256Digest>>,
    /// The name of a connector is free that was to change hands, and the extensions host has yet to go on with it.
    is_name_free: Arc<AtomicBool>,
    /// The newer versions of what this app came with waited for the engines and may come now, while no lane took them.
    updates_due: bool,
    /// The key store of the system is to be asked for what is sealed of the packages that are on, while it is asked
    /// already or no lane took that.
    opens_due: bool,
    /// It is asked, and has not answered yet.
    is_opening: bool,
    /// The presses that switched something on, each with what of that is still [being read](ExtensionsLook::being_read).
    await_keys: Vec<(Press, Vec<SecretNeed>)>,
    /// That of what is shown.
    being_read: Vec<SecretNeed>,
    /// How often a window pressed for something that is answered later.
    presses: u64,
    /// Where Claude Code and Codex setups and environment variables are read from.
    foreign_env: ForeignSourceEnv,
}

pub(super) const fn later(now: MonotonicInstant, seconds: u32) -> MonotonicInstant {
    MonotonicInstant::from_nanos(now.nanos().saturating_add(seconds as u64 * 1_000_000_000))
}

/// An install that is on its way, and what is told of it once it is done.
#[derive(Clone)]
struct Installing {
    item: ItemRef,
    said: Said,
}

/// What a window has of the Customization Center: what it chose and typed there, and what it waits for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomizationWindow {
    look: PageLook,
    /// The calls of the connectors of the package that is shown, while the page is turned to them.
    calls: CallLog<ConnectorCalls>,
    own_connector: OwnConnectorForm<BaseUrlRejection>,
    /// Discovered Claude Code and Codex setup entries for this window's import dialog.
    foreign: ForeignImportSession,
    presses: Presses,
    /// What the last of them ended in.
    told: Told,
    /// What the window asks about the project of its chat, whichever page it shows.
    project: ProjectAsked,
    /// The sign-in with the service of a connector, over whichever page it was asked for on.
    sign_in: SignInDialog,
}

impl Deref for CustomizationWindow {
    type Target = PageLook;

    fn deref(&self) -> &PageLook {
        &self.look
    }
}

impl DerefMut for CustomizationWindow {
    fn deref_mut(&mut self) -> &mut PageLook {
        &mut self.look
    }
}

impl WindowPart for CustomizationWindow {
    fn forget(&mut self) -> Self {
        // Nobody is to be signed in to what goes.
        self.sign_in.leave();
        std::mem::take(self)
    }

    fn take_back(&mut self, left: Self, _: bool) {
        self.own_connector.take_back(left.own_connector);
        self.told.take_back(left.told);
        let is_the_same_page = self.look.take_back(left.look);
        self.presses.take_back(left.presses, is_the_same_page);
        if is_the_same_page {
            if left.calls.is_open() {
                self.calls.open();
            }
            self.foreign = left.foreign;
        }
    }
}

impl CustomizationWindow {
    /// What the window asks about the project of its chat.
    pub fn project_question(&self) -> Option<&ProjectQuestion> {
        self.project.question()
    }

    /// What it knows of that project, asked or not.
    pub const fn project_known(&self) -> Option<&ProjectQuestion> {
        self.project.known()
    }

    pub const fn is_project_unread(&self) -> bool {
        self.project.is_unread()
    }

    pub const fn calls(&self) -> &CallLog<ConnectorCalls> {
        &self.calls
    }

    pub fn dialog(&self) -> Option<PageDialog> {
        if self.sources().is_open() { Some(PageDialog::Source) } else { self.look.dialog() }
    }

    /// The dialog the field keyed `key` is in, and what it is about.
    pub fn dialog_of(&self, key: &str) -> Option<(&Shown, PageDialog)> {
        Some((self.shown(), self.dialog().filter(|dialog| dialog.has(key))?))
    }

    /// What the user looks for: in the list, and outside the catalogue.
    pub fn search(&self) -> &str {
        self.presses.sources.search().typed()
    }

    /// What the page shows is on its way out, for what [`PageLook`] does to it: the calls that are read for it and the
    /// dialog of a source go with it.
    fn leave(&mut self) -> &mut PageLook {
        self.calls.close();
        self.presses.sources.close();
        &mut self.look
    }

    /// Shows `shown` from outside the list the user was in, on `channel` where one is named: what was looked for there
    /// is not looked for any more.
    fn go_to(&mut self, channel: Option<CustomizationChannel>, shown: Shown) {
        self.presses.sources.stop_search();
        self.leave().go_to(channel, shown);
    }

    /// Goes on to `shown`, unless the page stays.
    fn follow(&mut self, shown: Option<Shown>) {
        if let Some(shown) = shown {
            self.leave().show(shown);
        }
    }

    /// Turns the page that is shown to `tab`.
    fn turn_to(&mut self, tab: PageTab) {
        self.look.turn_to(tab);
        match tab {
            PageTab::At(_) | PageTab::Tools => self.calls.close(),
            PageTab::Calls => self.calls.open(),
        }
    }

    /// What was typed of a connector of the user's own.
    pub const fn own_connector(&self) -> &OwnConnector {
        self.own_connector.typed()
    }

    /// What of it kept it from being added.
    pub const fn own_refused(&self) -> Option<OwnConnectorRefusal<BaseUrlRejection>> {
        self.own_connector.refused()
    }

    /// What stands in `field` of the form for one.
    pub(crate) fn own_text(&self, field: OwnConnectorField) -> &str {
        let typed = self.own_connector.typed();
        match field {
            OwnConnectorField::Name => &typed.name,
            OwnConnectorField::Command => &typed.command,
            OwnConnectorField::Address => &typed.address,
            OwnConnectorField::Settings => &typed.settings,
            OwnConnectorField::Secrets => typed.secrets.expose_secret(),
        }
    }

    pub(crate) const fn foreign(&self) -> &ForeignImportSession {
        &self.foreign
    }

    pub const fn sources(&self) -> &SourceDesk {
        &self.presses.sources
    }

    /// What the page says of the presses of the window.
    pub fn notice(&self) -> Option<Said> {
        self.told.notice(self.presses.works_on_page())
    }

    /// Whether the connector that was typed is being added.
    pub fn adds_own(&self) -> bool {
        self.presses.adds_own()
    }

    /// Whether an install of the package `id` is on its way for the window.
    pub fn waits_for(&self, id: &PackageId) -> bool {
        self.installs(id.as_str())
    }

    /// Whether the installed package `key` is being brought up to date, or an install of it is on its way.
    pub fn is_busy_with(&self, key: &PackageKey) -> bool {
        self.presses.is_busy_with(key)
    }

    /// [`Self::waits_for`] of a package that is only known by the words of a source.
    pub fn installs(&self, id: &str) -> bool {
        self.presses.installs(id)
    }

    /// The press `number` came to this. What the window was asked since goes on.
    fn answer(&mut self, number: u64, said: Option<Said>) {
        self.sign_in.end(number);
        if self.presses.answer(number).is_some() {
            self.told.tell(said);
            self.tell_checked();
        }
    }

    /// Says what a check of the window came to, once it is over.
    fn tell_checked(&mut self) {
        self.told.tell(self.presses.sources.checked().map(customization_binding::checked_notice));
    }
}

/// A press of `window` that is answered by the last of its steps.
#[derive(Clone, Copy)]
struct Press {
    window: WindowId,
    /// Who was signed in as it was made.
    account: AccountEpoch,
    number: u64,
}

/// What the extensions do for their own receipts.
pub(super) enum ExtensionsEffect {
    /// Show the ledger as it is: a change of it did not say how it ended.
    LookAgain,
    /// Something of what is on is sealed, and the key store of the system has yet to be asked for it.
    OpenSecrets,
    /// Engines may not have heard that these plugins were switched off.
    TellAgain(Vec<ConnectorTurn>),
    /// Ask the sources for the rest of what a window wants to know.
    LookOutside(WindowId, Vec<Inquiry>),
    /// Ask a source for what a chat wants to install.
    ReadForChat(Box<UnreadInstall<HubInstallRequest>>),
    /// Seal the keys a package comes with whose files are here, and install it.
    SealFiles(Box<FilesFor>),
    /// Something ended that other presses may wait for.
    AnswerJoined,
    /// The user's own configuration may say something else now, and the engines that run are to work by it. These are
    /// the connectors that are on in it.
    FollowConfiguration(BTreeMap<String, Sha256Digest>),
    /// A page has some of the calls it is turned to, and may be short of others.
    ReadCalls,
    /// The active account changed: waiting install cards of earlier accounts go at once, and the
    /// departed account is remembered so it is told once when it returns.
    AccountChanged {
        epoch: AccountEpoch,
        previous: Option<codepuppy_contracts::entities::AccountId>,
        current: Option<codepuppy_contracts::entities::AccountId>,
    },
}

/// The files of a package that is to be installed, with the press that waits for it. Nobody else has any.
pub(super) struct FilesFor {
    files: PackageFiles<SecretSealPlan>,
    by: Option<(Press, Installing)>,
}

/// Opens the extensions ledger of a staged start, once, for whoever needs it first: the host after
/// its first frame, or an engine that asks about the installed packages before that.
pub(super) struct ExtensionsRestore {
    pub(super) due: Mutex<bool>,
    source: PackagesLedgerSource,
    snapshot: ExtensionRuntimeSnapshotStore,
    generation: EngineGeneration,
    clock: Arc<dyn ClockPort>,
}

impl ExtensionsRestore {
    /// Opens, recovers and publishes the ledger into `host` unless that was done. Whoever comes
    /// meanwhile waits for it, so nothing is opened here that the key store of the system has to be asked for.
    pub(super) fn run(&self, host: &Mutex<ExtensionsHost>) {
        let mut due = self.due.lock().unwrap_or_else(PoisonError::into_inner);
        if !std::mem::replace(&mut *due, false) {
            return;
        }
        put_ledger(host, self.source.open(), self.snapshot.clone(), self.generation, self.clock.as_ref());
        // Whoever waits for what is installed waits for these as well: the first engine has them.
        host.lock().unwrap_or_else(PoisonError::into_inner).install_preinstalled(self.clock.now_utc());
    }
}

/// Opens an extensions host over `ledger` in the place of `host`, whose ledger closes with it, and looks at
/// what it holds. What is connected to it stays.
fn put_ledger(
    host: &Mutex<ExtensionsHost>,
    ledger: crate::composition::PackagesLedger,
    snapshot: ExtensionRuntimeSnapshotStore,
    generation: EngineGeneration,
    clock: &dyn ClockPort,
) -> ExtensionsLook {
    let mut opened = ExtensionsHost::open(ledger, snapshot, generation, clock);
    let mut held = host.lock().unwrap_or_else(PoisonError::into_inner);
    opened.take_over(&mut held);
    opened.take_up_kept_catalog();
    *held = opened;
    held.look()
}

/// How far a press got in the order of the ledger's changes with the keys it comes with.
enum Given<T, K> {
    /// It has none, about which nobody is asked: it is on record.
    Done(T),
    /// These are sealed first.
    ToSeal(K),
}

/// How far one step of a press got it.
enum Step {
    /// Another step says how it ends.
    GoesOn,
    /// It is over, with what the page says about it.
    Ends(Option<Said>),
}

pub(crate) const fn language(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "zh",
        Locale::EnUs => "en",
    }
}

/// What `act` came to, and what is installed after it. What of that is sealed is
/// [asked for](ExtensionsScope::changed) once this is settled: the lane is that of every other change.
fn act_and_look<T>(host: &Mutex<ExtensionsHost>, act: impl FnOnce(&mut ExtensionsHost) -> T) -> (T, ExtensionsLook) {
    let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
    let found = act(&mut host);
    (found, host.look())
}

impl ExtensionsScope {
    /// Opens the ledger `packages`, which holds nothing yet in a staged start.
    pub(super) fn start(
        packages: crate::composition::PackagesLedger,
        source: PackagesLedgerSource,
        runtime_snapshot: ExtensionRuntimeSnapshotStore,
        generation: EngineGeneration,
        clock: Arc<dyn ClockPort>,
        refers: Box<Refer<'static>>,
        is_staged: bool,
    ) -> Self {
        let host = ExtensionsHost::open(packages, runtime_snapshot.clone(), generation, clock.as_ref());
        let host = Arc::new(Mutex::new(host));
        // Without a stage all of the start comes before the first frame, and nothing is open yet that could wait.
        ExtensionsHost::open_secrets(&host);
        let view = host.lock().unwrap_or_else(PoisonError::into_inner).view();
        let restore = ExtensionsRestore {
            due: Mutex::new(is_staged),
            source: source.clone(),
            snapshot: runtime_snapshot.clone(),
            generation,
            clock: Arc::clone(&clock),
        };
        Self {
            view,
            seen: 0,
            is_read: !is_staged,
            asked: Arc::default(),
            allowed: Arc::default(),
            host,
            restore: Arc::new(restore),
            source,
            runtime_snapshot,
            clock,
            refers,
            rounds: Rounds::default(),
            shown: BTreeSet::new(),
            leaves_open: false,
            power: None,
            updates_due: false,
            opens_due: false,
            is_opening: false,
            await_keys: Vec::new(),
            being_read: Vec::new(),
            fetching: 0,
            joined: Joined::default(),
            account_due: None,
            configuration_due: None,
            is_name_free: Arc::default(),
            presses: 0,
            foreign_env: ForeignSourceEnv::system(),
        }
    }

    /// The extensions host, which its lanes and the engines share.
    pub(super) const fn shared(&self) -> &Arc<Mutex<ExtensionsHost>> {
        &self.host
    }

    pub(super) const fn restorer(&self) -> &Arc<ExtensionsRestore> {
        &self.restore
    }

    /// How the catalog was asked last what it has.
    pub(super) const fn freshness(&self) -> &Arc<Mutex<CatalogFreshness>> {
        &self.asked
    }

    /// Held to the end of the whole expression it stands in: one that asks for it twice waits for itself.
    fn asked(&self) -> MutexGuard<'_, CatalogFreshness> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How far the catalog was read.
    fn catalog_reading(&self) -> ReadingState {
        self.asked().reading(self.view.shelf.is_some())
    }

    /// Whether the catalogue is read now, by itself or for one of `windows`.
    fn is_checking_catalog(&self, windows: &WindowManager) -> bool {
        let is_pressed = |state: &WindowState| state.parts.extensions().presses.asks_catalog();
        self.asked().is_asked() || windows.values().any(is_pressed)
    }

    /// The supervisor of the code of the packages hears that the computer goes to sleep or woke before it judges any
    /// more. The last of these is what counts.
    pub(super) const fn tell_supervisor(&mut self, change: PowerChange) {
        self.power = Some(change);
    }

    /// The installs the user allowed on their cards in chats.
    pub(super) const fn allowed_in_chats(&self) -> &Arc<Mutex<AllowedInstalls>> {
        &self.allowed
    }

    /// Finds what the card of an install says that an engine asks about, and what allowing it agrees to. Reads the
    /// ledger and the catalog: off the frame only.
    pub(super) fn cards_of_installs(
        &self,
        locale: Locale,
    ) -> impl Fn(&EngineApproval, Option<&ApprovalOrigin>) -> Option<InstallCard> + Send + 'static {
        let (host, restore) = (Arc::clone(&self.host), Arc::clone(&self.restore));
        move |asked, origin| {
            let request = asked.asked_install()?;
            // One for the project of a chat nobody can name is for none.
            let project = origin.map(|origin| (origin.project.clone(), origin.directory.clone()));
            let is_for_project = request.scope == Some(InstallSubjectScope::ThisProject);
            let project = if is_for_project { Some(project?) } else { None };
            restore.run(&host);
            let host = host.lock().unwrap_or_else(PoisonError::into_inner);
            host.install_card(&request, project, language(locale))
        }
    }

    /// The installed packages as every window shows them.
    pub(super) const fn view(&self) -> &ExtensionsView {
        &self.view
    }

    /// Where the ledger of an emptied data root opens from.
    pub(super) const fn source(&self) -> &PackagesLedgerSource {
        &self.source
    }

    pub(super) const fn runtime_snapshot(&self) -> &ExtensionRuntimeSnapshotStore {
        &self.runtime_snapshot
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, ExtensionsHost> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows the installed packages as they are now, with what of them is sealed. It waits for the ledger and for the
    /// key store of the system: off the frame only.
    pub(super) fn look_again(&mut self) {
        ExtensionsHost::open_secrets(&self.host);
        let look = self.lock().look();
        self.show(look);
    }

    /// [`HostCore::open_stored_extensions`] on this thread. Off the frame only.
    pub(super) fn open_here(&mut self) {
        self.restore.run(&self.host);
        self.is_read = true;
        self.look_again();
    }

    /// The options of the installed package `page` shows.
    fn options_on(&self, page: &PageLook) -> Option<&[OptionRow]> {
        let selected = page.selected()?;
        self.view.package(&selected.id, &selected.scope).map(|row| row.options.as_slice())
    }

    /// The text field of an option on `page` that is keyed `key`, with what typing goes on from.
    pub(super) fn option_text(&self, page: &PageLook, key: &str) -> Option<(PageTextField, String)> {
        let (field, row, text) = page.option_text(self.options_on(page)?, key)?;
        Some((PageTextField::Option { field, secret: row.sensitive }, text))
    }

    /// The installed packages for a sidebar.
    pub(super) fn listed(&self) -> PackageList<'_> {
        match &self.view {
            _ if !self.is_read => PackageList::Loading,
            view if view.is_unreadable => PackageList::Failed,
            view => PackageList::Known(&view.packages),
        }
    }

    /// Shows what a change left, and has the key store asked for what of it is sealed.
    fn changed(&mut self, look: ExtensionsLook, effects: &mut Effects) {
        if look.is_sealed {
            effects.look_again(ExtensionsEffect::OpenSecrets);
        }
        self.show(look);
        self.keys_answered(effects);
    }

    /// Ends the presses that wait for keys none of which is being read any more, by the last look there was: the key store
    /// answered, or nothing needs them.
    fn keys_answered(&mut self, effects: &mut Effects) {
        let is_read = |of: &mut (Press, Vec<SecretNeed>)| !of.1.iter().any(|key| self.being_read.contains(key));
        self.await_keys.extract_if(.., is_read).for_each(|(press, _)| press.ended(effects));
    }

    /// Shows what a look at the host found, unless a later one is shown already.
    fn show(&mut self, look: ExtensionsLook) {
        let ExtensionsLook { number, view, being_read, .. } = look;
        if number > self.seen {
            if view.configuration != self.view.configuration {
                self.connectors_changed();
            }
            (self.seen, self.view, self.being_read) = (number, view, being_read);
        }
    }

    /// The connectors the engine runs may not be as they were. It is asked how they are with the next turn.
    fn connectors_changed(&mut self) {
        self.rounds.changed(self.clock.monotonic());
    }

    /// The lane for what a plugin needs of the outside besides its files, for which no package waits: its own, or `beside`
    /// while the files of some package are on their way, which can take minutes.
    const fn outside_lane(&self, beside: LaneName) -> LaneName {
        if self.fetching == 0 { LaneName::ExtensionCall } else { beside }
    }

    /// Whether `item` is a plugin of a project that goes on only once the user agrees to its code.
    fn awaits_code_consent(&self, item: &ItemRef) -> bool {
        self.view.package(&item.id, &item.scope).is_some_and(|row| row.awaits_code_consent)
    }

    /// Has the engine told with the next turn of the connectors it did not follow everywhere the last time.
    fn tell_left_connectors(&mut self) {
        if let Ok(mut held) = self.host.try_lock()
            && held.turned_again()
        {
            self.view.turned = held.view().turned;
        }
    }

    /// The skill the page showed as `shown`, as long as it is that one.
    fn asked_skill(&self, shown: &SkillRef) -> Result<AskedSkill, HostError> {
        let mut asked = self.view.skills.iter();
        let asked = asked.find(|asked| customization_binding::skill_ref(asked).as_ref() == Some(shown));
        asked.cloned().ok_or(CustomizationError::ConsentChanged.into())
    }

    /// An install of `item` with what is told of it: one that is there already is updated.
    fn installing(&self, item: &ItemRef, locale: Locale) -> Installing {
        let is_there = self.view.state_of(&item.id, &item.scope).is_some();
        let name = customization_binding::package_name(&self.view, &item.id, locale);
        Installing { item: item.clone(), said: Said::installed(name, is_there) }
    }

    /// Clears waiting install cards of earlier accounts right away and records the account change
    /// for the host lane.
    fn follow_account(
        &mut self,
        epoch: AccountEpoch,
        previous: Option<codepuppy_contracts::entities::AccountId>,
        current: Option<codepuppy_contracts::entities::AccountId>,
    ) {
        self.view.consents.clear();
        self.view.requested.clear();
        self.view.install_ended_by_account_change = false;
        let look = self.host.try_lock().ok().map(|mut host| {
            host.account_changed(epoch, previous.clone(), current.clone());
            host.look()
        });
        if let Some(look) = look {
            self.show(look);
        }
        self.account_due = Some((epoch, previous, current));
    }

    /// Consumes the ended-by-account-change notice for the active account once so the page tells it once.
    fn take_ended_notice(&mut self) -> bool {
        if !self.view.install_ended_by_account_change {
            return false;
        }
        let taken = self.host.try_lock().ok().map(|mut host| (host.take_ended_notice(), host.look()));
        let Some((took, look)) = taken else { return false };
        self.show(look);
        took
    }

    /// A look at the ledger as it is, for the host lane, whoever is signed in by then: it is the computer's.
    fn view_job<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut ExtensionsHost) -> T + Send + 'static,
        then: impl FnOnce(&mut Own<'_, Self>, T) -> Option<HostError> + Send + 'static,
    ) -> Job<Self> {
        self.view_step(act, |own, found, _| then(own, found))
    }

    /// [`Self::view_job`] after which something goes on.
    fn view_step<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut ExtensionsHost) -> T + Send + 'static,
        then: impl FnOnce(&mut Own<'_, Self>, T, &mut Effects) -> Option<HostError> + Send + 'static,
    ) -> Job<Self> {
        let host = Arc::clone(&self.host);
        let look = Job::on(LaneName::Host, move || {
            let (found, look) = act_and_look(&host, act);
            let settle: Settle<Self> = Box::new(move |own, _, effects| {
                own.changed(look, effects);
                then(own, found, effects)
            });
            settle
        });
        look.within(&[])
    }

    /// Fetches the files of a package that no page waits for, and commits the install. Whoever asked for it in a chat
    /// asks what became of it by its name; a page that waits for the same hears of it as well.
    fn quiet_install_job(&mut self, fetch: PackageFetch) -> Job<Self> {
        self.fetching += 1;
        let fetch = Job::on(LaneName::ExtensionIo, move || {
            let files = fetch.run();
            let settle: Settle<Self> = Box::new(move |own, _, effects| {
                own.fetching -= 1;
                match files {
                    Ok(files) => Self::have_files(FilesFor { files, by: None }, effects),
                    Err(_) => effects.settle(ExtensionsEffect::AnswerJoined),
                }
                None
            });
            settle
        });
        fetch.within(&[]).lost_untold().if_lost(|own, _, effects| {
            own.fetching -= 1;
            effects.settle(ExtensionsEffect::AnswerJoined);
        })
    }

    /// The files of a package are here, and it is installed next. The keys it comes with are sealed before, where no other
    /// package waits for what the key store of the system asks the user.
    fn have_files(package: FilesFor, effects: &mut Effects) {
        if package.files.is_plain() {
            effects.go_on(Self::seal_job(LaneName::Host, package));
        } else {
            effects.settle(ExtensionsEffect::SealFiles(Box::new(package)));
        }
    }

    /// Seals the keys of `package` on `lane`, then commits the install in the order of the ledger's changes.
    fn seal_job(lane: LaneName, FilesFor { files, by }: FilesFor) -> Job<Self> {
        let Some((press, installing)) = by else {
            let seal = Job::on(lane, move || {
                let files = files.seal();
                let settle: Settle<Self> = Box::new(move |own, _, effects| {
                    let Ok(files) = files else {
                        effects.settle(ExtensionsEffect::AnswerJoined);
                        return None;
                    };
                    let clock = Arc::clone(&own.clock);
                    let install = move |host: &mut ExtensionsHost| host.install_files(files, clock.now_utc());
                    effects.go_on(own.view_step(install, |_, _, effects| {
                        effects.settle(ExtensionsEffect::AnswerJoined);
                        None
                    }));
                    None
                });
                settle
            });
            let lost = |_: &mut Own<'_, Self>, _: Standing, effects: &mut Effects| {
                effects.settle(ExtensionsEffect::AnswerJoined);
            };
            return seal.within(&[]).lost_untold().if_lost(lost);
        };
        press.outside(
            lane,
            move || files.seal(),
            move |own, files, effects| {
                let install =
                    move |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.install_files(files, clock.now_utc());
                effects.go_on(own.step(press, install, move |own, is_there, _| match is_there {
                    true => own.installed(press, installing),
                    false => Step::Ends(None),
                }));
                Step::GoesOn
            },
        )
    }

    /// Goes on with what chats asked to install after `act`: the files of the ones are fetched, and the sources of the
    /// others are read.
    fn chats_job(&self, act: impl FnOnce(&mut ExtensionsHost) + Send + 'static) -> Job<Self> {
        let due = |host: &mut ExtensionsHost| {
            act(host);
            host.take_due()
        };
        self.view_step(due, |own, (agreed, unread), effects| {
            agreed.into_iter().for_each(|fetch| effects.go_on(own.quiet_install_job(fetch)));
            unread.into_iter().for_each(|unread| effects.raise(ExtensionsEffect::ReadForChat(Box::new(unread))));
            None
        })
    }

    /// Brings the packages this app came with to the newer versions the catalog has for them. Nobody pressed for it or
    /// hears of it: one that fails is fetched again with the next catalog.
    fn update_own_job(&self) -> Job<Self> {
        self.view_step(
            |host| host.own_updates(),
            |own, updates, effects| {
                for fetch in updates {
                    effects.go_on(own.quiet_install_job(fetch));
                }
                None
            },
        )
    }

    /// One step of `press` on the host lane: `act` reads or changes the extensions host, the page shows what
    /// it left, and `then` goes on from there.
    fn step<T: Send + 'static>(
        &self,
        press: Press,
        act: impl FnOnce(&mut ExtensionsHost, &dyn ClockPort) -> Result<T, CustomizationError> + Send + 'static,
        then: impl FnOnce(&mut Own<'_, Self>, T, &mut Effects) -> Step + Send + 'static,
    ) -> Job<Self> {
        let (host, clock) = (Arc::clone(&self.host), Arc::clone(&self.clock));
        press.job(LaneName::Host, move || {
            let (result, look) = act_and_look(&host, |host| act(host, clock.as_ref()));
            Box::new(move |own, standing, effects| {
                own.changed(look, effects);
                own.settle_step(press, result, standing, effects, then)
            })
        })
    }

    /// How far the installed packages were read.
    pub(super) const fn ledger(&self) -> ReadingState {
        match self {
            Self { is_read: false, .. } => ReadingState::Loading,
            Self { view: ExtensionsView { is_unreadable: true, .. }, .. } => ReadingState::Failed,
            _ => ReadingState::Known,
        }
    }

    /// Asks the window of `press` first, or fetches a package and installs it: `begin` says which.
    fn install_job(
        &self,
        press: Press,
        installing: Installing,
        begin: impl FnOnce(&mut ExtensionsHost) -> Result<InstallStep, CustomizationError> + Send + 'static,
    ) -> Job<Self> {
        self.step(
            press,
            move |host, _| begin(host),
            move |own, step, effects| match step {
                InstallStep::Fetch(fetch) => {
                    effects.go_on(own.fetch_job(press, installing, fetch));
                    Step::GoesOn
                }
                InstallStep::OnItsWay(install) => {
                    own.joined.join((press, installing), press.account, install);
                    // It may have ended since.
                    effects.settle(ExtensionsEffect::AnswerJoined);
                    Step::GoesOn
                }
                InstallStep::IsThere => own.installed(press, installing),
                InstallStep::AwaitsConsent => Step::Ends(None),
            },
        )
    }

    /// Fetches the files of a package on the lane that may wait for them, and [goes on](Self::have_files) with the install.
    fn fetch_job(&mut self, press: Press, installing: Installing, fetch: Box<PackageFetch>) -> Job<Self> {
        self.fetching += 1;
        let fetch = press.job(LaneName::ExtensionIo, move || {
            let result = fetch.run();
            Box::new(move |own, standing, effects| {
                own.fetching -= 1;
                own.settle_step(press, result, standing, effects, move |_, files, effects| {
                    Self::have_files(FilesFor { files, by: Some((press, installing)) }, effects);
                    Step::GoesOn
                })
            })
        });
        fetch.if_lost(move |own, _, _| {
            own.fetching -= 1;
            own.answer(press, None);
        })
    }

    /// Fetches the published catalog and offers what it lists once verified.
    fn refresh_catalog(&self, press: Press) -> Job<Self> {
        let ask = |host: &mut ExtensionsHost, _: &dyn ClockPort| host.catalog_fetch();
        self.step(press, ask, move |own, fetch, effects| {
            let (lane, clock) = (own.outside_lane(LaneName::Cloud), Arc::clone(&own.clock));
            effects.go_on(press.outside(
                lane,
                move || fetch.run(clock.as_ref(), || true),
                move |own, candidate, effects| {
                    let accept =
                        move |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.accept_catalog(&candidate, clock);
                    effects.go_on(own.step(press, accept, move |own, (), effects| {
                        own.catalog_asked(true);
                        effects.go_on(own.update_own_job());
                        if let Some((scope, page)) = own.both(press.window) {
                            page.presses.sources.catalog_answered(sources::here(&scope.view));
                        }
                        Step::Ends(None)
                    }));
                    Step::GoesOn
                },
            ));
            Step::GoesOn
        })
    }

    /// Reads what is published now without anybody having pressed for it: nobody waits for the answer or hears that there
    /// was none. What was taken back is known from then on, and a page that has no catalog to show says so itself.
    fn read_catalog(&self) -> Job<Self> {
        let ask = self.view_step(
            |host| host.catalog_fetch(),
            |own, fetch, effects| {
                let Ok(fetch) = fetch else {
                    own.catalog_read(false);
                    return None;
                };
                let (lane, clock) = (own.outside_lane(LaneName::Cloud), Arc::clone(&own.clock));
                let fetch = Job::on(lane, move || {
                    let found = fetch.run(clock.as_ref(), || true);
                    let settle: Settle<Self> = Box::new(move |own, _, effects| {
                        let Ok(found) = found else {
                            own.catalog_read(false);
                            return None;
                        };
                        let accept = move |host: &mut ExtensionsHost| host.accept_catalog(&found, clock.as_ref());
                        let accept = own.view_step(accept, |own, accepted, effects| {
                            own.catalog_read(accepted.is_ok());
                            if accepted.is_ok() {
                                effects.go_on(own.update_own_job());
                            }
                            None
                        });
                        effects.go_on(accept.if_lost(|own, _, _| own.catalog_read(false)));
                        None
                    });
                    settle
                });
                effects.go_on(fetch.within(&[]).if_lost(|own, _, _| own.catalog_read(false)));
                None
            },
        );
        ask.if_lost(|own, _, _| own.catalog_read(false))
    }

    /// Has the connector `part`, or all of the package, start and answer, and says what came of it.
    fn test_connection(
        &self,
        press: Press,
        key: PackageKey,
        part: Option<String>,
        project: Option<(WorkspaceId, CanonicalDirectory)>,
    ) -> Job<Self> {
        let ask = move |host: &mut ExtensionsHost, _: &dyn ClockPort| {
            host.connection_test(&key, part.as_deref(), press.window, project.as_ref())
        };
        self.step(press, ask, move |own, test, effects| {
            let (lane, host) = (own.outside_lane(LaneName::Cloud), Arc::clone(&own.host));
            effects.go_on(press.outside(
                lane,
                move || Ok(test.run(&host)),
                move |own, outcome, effects| {
                    let record = move |host: &mut ExtensionsHost, _: &dyn ClockPort| host.record_test(outcome);
                    effects.go_on(own.step(press, record, |_, verdict, _| {
                        Step::Ends(Some(customization_binding::verdict_notice(verdict)))
                    }));
                    Step::GoesOn
                },
            ));
            Step::GoesOn
        })
    }

    /// Saves what the window of `press` typed for the options of `item`, at once as any other change of the ledger. Where
    /// something of it is secret that is sealed on `aside` first, for which the key store of the system may ask the user:
    /// no other press waits for that. Nothing comes of it where the window saved something else of them meanwhile.
    fn save_options(
        &self,
        (press, aside): (Press, LaneName),
        item: ItemRef,
        dialog: Opened,
        typed: BTreeMap<String, Redacted<String>>,
    ) -> Job<Self> {
        let key = PackageKey { id: item.id.clone(), scope: item.scope.clone() };
        let entered = typed.clone();
        let begin = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
            let read = host.read_options(&key, &entered, clock.now_utc())?;
            if !read.is_plain() {
                return Ok(Given::ToSeal(read));
            }
            host.save_options(read.seal()?, clock.now_utc()).map(Given::Done)
        };
        let saved = move |own: &mut Own<'_, Self>| {
            if let Some(page) = own.window(press.window) {
                page.saved_options(&item, &typed, dialog);
            }
            Step::Ends(Some(Said::new(ToastLook::Success, Message::CommonSaved)))
        };
        self.step(press, begin, move |own, given, effects| {
            let read = match given {
                Given::Done(()) => return saved(own),
                Given::ToSeal(read) => read,
            };
            let seal = move || read.seal();
            effects.go_on(press.outside(aside, seal, move |own, sealed, effects| {
                if own.window(press.window).is_some_and(|page| page.presses.of(press.number).is_none()) {
                    return Step::Ends(None);
                }
                let save =
                    move |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.save_options(sealed, clock.now_utc());
                effects.go_on(own.step(press, save, move |own, (), _| saved(own)));
                Step::GoesOn
            }));
            Step::GoesOn
        })
    }

    /// Changes the abilities the engine brings itself.
    fn change_builtin(&self, press: Press, change: BuiltinChange, dialog: Opened, typed: String) -> Job<Self> {
        let said = match change {
            BuiltinChange::Defaults => Message::CustomizationBuiltinRestored,
            _ => Message::CustomizationBuiltinSaved,
        };
        let edit = customization_binding::builtin_edit(change);
        let save = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.edit_builtin(&edit, clock.now_utc());
        self.step(press, save, move |own, (), _| {
            if let Some(page) = own.window(press.window) {
                page.saved_builtin(&typed, dialog);
            }
            Step::Ends(Some(Said::new(ToastLook::Success, said)))
        })
    }

    /// Reads the file whose path `window` typed and asks there for consent to what it becomes.
    fn import_file(&self, press: Press, dialog: Opened, typed: String, folder: &str) -> Result<Job<Self>, HostError> {
        let path = Path::new(folder).join(typed.trim());
        if !path.is_absolute() {
            return Err(CustomizationError::ImportUnread(PreviewReadError::NotFound).into());
        }
        let read = move || {
            let (plugin, fields) = read_import(&path)?;
            Ok((imported(&plugin, InstallScope::Global)?, plugin, fields))
        };
        Ok(press.outside(
            self.outside_lane(LaneName::Folder),
            read,
            move |own, (installing, plugin, fields), effects| {
                let open = own.windows().into_iter().collect();
                effects.go_on(own.install_job(press, installing, move |host| {
                    host.request_import((press.window, press.account), &open, plugin, fields, LedgerScope::Global)
                }));
                if let Some(page) = own.window(press.window) {
                    page.imported(&typed, dialog);
                }
                Step::GoesOn
            },
        ))
    }

    /// Adds the connector `typed`, which became `package`, for all the projects of the user. Where it has keys they are
    /// sealed first as those of [`Self::save_options`] are.
    fn add_connector(
        &self,
        (press, aside): (Press, LaneName),
        dialog: Opened,
        typed: OwnConnector,
        package: OwnPackage,
    ) -> Job<Self> {
        let begin = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
            let keys = host.keys_of_own(&package, clock.now_utc())?;
            if !keys.is_empty() {
                return Ok(Given::ToSeal((package, keys)));
            }
            host.add_own(&package, keys.seal()?, clock.now_utc()).map(Given::Done)
        };
        let added = move |own: &mut Own<'_, Self>, is_on: bool| {
            let name = typed.name.trim().to_owned();
            if let Some(page) = own.window(press.window)
                && page.own_connector.added(&typed)
            {
                page.close(dialog);
            }
            Step::Ends(Some(if is_on {
                Said::done(Message::CustomizationAdded, name)
            } else {
                Said::new(ToastLook::Success, Message::CustomizationOwnOff)
            }))
        };
        self.step(press, begin, move |own, given, effects| {
            let (package, keys) = match given {
                Given::Done(is_on) => return added(own, is_on),
                Given::ToSeal(keyed) => keyed,
            };
            let seal = move || keys.seal();
            effects.go_on(press.outside(aside, seal, move |own, keys, effects| {
                let add = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
                    host.add_own(&package, keys, clock.now_utc())
                };
                effects.go_on(own.step(press, add, move |own, is_on, _| added(own, is_on)));
                Step::GoesOn
            }));
            Step::GoesOn
        })
    }

    /// Scans Claude Code and Codex locations off the UI thread and updates `window`'s import list.
    fn foreign_scan_job(
        &self,
        window: WindowId,
        scan: ForeignScanToken,
        project: Option<(ProjectId, CanonicalDirectory)>,
        preserve_selection: bool,
    ) -> Job<Self> {
        let (host, env) = (Arc::clone(&self.host), self.foreign_env.clone());
        let work = move || {
            let ((existing, removals), sources) = {
                let host = host.lock().unwrap_or_else(PoisonError::into_inner);
                (host.foreign_scan_state(project.as_ref().map(|(id, _)| id)), host.sources())
            };
            let scanned = env.scan(project.as_ref().map(|(_, dir)| dir), existing, &sources);
            Box::new(move |own: &mut Own<'_, Self>, standing: Standing, _: &mut Effects| {
                if let Some(page) = own.window(window) {
                    if standing.is_current() {
                        page.foreign.apply_scan(scan, project, scanned, removals, preserve_selection);
                    } else {
                        page.foreign.cancel_scan(scan);
                    }
                }
                None
            }) as Settle<Self>
        };
        Job::on(self.outside_lane(LaneName::Folder), work)
            .asked_in(window)
            .within(&[Scope::Account])
            .the_latest("customization.foreign.scan")
            .if_lost(move |own, _, _| {
                if let Some(page) = own.window(window) {
                    page.foreign.cancel_scan(scan);
                }
            })
    }

    /// Takes over one chosen foreign entry of the import `by` asked for, at once as any other change of the ledger. Where it
    /// has keys they are [sealed](Self::foreign_import_seal) first.
    fn foreign_import_step(
        &self,
        by: (Press, LaneName),
        dialog: Opened,
        item: ForeignBatchItem,
        runner: ForeignBatchRunner,
    ) -> Job<Self> {
        let (host, clock) = (Arc::clone(&self.host), Arc::clone(&self.clock));
        Self::foreign_job(by.0, LaneName::Host, move || {
            let sources = host.lock().unwrap_or_else(PoisonError::into_inner).sources();
            let item = item.read(&sources);
            let ready = ForeignEntry::of(&item, &host, by.0.account, clock.now_utc());
            if ready.as_ref().is_ok_and(|ready| !ready.is_plain()) {
                return Box::new(move |_, _, effects| {
                    effects.go_on(Self::foreign_import_seal(by, dialog, (item, ready), runner));
                    None
                });
            }
            let entry = (item, ready.and_then(ForeignEntry::seal));
            Self::commit_foreign(&host, clock.as_ref(), by, dialog, entry, runner)
        })
    }

    /// Seals the keys of a foreign entry that is `ready` apart from them on the lane beside, where no other press and no
    /// other package waits for them, as the key store of the system may ask the user. Then it is
    /// [committed](Self::commit_foreign).
    fn foreign_import_seal(
        by: (Press, LaneName),
        dialog: Opened,
        (item, ready): (ForeignBatchItem, Result<ForeignEntry<SecretSealPlan>, ForeignFailure>),
        runner: ForeignBatchRunner,
    ) -> Job<Self> {
        let (press, aside) = by;
        Self::foreign_job(press, aside, move || {
            let entry = (item, ready.and_then(ForeignEntry::seal));
            Box::new(move |own, _, effects| {
                let (host, clock) = (Arc::clone(&own.host), Arc::clone(&own.clock));
                effects.go_on(Self::foreign_job(press, LaneName::Host, move || {
                    Self::commit_foreign(&host, clock.as_ref(), by, dialog, entry, runner)
                }));
                None
            })
        })
    }

    /// A step of the import that is `press`. Where it is lost, the rest of what they chose is given up.
    fn foreign_job(press: Press, lane: LaneName, work: impl FnOnce() -> Settle<Self> + Send + 'static) -> Job<Self> {
        Job::on(lane, work).asked_in(press.window).within(&[Scope::Account]).if_lost(move |own, _, effects| {
            own.foreign_ends(press, effects);
            effects.look_again(ExtensionsEffect::LookAgain);
        })
    }

    /// Commits one chosen foreign entry per serial `Host` job, handing install decisions to
    /// `ExtensionsHost::install_from_outside` and advancing [`ForeignBatchRunner`].
    fn commit_foreign(
        host: &Mutex<ExtensionsHost>,
        clock: &dyn ClockPort,
        by: (Press, LaneName),
        dialog: Opened,
        (item, ready): (ForeignBatchItem, Result<ForeignEntry, ForeignFailure>),
        runner: ForeignBatchRunner,
    ) -> Settle<Self> {
        let commit = |host: &mut ExtensionsHost| {
            ready.and_then(|ready| host.install_from_outside(&item, ready, clock.now_utc()))
        };
        let (outcome, look) = act_and_look(host, commit);
        let (identity, press) = (item.identity, by.0);
        Box::new(move |own, standing, effects| {
            own.changed(look, effects);
            if !standing.is_current() {
                own.foreign_ends(press, effects);
                return None;
            }
            match runner.record_step(identity, outcome) {
                ForeignBatchProgress::Continue { next, runner } => {
                    effects.go_on(own.foreign_import_step(by, dialog, *next, runner));
                }
                ForeignBatchProgress::Finished(completion) => {
                    press.ended(effects);
                    let page = own.window(press.window)?;
                    let settled = page.foreign.finish_batch(completion);
                    if settled.close_dialog {
                        page.close(dialog);
                    }
                    page.told.tell(customization_binding::foreign_outcome_notice(settled.outcome));
                    if let Some(scan) = settled.rescan {
                        let project = page.foreign.project().cloned();
                        effects.go_on(own.foreign_scan_job(press.window, scan, project, true));
                    }
                }
            }
            None
        })
    }
}

impl Press {
    /// A step of this press. All of them are for the account that was signed in as it was made; the press is
    /// over when one is lost.
    fn job(
        self,
        lane: LaneName,
        work: impl FnOnce() -> Settle<ExtensionsScope> + Send + 'static,
    ) -> Job<ExtensionsScope> {
        let job = Job::on(lane, work).asked_in(self.window).within(&[Scope::Account]);
        job.if_lost(move |own, _, effects| {
            own.answer(self, None);
            self.ended(effects);
        })
    }

    /// It is over, whatever came of it. The messages that were sent after it wait for nothing of it any more.
    fn ended(self, effects: &mut Effects) {
        effects.settle(ConversationEffect::ChangeEnded(self.number));
        effects.look_again(ConversationEffect::PumpOutgoing);
    }

    /// A step of this press that waits for something outside this process, on `lane`. The extensions host is
    /// not held.
    fn outside<T: Send + 'static>(
        self,
        lane: LaneName,
        work: impl FnOnce() -> Result<T, CustomizationError> + Send + 'static,
        then: impl FnOnce(&mut Own<'_, ExtensionsScope>, T, &mut Effects) -> Step + Send + 'static,
    ) -> Job<ExtensionsScope> {
        self.job(lane, move || {
            let result = work();
            Box::new(move |own, standing, effects| own.settle_step(self, result, standing, effects, then))
        })
    }
}

impl Own<'_, ExtensionsScope> {
    /// `window` typed `text` as the path of a file to import.
    pub(super) fn type_import(&mut self, window: WindowId, text: String) {
        if let Some(page) = self.window(window) {
            page.type_import(text);
        }
    }

    /// `window` typed `text` into `field` of the form for a connector of the user's own.
    pub(super) fn type_own_connector(&mut self, window: WindowId, field: OwnConnectorField, text: String) {
        let Some(page) = self.window(window) else { return };
        let typed = page.own_connector.change();
        match field {
            OwnConnectorField::Name => typed.name = text,
            OwnConnectorField::Command => typed.command = text,
            OwnConnectorField::Address => typed.address = text,
            OwnConnectorField::Settings => typed.settings = text,
            OwnConnectorField::Secrets => typed.secrets = Redacted::new(text),
        }
    }

    /// `window` typed `text` to take the place of the words of an ability of the engine.
    pub(super) fn type_builtin(&mut self, window: WindowId, text: String) {
        if let Some(page) = self.window(window) {
            page.type_builtin(text);
        }
    }

    /// `window` typed `text` into the search of the tools of the package it shows.
    pub(super) fn type_tool_search(&mut self, window: WindowId, text: String) {
        if let Some(page) = self.window(window) {
            page.tools.query = text;
        }
    }

    /// Keeps `text` for the option at index `field` of the entry `window` shows, until it is saved. What was typed into a
    /// field that `is_secret` is for no option whose value is shown, nor the other way round.
    pub(super) fn type_option(&mut self, window: WindowId, (field, is_secret): (usize, bool), text: String) {
        let Some((scope, page)) = self.both(window) else { return };
        let row = scope.options_on(page).and_then(|rows| rows.get(field));
        if let Some(row) = row.filter(|row| row.sensitive == is_secret) {
            page.type_option(row.key.clone(), text);
        }
    }

    /// Shows the entry `selected` in `window`, on `channel` when one is named.
    pub(super) fn show_package(
        &mut self,
        window: WindowId,
        channel: Option<CustomizationChannel>,
        selected: Option<ItemRef>,
    ) {
        if let Some(page) = self.window(window) {
            page.go_to(channel, selected.map_or(Shown::List, Shown::Package));
        }
    }

    /// Shows the installed package `item` in `window`, on the page that is open if it lists it, or else on the
    /// one that lists them all.
    pub(super) fn open_package(&mut self, window: WindowId, item: ItemRef) {
        let lists_it = self.both(window).is_some_and(|(scope, page)| {
            let row = scope.view.package(&item.id, &item.scope);
            row.is_some_and(|row| customization_binding::lists(page.channel(), &row.package))
        });
        self.show_package(window, (!lists_it).then_some(CustomizationChannel::Packages), Some(item));
        self.redraw(window);
    }

    /// `window` presses for something that is answered later.
    fn press(&mut self, window: WindowId, account: AccountEpoch) -> Result<Press, HostError> {
        let (scope, _) = self.both(window).ok_or(HostError::UnknownWindow)?;
        scope.presses += 1;
        Ok(Press { window, account, number: scope.presses })
    }

    /// Says how `press` went.
    fn answer(&mut self, press: Press, said: Option<Said>) {
        if let Some(page) = self.window(press.window) {
            page.answer(press.number, said);
        }
    }

    /// The install of `press` is done. A window that shows what the catalog has of the package shows what is
    /// installed of it now.
    fn installed(&mut self, press: Press, Installing { item, said }: Installing) -> Step {
        if let Some(page) = self.window(press.window) {
            page.follow(page.once_installed(&item));
        }
        Step::Ends(Some(said))
    }

    /// The catalog was asked what it has now, and answered with something that holds or not.
    fn catalog_asked(&mut self, is_good: bool) {
        let at = self.clock.monotonic();
        self.asked().record(at, is_good);
    }

    /// [`Self::catalog_asked`] without anybody having pressed for it.
    fn catalog_read(&mut self, is_good: bool) {
        let at = self.clock.monotonic();
        self.asked().read(at, is_good);
    }

    /// Settles one step of `press`: `then` goes on with what it came to, or the window hears how the press
    /// ended. A press of an account that has gone ends there and says nothing.
    fn settle_step<T>(
        &mut self,
        press: Press,
        result: Result<T, CustomizationError>,
        standing: Standing,
        effects: &mut Effects,
        then: impl FnOnce(&mut Self, T, &mut Effects) -> Step,
    ) -> Option<HostError> {
        if !self.joined.is_empty() {
            effects.settle(ExtensionsEffect::AnswerJoined);
        }
        let (said, failure) = match result {
            _ if !standing.is_current() => (None, None),
            Ok(value) => match then(self, value, effects) {
                Step::GoesOn => return None,
                Step::Ends(said) => (said, None),
            },
            Err(error) => {
                let failed = self.window(press.window).and_then(|page| page.presses.catalog_failed(press.number));
                if failed.is_some() {
                    self.catalog_asked(false);
                }
                // What a check came to is said for all that it asked.
                (None, failed.unwrap_or(true).then(|| error.into()))
            }
        };
        self.answer(press, said);
        press.ended(effects);
        failure
    }

    /// The import that is `press` stops where it is: nothing comes of the rest.
    fn foreign_ends(&mut self, press: Press, effects: &mut Effects) {
        if let Some(page) = self.window(press.window) {
            page.foreign.abort_batch();
        }
        press.ended(effects);
    }
}

impl HostCore {
    pub(super) fn extensions_effect(&mut self, effect: ExtensionsEffect) -> Result<(), HostError> {
        match effect {
            ExtensionsEffect::LookAgain => {
                let look = self.extensions.lock().look();
                self.show_extensions(look);
            }
            ExtensionsEffect::OpenSecrets => {
                self.extensions.opens_due = true;
                self.flush_opens_due();
            }
            ExtensionsEffect::TellAgain(turned) => self.extensions.lock().tell_again(turned),
            ExtensionsEffect::LookOutside(window, queries) => self.look_outside(window, queries),
            ExtensionsEffect::ReadForChat(unread) => self.read_for_chat(*unread)?,
            ExtensionsEffect::SealFiles(package) => {
                let aside = self.kernel.lanes.source();
                self.go_on(ExtensionsScope::seal_job(aside, *package))?;
            }
            ExtensionsEffect::AnswerJoined => self.answer_joined(),
            ExtensionsEffect::ReadCalls => self.follow_calls(),
            ExtensionsEffect::FollowConfiguration(written) => {
                self.extensions.configuration_due = Some(written);
                self.flush_configuration_due();
            }
            ExtensionsEffect::AccountChanged { epoch, previous, current } => {
                for window in self.windows.ids() {
                    if let Some(page) = self.own::<ExtensionsScope>().window(window) {
                        page.told.clear();
                        page.sign_in.leave();
                        page.presses.sources.call_off_updates();
                    }
                }
                self.extensions.follow_account(epoch, previous, current);
                self.flush_account_due();
                if let Some(window) = self.windows.on_page(Surface::Customization).into_iter().next() {
                    self.tell_ended_notice(window);
                }
                self.answer_joined();
            }
        }
        Ok(())
    }

    /// Shows `look`, and has the key store asked for what of it is sealed.
    fn show_extensions(&mut self, look: ExtensionsLook) {
        self.extensions.opens_due |= look.is_sealed;
        self.extensions.show(look);
        self.flush_opens_due();
    }

    /// Has the key store of the system asked for what is sealed of the packages that are on. It may ask the user, so
    /// that is done on a lane nobody else waits for, once at a time. A full lane is asked again with the next turn.
    fn flush_opens_due(&mut self) {
        if !self.extensions.opens_due || self.extensions.is_opening {
            return;
        }
        let host = Arc::clone(&self.extensions.host);
        let open = Job::on(self.kernel.lanes.source(), move || {
            ExtensionsHost::open_secrets(&host);
            let look = host.lock().unwrap_or_else(PoisonError::into_inner).look();
            let settle: Settle<ExtensionsScope> = Box::new(move |own, _, effects| {
                own.is_opening = false;
                own.show(look);
                own.keys_answered(effects);
                if own.opens_due {
                    effects.look_again(ExtensionsEffect::OpenSecrets);
                }
                None
            });
            settle
        });
        let open = open.within(&[]).lost_untold().if_lost(|own, _, effects| {
            own.is_opening = false;
            own.await_keys.drain(..).for_each(|(press, _)| press.ended(effects));
        });
        if self.submit(open).is_ok() {
            (self.extensions.opens_due, self.extensions.is_opening) = (false, true);
        }
    }

    fn flush_account_due(&mut self) {
        if let Some((epoch, previous, current)) = self.extensions.account_due.clone() {
            let notify =
                self.extensions.view_job(move |host| host.account_changed(epoch, previous, current), |_, ()| None);
            if self.submit(notify).is_ok() {
                self.extensions.account_due = None;
            }
        }
    }

    /// Has the extensions host go by the configuration as it was read last. A full lane is asked again with the next
    /// turn.
    fn flush_configuration_due(&mut self) {
        let Some(written) = self.extensions.configuration_due.clone() else { return };
        let clock = Arc::clone(&self.extensions.clock);
        let follow = move |host: &mut ExtensionsHost| host.follow_configuration(written, clock.now_utc());
        let follow = self.extensions.view_job(follow, |own, are_others| {
            if are_others {
                own.connectors_changed();
            }
            None
        });
        if self.submit(follow).is_ok() {
            self.extensions.configuration_due = None;
        }
    }

    /// Has the extensions host go on with the name of a connector as soon as it can change hands.
    fn hand_on_free_name(&mut self) {
        if self.extensions.is_name_free.swap(false, Ordering::SeqCst) && !self.catch_up() {
            self.extensions.is_name_free.store(true, Ordering::SeqCst);
        }
    }

    /// Has the extensions host go on with what it could not do and nobody pressed for, behind everything that is
    /// queued. Returns whether nothing is left to ask it for: a busy ledger or a full lane is asked again at the next look.
    fn catch_up(&mut self) -> bool {
        if self.kernel.lanes.host.pending() > 0 {
            return false;
        }
        let Ok(is_behind) = self.extensions.host.try_lock().map(|host| host.is_behind()) else { return false };
        if !is_behind {
            return true;
        }
        let clock = Arc::clone(&self.extensions.clock);
        let go_on = move |host: &mut ExtensionsHost| host.catch_up(clock.now_utc());
        let go_on = self.extensions.view_job(go_on, |own, is_done| {
            if is_done {
                own.connectors_changed();
            }
            None
        });
        self.submit(go_on).is_ok()
    }

    fn tell_ended_notice(&mut self, window: WindowId) {
        if self.extensions.take_ended_notice()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            page.told.tell(Some(Said::new(ToastLook::Warning, Message::AccountChanged)));
            self.kernel.redraw();
        }
    }

    /// Tells the presses that wait for an install another one began how it ended, once it did.
    fn answer_joined(&mut self) {
        for ((press, installing), end) in self.extensions.joined.ended(self.account.epoch()) {
            let mut own = self.own::<ExtensionsScope>();
            let said = match end {
                InstallEnd::Installed => own.installed(press, installing),
                InstallEnd::Failed(_) | InstallEnd::Dropped => Step::Ends(None),
            };
            if let Step::Ends(said) = said {
                own.answer(press, said);
            }
            if let InstallEnd::Failed(error) = end {
                self.windows.tell(press.window, error.into());
            }
            self.kernel.redraw();
        }
    }

    /// Drops what windows were asked that are closed by now: nobody answers there.
    fn drop_unseen_consents(&mut self) {
        let asked = self.extensions.view.consents.keys();
        let closed: Vec<_> = asked.copied().filter(|window| !self.windows.contains_key(window)).collect();
        if !closed.is_empty() {
            let drop_them = move |host: &mut ExtensionsHost| closed.into_iter().for_each(|it| host.dismiss_consent(it));
            // A lane that is full is asked again at the next look.
            self.submit(self.extensions.view_job(drop_them, |_, ()| None)).ok();
        }
    }

    /// Opens the extensions ledger, recovers it and publishes the runtime snapshot, on the host lane.
    pub(super) fn open_stored_extensions(&mut self) -> Result<(), TaskSubmitError> {
        let (host, restore) = (Arc::clone(&self.extensions.host), Arc::clone(&self.extensions.restore));
        let open = Job::on(LaneName::Host, move || {
            restore.run(&host);
            let look = host.lock().unwrap_or_else(PoisonError::into_inner).look();
            let settle: Settle<ExtensionsScope> = Box::new(move |own, _, effects| {
                own.is_read = true;
                own.changed(look, effects);
                None
            });
            settle
        });
        self.queue(open.within(&[]).if_lost(|own, _, effects| {
            own.is_read = true;
            effects.look_again(ExtensionsEffect::LookAgain);
        }))
    }

    /// Shows the installed packages as they are behind every change that is queued, with what could not be read before,
    /// and goes on with what engines asked to install in chats.
    pub(super) fn reread_extensions(&mut self) -> Result<(), TaskSubmitError> {
        let clock = Arc::clone(&self.extensions.clock);
        let read = move |host: &mut ExtensionsHost| {
            host.read_again(clock.now_utc());
        };
        self.submit(self.extensions.chats_job(read))
    }

    /// The user comes to where they see what could not be read, which is read again.
    fn reread_unread(&mut self) {
        if self.extensions.view.key_store_unavailable || self.extensions.view.is_unsure {
            self.reread_extensions().ok();
        }
    }

    /// The data root was emptied: `view` is what is installed there now.
    pub(super) fn extensions_cleared(&mut self, look: ExtensionsLook) {
        self.show_extensions(look);
        if self.extensions.lock().has_preinstalled() {
            // It is as new now. A lane that does not take it leaves that to the next start.
            let clock = Arc::clone(&self.extensions.clock);
            let again = move |host: &mut ExtensionsHost| host.install_preinstalled(clock.now_utc());
            self.submit(self.extensions.view_job(again, |_, ()| None)).ok();
        }
    }

    /// Opens the ledger once more that could not be read, behind every change that is queued.
    pub(super) fn retry_extensions(&mut self) -> Result<(), HostError> {
        let scope = &self.extensions;
        let (host, source) = (Arc::clone(&scope.host), scope.source.clone());
        let (snapshot, clock) = (scope.runtime_snapshot.clone(), Arc::clone(&scope.clock));
        let generation = self.server.generation();
        let open = Job::on(LaneName::Host, move || {
            // One that was read by then stays open: what it has under way goes on.
            if host.lock().unwrap_or_else(PoisonError::into_inner).is_unreadable() {
                put_ledger(&host, source.open(), snapshot, generation, clock.as_ref());
            }
            let ((), look) = act_and_look(&host, |host| host.install_preinstalled(clock.now_utc()));
            let settle: Settle<ExtensionsScope> = Box::new(move |own, _, effects| {
                own.is_read = true;
                own.changed(look, effects);
                None
            });
            settle
        });
        self.queue(open.within(&[]).if_lost(|own, _, effects| {
            own.is_read = true;
            effects.look_again(ExtensionsEffect::LookAgain);
        }))?;
        self.own::<ExtensionsScope>().is_read = false;
        self.kernel.redraw();
        Ok(())
    }

    /// Asks what is published now: once after the start, whatever page is open, and as a window opens the page, unless
    /// that was asked a moment ago. The page shows what was published last until the answer is there. A start without
    /// a window ends with its task and asks nothing.
    fn keep_catalog(&mut self) {
        let window = self.windows.on_page(Surface::Customization).into_iter().next();
        if let Some(window) = window {
            self.tell_ended_notice(window);
        }
        let is_opened = self.extensions.asked().opens(window.is_some());
        if is_opened {
            self.observe_capability();
        }
        if !self.extensions.is_read {
            return;
        }
        if is_opened {
            self.reread_unread();
        }
        let is_drawn = self.kernel.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_some();
        let is_due = self.extensions.asked().is_due(is_opened, self.kernel.clock.monotonic());
        if !is_drawn || !is_due || self.extensions.is_checking_catalog(&self.windows) {
            return;
        }
        // A lane that is full is asked again with the next turn.
        let read = self.extensions.read_catalog();
        if self.submit(read).is_ok() {
            self.extensions.asked().begin();
            self.kernel.redraw();
        }
    }

    /// Takes back what the pages told long enough. Whether there was something.
    fn forget_told(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        let mut has_changed = false;
        for window in self.windows.ids() {
            if self.own::<ExtensionsScope>().window(window).is_some_and(|page| page.told.forget(now)) {
                self.windows.redraw(window);
                has_changed = true;
            }
        }
        has_changed
    }

    fn reclaim_idle_connectors(&mut self) -> bool {
        let look = match self.extensions.host.try_lock() {
            Ok(mut host) if host.reclaim_idle_connectors() => host.look(),
            Ok(_) | Err(_) => return false,
        };
        let changed = look.view != self.extensions.view;
        if changed {
            self.extensions.show(look);
            self.kernel.redraw();
        }
        changed
    }

    /// Another engine runs than the pages go by, or none does any more: what they say it confirmed is over. Or it told of
    /// a start since. Returns whether they show something else now.
    fn go_by_engine(&mut self) -> bool {
        // A busy ledger is asked again with the next turn.
        let Ok(mut host) = self.extensions.host.try_lock() else { return false };
        let look = host.is_past(&self.extensions.view).then(|| host.look());
        let goes_on = host.own_updates_go_on();
        drop(host);
        self.extensions.updates_due |= goes_on;
        if self.extensions.updates_due {
            // The host says so once: what the lane does not take is due at the next look.
            self.extensions.updates_due = self.submit(self.extensions.update_own_job()).is_err();
        }
        let Some(look) = look else { return false };
        let before = self.extensions.view.engine;
        self.extensions.show(look);
        if self.extensions.view.engine != before {
            self.connectors_changed();
        }
        true
    }

    /// The connectors the engine runs may not be as they were, nor the tools it has.
    pub(super) fn connectors_changed(&mut self) {
        self.extensions.connectors_changed();
        self.conversation.connectors_changed();
        self.tool_rules.connectors_changed(self.kernel.clock.monotonic());
    }

    /// Hears from the engine that runs how the connectors are, once something said that they changed, and again while
    /// one is still starting.
    fn ask_engine(&mut self) {
        let now = self.kernel.clock.monotonic();
        // What the engine has to do about them first comes first.
        if !self.extensions.rounds.asks(now) || self.kernel.lanes.engine.pending() > 0 {
            return;
        }
        let host = Arc::clone(&self.extensions.host);
        // A busy ledger or a full lane is asked again with the next turn.
        let Ok(held) = host.try_lock() else { return };
        let ask = held.ask_engine();
        drop(held);
        let Some(ask) = ask else {
            self.extensions.rounds.asked();
            return;
        };
        let hear = Job::on(LaneName::Engine, move || {
            let said = ask();
            let is_open = said.iter().any(ConnectorWord::is_open);
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            let look = host.engine_said(said).then(|| host.look());
            drop(host);
            let settle: Settle<ExtensionsScope> = Box::new(move |own, _, _| {
                if is_open {
                    own.rounds.is_open(now);
                }
                look.into_iter().for_each(|look| own.show(look));
                None
            });
            settle
        });
        if self.submit(hear).is_ok() {
            self.extensions.rounds.asked();
        }
    }

    /// Keeps up with the connectors as the host's loop turns: settles what their packages left behind,
    /// and reclaims idle ones once in a while, as their limit is minutes.
    pub(super) fn sweep_connectors(&mut self) -> bool {
        self.flush_account_due();
        self.flush_configuration_due();
        self.flush_opens_due();
        self.hand_on_free_name();
        let settled = self.go_by_engine() | self.settle_turned_connectors();
        self.show_open_folders();
        self.ask_about_projects();
        self.run_connectors_in_opened_folders();
        self.keep_catalog();
        self.ask_engine();
        self.go_on_updating();
        let settled = self.forget_told() | self.own::<ExtensionsScope>().follow_sign_ins() | settled;
        if !self.extensions.rounds.sweeps(self.kernel.clock.monotonic()) {
            return settled;
        }
        // An install that was lost on its way ends without a step that says so.
        self.answer_joined();
        self.drop_unseen_consents();
        self.catch_up();
        self.extensions.tell_left_connectors();
        self.tell_opened_files();
        self.reclaim_idle_connectors() | settled
    }

    /// Tells the engine that runs of the files the windows opened that an extension has a language service
    /// for, which starts with the first of them. The engine keeps it, restarts it a few times when it
    /// breaks, and ends it with its extension.
    fn tell_opened_files(&mut self) {
        let Some(engine) = self.server.engine().cloned() else { return };
        let projects = &self.workspace.snapshot().open;
        let shown = |window| {
            let pane = self.workspace.pane(window)?;
            let codepuppy_preview::PreviewStatus::Ready(ready) = &pane.status else { return None };
            let Some(PreviewResourceRef::WorkspaceFile { workspace_id, relative_path }) =
                pane.current().map(|shown| &shown.resource)
            else {
                return None;
            };
            let project = projects.iter().find(|open| &open.id == workspace_id)?.directory.clone();
            Some(ShownFile { window, project, path: relative_path.clone(), content: ready.content.as_ref()?.digest })
        };
        let shown: Vec<_> = self.windows.ids().into_iter().filter_map(shown).collect();
        let host = Arc::clone(&self.extensions.host);
        let Ok(mut host) = host.try_lock() else { return };
        let opened = host.opened(&shown);
        if !opened.is_empty() {
            let tell = move || {
                for ShownFile { project, path, .. } in opened {
                    let file = conversation_binding::file_attachment(&Path::new(project.as_str()).join(path)).url;
                    if let Ok(open) = PackageLanguageOpen::new(project.as_str(), file) {
                        engine.package_file_opened(open);
                    }
                }
                nothing::<ExtensionsScope>()
            };
            if self.submit(Job::on(LaneName::Engine, tell).draws_what_it_says()).is_err() {
                // The next look finds them again.
                return;
            }
        }
        host.saw(shown);
    }

    /// Has the connectors know which folders the windows show, once they show others.
    fn show_open_folders(&mut self) {
        let shown: BTreeSet<_> = self.open_folders().collect();
        // A busy ledger is asked again with the next turn.
        if shown != self.extensions.shown
            && let Ok(host) = self.extensions.host.try_lock()
        {
            self.extensions.leaves_open |= host.show(shown.clone());
            self.extensions.shown = shown;
        }
        if self.extensions.leaves_open {
            let host = Arc::clone(&self.extensions.host);
            let end = Job::on(LaneName::Host, move || {
                let end = host.lock().unwrap_or_else(PoisonError::into_inner).end_unreached();
                end();
                nothing::<ExtensionsScope>()
            })
            .draws_what_it_says();
            // A full lane is asked again with the next turn.
            self.extensions.leaves_open = self.submit(end.within(&[])).is_err();
        }
    }

    /// Has the connectors that are on run in the folders the engine has just opened: it knows none of them
    /// by itself (`plugin-local-mcp`).
    fn run_connectors_in_opened_folders(&mut self) {
        if self.server.folders_opened().is_empty() {
            return;
        }
        let host = Arc::clone(&self.extensions.host);
        let folders: Vec<_> = self.server.folders_opened().iter().cloned().collect();
        let run = Job::on(LaneName::Engine, move || {
            ExtensionsHost::run_in(&host, &folders);
            nothing::<ExtensionsScope>()
        })
        .draws_what_it_says();
        // A full lane is asked again with the next turn.
        if self.submit(run).is_ok() {
            self.connectors_changed();
            self.server.connectors_follow();
        }
    }

    /// Settles what is under way in the connectors whose package the user switched off or removed, or
    /// whose code broke: a request of theirs that waits for the user is denied, and the engine ends the
    /// rest. It can grant nothing (`package-disable-pending-mcp-requests`).
    fn settle_turned_connectors(&mut self) -> bool {
        // While a change or a decision is on its way the cards are not what they will be.
        if self.extensions.view.turned.is_empty()
            || self.kernel.lanes.host.pending() + self.kernel.lanes.decision.pending() > 0
        {
            return false;
        }
        let host = Arc::clone(&self.extensions.host);
        let Ok(held) = host.try_lock() else { return true };
        let asked = self.approvals.view().pending.iter().filter(|asked| asked.facts.origin == ToolOrigin::Mcp);
        let waiting = asked.map(|asked| {
            let folder = asked.facts.workspace_directory.as_ref();
            let folder = folder.or(asked.origin.as_ref().map(|origin| &origin.directory));
            (
                asked.presented(),
                WaitingCall { chat: &asked.session, connector: asked.facts.namespace.as_deref(), folder },
            )
        });
        let denied = denied(&self.extensions.view.turned, waiting, |turn, folder| held.waits_in(turn, folder));
        drop(held);
        for request in denied {
            if self.submit_decision(None, request, ApprovalChoice::Deny).is_err() {
                // The lane takes the rest later.
                return true;
            }
        }
        let Ok(mut held) = host.try_lock() else { return true };
        let turned = held.turned().to_vec();
        let is_told = turned.is_empty() || {
            let (host, told) = (Arc::clone(&self.extensions.host), turned.clone());
            let tell = Job::on(LaneName::Engine, move || {
                ExtensionsHost::tell_turned(&host, &told);
                nothing::<ExtensionsScope>()
            })
            .draws_what_it_says();
            self.submit(tell.if_lost(move |_, _, effects| effects.look_again(ExtensionsEffect::TellAgain(turned))))
                .is_ok()
        };
        if is_told {
            held.told_turned();
            self.extensions.view.turned.clear();
            drop(held);
            self.connectors_changed();
        }
        true
    }

    /// Runs an extensions change on the UI thread after the worker finished, and publishes it.
    pub(super) fn extensions_inline<T>(&mut self, act: impl FnOnce(&mut ExtensionsHost, &dyn ClockPort) -> T) -> T {
        self.finish_jobs();
        let (clock, writes) = (Arc::clone(&self.kernel.clock), Arc::clone(&self.kernel.writes));
        let _writing = writes.enter(|_| {});
        let result = act(&mut self.extensions.lock(), clock.as_ref());
        self.extensions.look_again();
        self.kernel.redraw();
        result
    }

    /// Looks once in a while whether the code of a package in the engine that runs is still being loaded long after
    /// that began: the chats of its folder wait for it. Such an engine makes room for one without that code. What the
    /// ledger did not take so far of how the code went is told again, and that such an engine is to go for as long as it
    /// runs: a lane that is full takes neither.
    pub(super) fn follow_plugin_code(&mut self) {
        let now = self.kernel.clock.monotonic();
        if !self.extensions.rounds.looks(now) {
            return;
        }
        let Some(engine) = self.server.engine().cloned() else { return };
        let (host, clock) = (Arc::clone(&self.extensions.host), Arc::clone(&self.kernel.clock));
        let found = {
            // Whoever holds it is done soon.
            let Ok(mut host) = host.try_lock() else { return };
            match self.extensions.power.take() {
                Some(PowerChange::WillSleep) => host.system_sleeps(),
                Some(PowerChange::Woke { .. }) => host.system_woke(clock.as_ref()),
                None => {}
            }
            host.look_at_code(engine.running_generation(), clock.as_ref())
        };
        self.extensions.rounds.looked(now);
        let Some(found) = found else { return };
        let record = move || -> Settle<ExtensionsScope> {
            let ((), look) = act_and_look(&host, |host| host.record(clock.now_utc()));
            // Only now: the next engine finds held back what is not to be loaded any more.
            for event in found {
                if let SupervisorEvent::GenerationFailed { generation, .. } = event {
                    engine.hangs(generation);
                }
            }
            Box::new(move |own, _, _| {
                own.show(look);
                None
            })
        };
        self.queue(Job::on(LaneName::Host, record).within(&[]).lost_untold().in_a_kept_place()).ok();
    }

    /// Queues a ledger change of `window`'s press on the background lane; a lane that cannot take
    /// it refuses the press by name. `removing` is the entry the change takes off the page, with what is told
    /// then. Where something is on by it whose keys are yet to be read, what is sent after it waits for those: an engine
    /// that starts goes without what the key store does not give in a moment.
    fn extensions_job(
        &mut self,
        window: WindowId,
        removing: Option<(ItemRef, Said)>,
        act: impl FnOnce(&mut ExtensionsHost, UtcTimestamp) -> Result<(), CustomizationError> + Send + 'static,
    ) -> Result<(), HostError> {
        let (press, now) = (self.press_in(window)?, self.kernel.clock.now_utc());
        let act = move |host: &mut ExtensionsHost| {
            let before = host.being_read();
            let result = act(host, now);
            (result, host.being_read().into_iter().filter(|key| !before.contains(key)).collect::<Vec<_>>())
        };
        let change = self.extensions.view_step(act, move |own, (result, reads), effects| {
            match reads.is_empty() {
                true => press.ended(effects),
                false => own.await_keys.push((press, reads)),
            }
            if let Some((removed, said)) = removing.filter(|_| result.is_ok())
                && let Some(page) = own.window(window)
            {
                page.follow(page.once_removed(&removed));
                page.told.tell(Some(said));
            }
            result.err().map(HostError::from)
        });
        self.submit(change.asked_in(window).if_lost(move |_, _, effects| {
            effects.look_again(ExtensionsEffect::LookAgain);
            press.ended(effects);
        }))?;
        self.conversation.change_begins(press.number);
        Ok(())
    }

    /// Makes `change` to `entry` of the user's own configuration, and everybody goes by what stands there then.
    fn change_written(&mut self, window: WindowId, entry: Written, change: WrittenChange) -> Result<(), HostError> {
        let Some(service) = self.settings.capabilities() else {
            return Err(CustomizationError::NotConnected("configuration").into());
        };
        let of = customization_binding::written_ref(&entry);
        let change = move || -> Settle<ExtensionsScope> {
            let changed = service.change_written(&of, change);
            let found = service.read_document();
            Box::new(move |own, _, effects| {
                effects.settle(SettingsEffect::CapabilityRead(found));
                if changed.is_ok()
                    && change == WrittenChange::Remove
                    && let Some(page) = own.window(window)
                {
                    page.follow(page.once_unwritten(&entry));
                    page.told.tell(Some(Said::done(Message::CustomizationRemoved, of.name)));
                }
                changed.err().map(HostError::from)
            })
        };
        let change = Job::on(LaneName::Host, change).asked_in(window).within(&[]);
        Ok(self.submit(change.if_lost(|_, _, effects| effects.look_again(SettingsEffect::ReadCapability)))?)
    }

    fn press_in(&mut self, window: WindowId) -> Result<Press, HostError> {
        let account = self.account.epoch();
        self.own::<ExtensionsScope>().press(window, account)
    }

    /// Runs `first`, the first step of `press`. Its window says that it waits for `awaited` until it is
    /// answered.
    fn begin_press(&mut self, press: Press, awaited: Awaited, first: Job<ExtensionsScope>) -> Result<(), HostError> {
        let window = press.window;
        self.submit(first)?;
        if awaited.is_before_what_is_sent() {
            self.conversation.change_begins(press.number);
        }
        if let Some(page) = self.own::<ExtensionsScope>().window(window) {
            page.presses.begin(press.number, awaited);
            page.told.clear();
        }
        self.windows.redraw(window);
        Ok(())
    }

    /// Begins the install or the update of the package `item` for `press`.
    fn install(&mut self, press: Press, item: ItemRef) -> Result<(), HostError> {
        let open = self.windows.ids().into_iter().collect();
        let scope = ledger_scope(item.scope.clone(), self.chat_project(press.window))?;
        let installing = self.extensions.installing(&item, self.kernel.locale);
        let by = (press.window, press.account);
        let begin = move |host: &mut ExtensionsHost| host.request_install(by, &open, &item.id, scope);
        self.begin_install(press, installing, begin)
    }

    fn begin_install(
        &mut self,
        press: Press,
        installing: Installing,
        begin: impl FnOnce(&mut ExtensionsHost) -> Result<InstallStep, CustomizationError> + Send + 'static,
    ) -> Result<(), HostError> {
        let awaited = Awaited::Package(installing.item.id.clone());
        let install = self.extensions.install_job(press, installing, begin);
        self.begin_press(press, awaited, install)
    }

    /// Starts an off-frame scan of Claude Code and Codex locations for `window`.
    fn start_foreign_scan(&mut self, window: WindowId, preserve_selection: bool) -> Result<(), HostError> {
        let project = self.chat_project(window).map(|(project, _, directory)| (project, directory));
        let Some(scan) = self.own::<ExtensionsScope>().window(window).and_then(|page| page.foreign.begin_scan()) else {
            return Ok(());
        };
        let job = self.extensions.foreign_scan_job(window, scan, project, preserve_selection);
        let result = self.submit(job).map_err(HostError::from);
        if result.is_err()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            page.foreign.cancel_scan(scan);
        }
        self.windows.redraw(window);
        result
    }

    /// Takes over all entries currently selected in `window`'s foreign import list.
    fn start_foreign_import(&mut self, window: WindowId) -> Result<(), HostError> {
        let press = self.press_in(window)?;
        let (dialog, batch) = {
            let mut own = self.own::<ExtensionsScope>();
            let Some(page) = own.window(window) else { return Err(HostError::UnknownWindow) };
            (page.opened(), page.foreign.take_batch())
        };
        let Some((first, runner)) = batch else { return Ok(()) };
        let job = self.extensions.foreign_import_step((press, self.kernel.lanes.source()), dialog, first, runner);
        let result = self.submit(job).map_err(HostError::from);
        if result.is_ok() {
            // Of all they chose, whatever is sent after it.
            self.conversation.change_begins(press.number);
        } else if let Some(page) = self.own::<ExtensionsScope>().window(window) {
            page.foreign.abort_batch();
        }
        self.windows.redraw(window);
        result
    }

    /// Has every window that is turned to the calls of a package's connectors read on in those of what it shows now.
    pub(super) fn follow_calls(&mut self) {
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let page = state.parts.extensions();
            if !page.calls.is_open() {
                continue;
            }
            let shown = page.selected().filter(|_| state.shows(Surface::Customization));
            let package = shown.and_then(|item| self.extensions.view.package(&item.id, &item.scope));
            let of = package.map(|row| CallsOf {
                account: self.fence().account_epoch,
                project: state.chat.as_ref().map(|chat| chat.directory.clone()),
                connectors: row.package.connectors(),
            });
            let turn = self.own::<ExtensionsScope>().window(window).and_then(|page| page.calls.turn(of));
            let Some(turn) = turn else { continue };
            let number = turn.number;
            let is_taken = self.submit(calls_job(window, self.server.engine().cloned(), turn)).is_ok();
            if !is_taken && let Some(page) = self.own::<ExtensionsScope>().window(window) {
                page.calls.lost(number);
            }
        }
    }

    /// The package with connectors whose page the window of `state` shows, where the tools of those are to be known:
    /// once the user turned to them, and at once while an engine runs that can tell them.
    pub(super) fn package_with_tools(&self, state: &WindowState) -> Option<ItemRef> {
        let item = state.parts.extensions().wants_tools(self.server.is_reachable())?;
        let row = self.extensions.view.package(&item.id, &item.scope).filter(|row| !row.connectors.is_empty());
        (state.shows(Surface::Customization) && row.is_some()).then(|| item.clone())
    }

    /// The page of `window` as it is now, whichever page it shows.
    pub(super) fn customization_page(&self, window: WindowId) -> Option<feature_customization::ViewProps> {
        Some(self.customization_props(window, self.windows.get(&window)?))
    }

    pub(super) fn customization_props(
        &self,
        window: WindowId,
        state: &WindowState,
    ) -> feature_customization::ViewProps {
        let facts = customization_binding::Known {
            view: &self.extensions.view,
            written: self.settings.written(),
            ledger: self.extensions.ledger(),
            catalog: self.extensions.catalog_reading(),
            project: self.chat_project(window).map(|(project, _, directory)| (project, directory)),
            asked: self.extensions.view.consents.get(&window),
            tools: self.package_tools(state),
            is_signed_in: self.account.signed_in().is_some(),
            is_checking: self.extensions.is_checking_catalog(&self.windows)
                || state.parts.extensions().sources().is_checking(),
            clock: (self.kernel.clock.now_utc(), self.shell.zone()),
            locale: self.kernel.locale,
        };
        let mut props = customization_binding::props(&facts, state.parts.extensions());
        props.cloud_tasks = self.cloud_task_views(window);
        props
    }
}

/// Takes `turn` of reading the calls `window` is turned to. Without an engine there is nobody to ask.
fn calls_job(
    window: WindowId,
    engine: Option<Arc<LazyEngine>>,
    turn: CallTurn<ConnectorCalls>,
) -> Job<ExtensionsScope> {
    let CallTurn { number, of, reader, newest, mut answers } = turn;
    let read = move || -> Settle<ExtensionsScope> {
        let mut reader = reader.unwrap_or_else(|| ConnectorCalls::new(of.project, of.connectors));
        let read = |engine: &EngineConnectionHandle| reader.read(engine, newest, || answers.next().is_some()).is_ok();
        let demand = EngineDemand::user("customization.calls");
        let is_answered = engine.and_then(|engine| engine.on_connection(demand, read)).unwrap_or(false);
        Box::new(move |own, _, effects| {
            if let Some(page) = own.window(window) {
                page.calls.ended(number, reader, is_answered);
            }
            own.redraw(window);
            effects.look_again(ExtensionsEffect::ReadCalls);
            None
        })
    };
    let read = Job::on(LaneName::Engine, read).asked_in(window).within(&[Scope::Account, Scope::Window]);
    read.draws_what_it_says().lost_untold().if_lost(move |own, _, _| {
        if let Some(page) = own.window(window) {
            page.calls.lost(number);
        }
        own.redraw(window);
    })
}

/// Where a package of `scope` is installed from a window with the project `open`.
fn ledger_scope(
    scope: InstallScope,
    open: Option<(ProjectId, WorkspaceId, CanonicalDirectory)>,
) -> Result<LedgerScope, HostError> {
    let open = open.map(|(project, _, folder)| (project, folder));
    LedgerScope::open_at(scope, open).ok_or(HostError::NoWorkspace)
}

/// The install of a converted plugin in `scope`, which is called what its author calls it.
fn imported(plugin: &ConvertedPlugin, scope: InstallScope) -> Result<Installing, CustomizationError> {
    let id = plugin.package_id().map_err(CustomizationError::Import)?;
    let said = Said::done(Message::CustomizationAdded, plugin.display_name("", &id));
    Ok(Installing { item: ItemRef { id, scope }, said })
}

impl DesktopHost {
    /// A press on the Customization Center.
    pub fn customization_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let mut props = core.customization_props(window, state);
            let drawn = state.pressed(|drawn| drawn.page.as_ref()?.customization());
            if let Some(drawn) = drawn {
                // What was typed counts as it is now.
                let typed = props;
                props = feature_customization::ViewProps {
                    import_path: typed.import_path,
                    own_connector: typed.own_connector,
                    search: typed.search,
                    sources: typed.sources,
                    builtin_text: typed.builtin_text,
                    ..drawn.clone()
                };
            }
            feature_customization::intent_action(&props, intent)
        };
        match action {
            Some(action) if self.accepts(window, action.depends_on()) => self.customization_action(window, action),
            _ => Ok(()),
        }
    }

    /// Forwards a Customization Center action. A change is written to the extensions ledger on the
    /// background worker, so the press never waits for the disk; the page shows the committed rows
    /// until it lands, and its failure is named in the window.
    pub fn customization_action(&self, window: WindowId, action: CustomizationAction) -> Result<(), HostError> {
        let action = match action {
            CustomizationAction::Task(action) => return self.cloud_task_action(window, action),
            other => other,
        };
        let key = |item: ItemRef| PackageKey { id: item.id, scope: item.scope };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.kernel.redraw();
        let mut own = core.own::<ExtensionsScope>();
        let (scope, page) = own.both(window).ok_or(HostError::UnknownWindow)?;
        match action {
            CustomizationAction::SignIn => {
                drop(guard);
                return self.run_command(window, Command::AccountSignIn);
            }
            CustomizationAction::SelectChannel(channel) => {
                page.go_to(Some(channel), Shown::List);
                core.reread_unread();
            }
            CustomizationAction::Show(shown) => {
                page.leave().show(shown);
                core.reread_unread();
            }
            CustomizationAction::ShowTab(tab) => {
                page.turn_to(tab);
                core.follow_tool_rules();
                core.follow_calls();
            }
            CustomizationAction::Tools { of, press } => {
                // It was drawn of another package.
                if page.selected() != Some(&of) {
                    return Ok(());
                }
                match press {
                    ToolsPress::ClearSearch => page.tools.query.clear(),
                    ToolsPress::Only(only) => page.tools.only = only,
                    press => {
                        let action = package_tools::action(press);
                        return action.map_or(Ok(()), |action| core.tools_action(window, action, None));
                    }
                }
            }
            CustomizationAction::Calls(press) => {
                match press {
                    CallsPress::More => page.calls.more(),
                    CallsPress::Again => page.calls.again(),
                }
                core.follow_calls();
            }
            CustomizationAction::ClearSearch => page.presses.sources.stop_search(),
            CustomizationAction::Open(dialog) => {
                page.open(dialog);
                if dialog == PageDialog::Source {
                    page.presses.sources.open();
                } else if let PageDialog::Rewrite(at) = dialog {
                    let own = customization_binding::builtin(&core.extensions.view.builtin).into_iter().nth(at);
                    let text = own.and_then(|own| own.text).unwrap_or_default();
                    core.own::<ExtensionsScope>().type_builtin(window, text);
                } else if dialog == PageDialog::Import {
                    core.start_foreign_scan(window, false)?;
                } else if dialog == PageDialog::OwnConnector {
                    page.own_connector.open();
                }
            }
            CustomizationAction::ChooseConnectorKind { is_remote } => {
                page.own_connector.change().is_remote = is_remote;
            }
            CustomizationAction::AddConnector => {
                let dialog = page.opened();
                if let Some((typed, package)) = page.own_connector.ask(classify_base_url) {
                    let press = core.press_in(window)?;
                    let by = (press, core.kernel.lanes.source());
                    let add = core.extensions.add_connector(by, dialog, typed, package);
                    core.begin_press(press, Awaited::OwnConnector, add)?;
                }
            }
            CustomizationAction::RefreshForeign => {
                core.start_foreign_scan(window, true)?;
            }
            CustomizationAction::ToggleForeign(index) => {
                page.foreign.toggle(index);
            }
            CustomizationAction::AddForeign(index) => {
                if let Some(wanted) = page.foreign.wanted(index) {
                    core.ask_source(window, LedgerScope::Global, |desk| Some(desk.ask_for(wanted)))?;
                }
            }
            CustomizationAction::ImportForeign => {
                core.start_foreign_import(window)?;
            }
            CustomizationAction::ChangeBuiltin(change) => {
                let (dialog, typed) = (page.opened(), page.builtin_text().to_owned());
                let press = core.press_in(window)?;
                let change = core.extensions.change_builtin(press, change, dialog, typed);
                core.begin_press(press, Awaited::Other, change)?;
            }
            CustomizationAction::OpenOptions(item) => {
                if page.selected() != Some(&item) {
                    page.leave().show(Shown::Package(item));
                }
                page.open(PageDialog::Options);
                core.reread_unread();
            }
            CustomizationAction::CloseDialog => {
                page.close_dialog();
                page.presses.sources.close();
            }
            CustomizationAction::HelpStart(StartRef { folder, connector, attempt }) => {
                core.help_start(window, &StartId { folder, connector, attempt })?;
            }
            CustomizationAction::ChooseFolder => core.windows.ask_system(window, SystemAsk::ExtensionFolder),
            CustomizationAction::AddFromAddress => {
                core.ask_source(window, LedgerScope::Global, SourceDesk::ask_for_address)?;
            }
            CustomizationAction::AddFromMarket(at) => {
                core.ask_source(window, LedgerScope::Global, |desk| desk.take(at))?;
            }
            CustomizationAction::AddFound(id) => {
                core.ask_source(window, LedgerScope::Global, |desk| desk.take_hit(&id))?;
            }
            CustomizationAction::SearchAgain => {
                let missing = page.presses.sources.search_again();
                core.look_outside(window, missing);
            }
            CustomizationAction::Diagnose(source) => page.presses.sources.diagnose(source),
            CustomizationAction::CopyDiagnosis { source, text } => {
                page.presses.sources.copied(source);
                core.windows.ask_system(window, SystemAsk::Copy { text, is_chat: false });
            }
            CustomizationAction::RefreshCatalog => core.check(window, None)?,
            CustomizationAction::Check(item) => core.check(window, Some(key(item)))?,
            CustomizationAction::Update(item) => core.update(window, item)?,
            CustomizationAction::UpdateAll(items) => {
                page.presses.sources.update_all(items.into_iter().map(key), sources::here(&scope.view));
            }
            // What a command would find is asked about before anything else.
            CustomizationAction::AllowConsent(item) if page.presses.sources.agree(&key(item.clone())) => {
                core.update(window, item)?;
            }
            CustomizationAction::DismissConsent if page.presses.sources.decline() => {}
            CustomizationAction::ReadAgain => match core.extensions.ledger() {
                ReadingState::Failed => core.retry_extensions()?,
                // An open ledger stays open: what it has under way goes on.
                ReadingState::Known | ReadingState::Loading => core.reread_extensions()?,
            },
            CustomizationAction::SwitchOption { key, on } => {
                page.type_option(key, on.to_string());
            }
            CustomizationAction::SaveOptions(item) => {
                let shown = scope.options_on(page).unwrap_or_default();
                page.follow_options(shown);
                let (dialog, typed) = (page.opened(), page.option_drafts().clone());
                let press = core.press_in(window)?;
                let by = (press, core.kernel.lanes.source());
                let awaited = Awaited::Settings(key(item.clone()));
                let save = core.extensions.save_options(by, item, dialog, typed);
                core.begin_press(press, awaited, save)?;
            }
            CustomizationAction::ChooseImport => {
                core.windows.ask_system(window, crate::shell::SystemAsk::ChooseImport);
            }
            CustomizationAction::Import => {
                let (dialog, typed) = (page.opened(), page.import_input().to_owned());
                let folder = core
                    .windows
                    .get(&window)
                    .and_then(|s| s.chat.as_ref())
                    .map_or("", |c| c.directory.as_str())
                    .to_owned();
                let press = core.press_in(window)?;
                let read = core.extensions.import_file(press, dialog, typed, &folder)?;
                core.begin_press(press, Awaited::Other, read)?;
            }
            CustomizationAction::ToggleEnabled { item, enabled: true }
            | CustomizationAction::TogglePart { item, enabled: true, .. }
                if core.extensions.awaits_code_consent(&item) =>
            {
                core.ask_to_run(window, item.id)?;
            }
            CustomizationAction::ToggleEnabled { item, enabled } => {
                let key = key(item);
                core.extensions_job(window, None, move |host, now| host.set_enabled(&key, enabled, now))?;
            }
            CustomizationAction::TogglePart { item, part, enabled } => {
                let key = key(item);
                let switch = move |host: &mut ExtensionsHost, now| host.set_component_enabled(&key, part, enabled, now);
                core.extensions_job(window, None, switch)?;
            }
            CustomizationAction::Uninstall(item) => {
                let key = key(item.clone());
                let name = customization_binding::package_name(&core.extensions.view, &item.id, core.kernel.locale);
                let said = Said::done(Message::CustomizationRemoved, name);
                core.extensions_job(window, Some((item, said)), move |host, now| host.uninstall(&key, now))?;
            }
            CustomizationAction::ToggleWritten { entry, enabled: is_on } => {
                core.change_written(window, entry, WrittenChange::Switch { is_on })?;
            }
            CustomizationAction::RemoveWritten(entry) => {
                core.change_written(window, entry, WrittenChange::Remove)?;
            }
            CustomizationAction::OpenConfiguration => core.open_configuration(window)?,
            CustomizationAction::GrantProjectTrust(_) => {
                core.answer_project_question(window, ProjectAnswer::Load(true))?;
            }
            CustomizationAction::ResetQuarantine(item) => {
                let key = key(item);
                core.extensions_job(window, None, move |host, _| host.reset_quarantine(&key))?;
            }
            CustomizationAction::Install(item) => {
                let press = core.press_in(window)?;
                core.install(press, item)?;
            }
            CustomizationAction::AllowConsent(item) => {
                // What the window shows is what is agreed to, and nothing that took its place since.
                let installing = core.extensions.installing(&item, core.kernel.locale);
                let shown = core.extensions.view.consents.get(&window).filter(|asked| asked.key == key(item));
                let digest = shown.map(|asked| asked.definition.digest);
                let digest = digest.ok_or(CustomizationError::ConsentChanged)?;
                let press = core.press_in(window)?;
                let by = (window, press.account);
                core.begin_install(press, installing, move |host| host.allow_consent(by, &digest))?;
            }
            CustomizationAction::DismissConsent => {
                core.extensions_job(window, None, move |host, _| {
                    host.dismiss_consent(window);
                    Ok(())
                })?;
            }
            CustomizationAction::ConfirmInstall(request) => {
                let asked = core.extensions.view.requested.iter().find(|asked| asked.request == request);
                let asked = asked.ok_or(CustomizationError::RequestGone)?;
                let open = core.workspace.snapshot().open.into_iter().map(|open| (open.project, open.directory));
                let scope = LedgerScope::open_in(asked.directory.as_ref(), open).ok_or(HostError::NoWorkspace)?;
                let id = asked.definition.id.clone();
                let installing =
                    core.extensions.installing(&ItemRef { id, scope: scope.install_scope() }, core.kernel.locale);
                let press = core.press_in(window)?;
                let begin = move |host: &mut ExtensionsHost| host.confirm_request(&request, scope, press.account);
                core.begin_install(press, installing, begin)?;
            }
            CustomizationAction::DeclineInstall(request) => {
                core.extensions_job(window, None, move |host, _| {
                    host.decline_request(&request);
                    Ok(())
                })?;
            }
            CustomizationAction::AllowSkill(shown) => {
                let asked = core.extensions.asked_skill(&shown)?;
                core.extensions_job(window, None, move |host, now| host.allow_skill(&asked, now))?;
            }
            CustomizationAction::PutOffSkill(shown) => {
                let asked = core.extensions.asked_skill(&shown)?;
                core.extensions_job(window, None, move |host, _| {
                    host.put_off_skill(&asked);
                    Ok(())
                })?;
            }
            CustomizationAction::AuthorizeConnector(of) => {
                core.begin_sign_in(window, customization_binding::account_of(of), SignIn::default())?;
            }
            CustomizationAction::ChangeConnectorAccount(of) => {
                core.begin_sign_in(window, customization_binding::account_of(of), SignIn::anew())?;
            }
            CustomizationAction::SignOutConnector(of) => {
                let press = core.press_in(window)?;
                let out = core.extensions.sign_out_connector(press, customization_binding::account_of(of));
                core.begin_press(press, Awaited::Other, out)?;
            }
            CustomizationAction::TestConnection { item, part } => {
                let project = core.chat_project(window).map(|(_, workspace, directory)| (workspace, directory));
                let press = core.press_in(window)?;
                let test = core.extensions.test_connection(press, key(item), part, project);
                core.begin_press(press, Awaited::Other, test)?;
            }
            CustomizationAction::Task(_) => {}
        }
        Ok(())
    }

    /// Overrides where Claude Code and Codex setups and environment variables are read from
    /// (for isolated tests; production defaults to the system user home and login-shell env).
    pub fn set_foreign_source_env(&self, env: ForeignSourceEnv) {
        self.core.borrow_mut().extensions.foreign_env = env;
    }

    /// Connects the services the Customization Center reaches outside this process through. They
    /// take effect after the extensions of the data root were restored, and survive a data clear.
    /// Asks nothing of them.
    pub fn connect_customization(&self, services: CustomizationServices) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        // By the language of the start: a connector that runs is not told anew because another is picked.
        let mirrors = DownloadMirrors::of(language(core.kernel.locale));
        let services = CustomizationServices { mirrors, ..services };
        if let Some(launcher) = &services.launcher {
            let (is_free, waker) = (Arc::clone(&core.extensions.is_name_free), core.kernel.waker.clone());
            launcher.when_free(Box::new(move || {
                is_free.store(true, Ordering::SeqCst);
                waker.wake();
            }));
        }
        let runtime = services.launcher.clone().map(|launcher| {
            let (clock, ids) = (Arc::clone(&core.kernel.clock), Arc::clone(&core.kernel.ids));
            ConnectorRuntime::new(launcher, clock, ids, Arc::clone(&core.kernel.diagnostics))
        });
        if core.start.extensions_due() {
            // Nothing is restored yet and no job holds the host; what is restored takes them over.
            core.extensions.lock().connect(services, runtime);
            return Ok(());
        }
        let connect = |host: &mut ExtensionsHost| {
            host.connect(services, runtime);
            host.take_up_kept_catalog();
        };
        let connect = core.extensions.view_job(connect, |own, ()| {
            own.asked().reset();
            None
        });
        core.submit(connect)?;
        Ok(())
    }

    /// Asks `window` to agree to a plugin converted from another ecosystem, for all projects or for
    /// the one open there. It is installed once the user allows it on the page.
    pub fn import_plugin(
        &self,
        window: WindowId,
        plugin: ConvertedPlugin,
        scope: InstallScope,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        let open = core.windows.ids().into_iter().collect();
        let scope = ledger_scope(scope, core.chat_project(window))?;
        let installing = imported(&plugin, scope.install_scope())?;
        let press = core.press_in(window)?;
        let begin = move |host: &mut ExtensionsHost| {
            host.request_import((window, press.account), &open, plugin, Vec::new(), scope)
        };
        core.begin_install(press, installing, begin)
    }

    /// Reclaims connector instances nobody used for their idle limit; their authorization stays.
    /// Never waits, so the host's own loop may call it: a change of the extensions that is running
    /// now is looked at again the next time.
    pub fn reclaim_idle_connectors(&self) {
        self.core.borrow_mut().reclaim_idle_connectors();
    }

    /// Installs (or updates) one package in a single ledger transaction, after every change queued
    /// before it. Never from a press handler.
    pub fn install_package(&self, install: &codepuppy_storage::packages_db::PackageInstall) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        Ok(core.extensions_inline(|host, clock| host.install(install, clock.now_utc()))?)
    }

    /// The effective state of a package, as the Customization Center and the engine snapshot read it.
    pub fn package_state(
        &self,
        id: &PackageId,
        scope: &codepuppy_contracts::entities::InstallScope,
    ) -> Option<codepuppy_extensions::standing::PackageRuntimeState> {
        self.core.borrow().extensions.view.state_of(id, scope)
    }

    /// Whether an uninstalled preinstalled package left its tombstone. Reads the ledger, so never
    /// from a frame or a press handler.
    pub fn package_tombstoned(&self, id: &PackageId) -> Result<bool, HostError> {
        Ok(self.core.borrow_mut().extensions_inline(|host, _| host.is_tombstoned(id))?)
    }

    /// Backs the extensions ledger up while it stays open, after every change queued before it, and
    /// returns the copy; `None` says this data root has no ledger yet. A ledger that fails its
    /// integrity check is not copied. Reads and writes the disk, so never from a frame or a press
    /// handler.
    pub fn back_up_ledger(&self) -> Result<Option<PathBuf>, HostError> {
        Ok(self.core.borrow_mut().extensions_inline(|host, clock| host.back_up(clock.now_utc()))?)
    }

    /// What startup recovery of the extensions ledger found.
    pub fn ledger_recovery(&self) -> LedgerRecovery {
        self.core.borrow_mut().extensions_inline(|host, _| host.recovery())
    }

    /// Starts one host-code load attempt.
    pub fn begin_host_code(&self, attempt: codepuppy_extensions::supervisor::BeginAttempt) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().extensions_inline(|host, _| host.begin_host_code(attempt))?)
    }

    /// A host-code crash the engine adapter observed.
    pub fn report_host_code_crash(
        &self,
        report: &codepuppy_extensions::supervisor::CrashReport,
    ) -> Vec<codepuppy_extensions::supervisor::SupervisorEvent> {
        self.core.borrow_mut().extensions_inline(|host, clock| host.host_code_crashed(report, clock))
    }

    /// How many package manifests were read from the ledger so far. A send reads none.
    pub fn manifest_scans(&self) -> u64 {
        self.core.borrow().extensions.lock().manifest_scans()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    //! The Customization Center (AC-14) as a user presses it: a headless window over a real data
    //! root, its ledger and its runtime snapshot. What lies outside this computer is scripted: the
    //! web that publishes the signed catalog, the connector's server, the user's sign-in and the
    //! host that runs local connectors.
    //!
    //! Fixtures are published files: packages and their ZIPs of the preinstall seed, the sign-in
    //! connector of `package:supabase` (`codepuppy-desktop/tests/samples/catalog-v2/`) and the kernel's own
    //! conversion of `obra/superpowers` (`crates/codepuppy-extensions/testdata/`).

    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Condvar, OnceLock};
    use std::time::Duration;

    use codepuppy_contracts::entities::{
        CanonicalToolId, HostCodeAttemptId, MessageId, PartId, ProjectId, RiskClassification, ToolAuthority,
        ToolLocation, ToolOrigin,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
    use codepuppy_contracts::ports::ManualClock;
    use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
    use codepuppy_contracts::session::{InstallCall, InstallStage};
    use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
    use codepuppy_engine::configuration::HandOver;
    use codepuppy_engine::sidecar_wire::{
        EngineHeartbeat, HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeError, HostCodeOutcome,
        HostCodeRequestId, HostCodeSettleReply, HostCodeSettleRequest, HubDiagnosticsRequest, HubInstallReply,
        HubInstallRequest, HubRequestQuery, HubRequestReply, HubStatusReply, HubStatusRequest, HubViewReply,
        HubViewRequest, PackageAuthorizationRequest, PluginRefusal, ReloadOutcome, SkillConsentRequest,
        SourcesSearchRequest, UnmaskedSecret,
    };
    use codepuppy_engine::{EngineApproval, EngineLiveNotification, HostReply, SidecarInbound};
    use codepuppy_extensions::archive::read_package_archive;
    use codepuppy_extensions::builtin::{AGENTS, BuiltinEdit};
    use codepuppy_extensions::catalog_trust::{BUILTIN_CATALOG_KEY, TrustRoot};
    use codepuppy_extensions::connection::{
        AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectionRecordV1, ConnectionState,
        ConnectorAuthorizerPort, ConnectorOf, SignedIn,
    };
    use codepuppy_extensions::connector_accounts::PendingSignIn;
    use codepuppy_extensions::connector_failure::ConnectorFailure;
    use codepuppy_extensions::connector_verdict::{CONNECTOR_NEEDS_SIGN_IN, Verdict};
    use codepuppy_extensions::conversion::local::{LocalFile, convert};
    use codepuppy_extensions::conversion::verify_files;
    use codepuppy_extensions::definition::PackageDefinition;
    use codepuppy_extensions::encoding::{decode_base64, format_iso_utc};
    use codepuppy_extensions::key::counts_in;
    use codepuppy_extensions::project_extensions::{self, ProjectExtensions};
    use codepuppy_extensions::project_plugin::ProjectPlugin;
    use codepuppy_extensions::reach::ConnectorService;
    use codepuppy_extensions::sign_in::{
        AddressRefusal, SignInCourse, SignInFailure, SignInFault, SignInTo, SignInWish,
    };
    use codepuppy_extensions::standing::{ConnectorWait, PackageRuntimeState, Unagreed, Works};
    use codepuppy_extensions::start::{Start, StartState, Starts};
    use codepuppy_extensions::supervisor::{BeginAttempt, CrashReport, TripReason};
    use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
    use codepuppy_platform::credentials::{
        InMemoryMasterKeyStore, KeyStoreLabel, MasterKey, MasterKeyStore, PlatformCredentialSealer,
    };
    use codepuppy_platform::release_manifest::ManifestSignatureVerifier;
    use codepuppy_platform::{
        CatalogSignatureVerifier, HttpExchangePort, HttpRequest, HttpResponse, OsSecretSource, SecretSource,
        SystemClock, TransportFailure,
    };
    use codepuppy_session::OwnTools;
    use codepuppy_session::timeline::{EventSeq, LiveEvent, LiveOutcome, PartPayload, TimelineEvent};
    use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus};
    use codepuppy_settings::CapabilityConfigPorts;
    use codepuppy_storage::packages_db::{ConnectionRecord, TrustDecision};
    use codepuppy_storage::usage::StoragePlaces;
    use codepuppy_storage::{CredentialSealer, PackagesDb, PackagesDbError, SealError, TxOp, read_raw, write_durable};
    use codepuppy_ui::ChoiceLabel;
    use codepuppy_ui::components::{
        ApprovalTarget, Button, ConsentDialog, Dialog, DirectoryRow, InlineNotice, Menu, MenuEntry, SettingRow,
        StatusMark, Tabs, Text, TextArea, TextField, Toasts, menu_item_key, open_key,
    };
    use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use codepuppy_ui::list_item_key;
    use feature_customization::sign_in::SIGN_IN_ADDRESS;
    use feature_customization::{
        ADD_KEY, AccountOf, BUILTIN_SAVE_KEY, BUILTIN_TEXT_KEY, CALLS_AGAIN, CONSENT_KEY, CallsView,
        FOREIGN_IMPORT_KEY, FOREIGN_RESCAN_KEY, ForeignPhase, ForeignRowStatus, IMPORT_INPUT_KEY, IMPORT_KEY,
        OPTIONS_SAVE, OWN_CONNECTOR_ADD, OWN_CONNECTOR_KIND, Reading, TABS_KEY, ToolList, UNREAD_KEY, installed_key,
        option_input, option_switch, written_key,
    };
    use serde_json::{Value, json};

    use super::super::input::tests::{run_tool, system_ended};
    use super::*;
    use crate::application::extensions_host::{
        CatalogSource, ConnectorInstance, ConnectorLaunch, ConnectorLauncher, ListedConnectors,
    };
    use crate::bindings::problems::PROBLEMS_KEY;
    use crate::bindings::status::WINDOW_ERROR_KEY;
    use crate::composition::connectors::EngineConnectorLauncher;
    use crate::composition::managed_engine::tests::ReportingEngine;
    use crate::composition::{Composition, PlatformWriteHardening, StartOrder};
    use crate::runtime::{StartContext, StartFailure, StopReport};

    mod code;
    mod found;
    mod freed;
    mod giving_way;
    mod held_key_store;
    mod made;
    mod own_accounts;
    mod plugin_code;
    mod search;
    mod sources;
    mod starts;
    mod takeover;
    mod updates;

    const NOW: i64 = 1_765_000_000_000;
    const DAY: i64 = 86_400_000;
    const ORIGIN: &str = "https://codepuppy.cn";
    const SEED: &str = "codepuppy-desktop/tests/samples/catalog-v2";
    const GENERATION: EngineGeneration = EngineGeneration::new(1);
    const ACCOUNT: AccountEpoch = AccountEpoch::new(1);
    /// `idle_reaper.rs`: how long a connection may stay unused.
    const IDLE_MS: u32 = 300_000;
    const PATIENCE: Duration = Duration::from_secs(30);
    /// How long what a case waits for may take to come on a busy computer ([`until`]).
    pub(in crate::application) const COMES_WITHIN: Duration = Duration::from_secs(15);

    fn repo(path: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(path)
    }

    fn read(path: &Path) -> Vec<u8> {
        match read_raw(path).unwrap() {
            RawReadOutcome::Bytes(bytes) => bytes,
            RawReadOutcome::Missing => panic!("{} is missing", path.display()),
        }
    }

    fn json_file(path: &str) -> Value {
        serde_json::from_slice(&read(&repo(path))).unwrap()
    }

    // ── what is published ───────────────────────────────────────────────────────────────────────

    /// The base64 text of a 64-byte stand-in signature that depends on every byte of `message`.
    fn signature_of(message: &[u8]) -> String {
        let digest = Sha256Digest::hash_bytes(message).to_hex();
        format!("{digest}{}A==", &digest[..21])
    }

    struct Signatures;

    impl ManifestSignatureVerifier for Signatures {
        fn verify_ed25519(&self, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
            // Whoever signed a document says so in it.
            let signer = serde_json::from_slice::<Value>(message).unwrap()["keyId"].take();
            let is_signer = [BUILTIN_CATALOG_KEY, NEXT_CATALOG_KEY].into_iter().any(|own| {
                decode_base64(own).unwrap().ends_with(key) && signer.as_str().is_none_or(|id| id == key_id(own))
            });
            is_signer && decode_base64(&signature_of(message)).as_deref() == Some(signature)
        }
    }

    /// A key the published trust names beside the one the app knows.
    const NEXT_CATALOG_KEY: &str = "MCowBQYDK2VwAyEAAAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn key_id(key: &str) -> String {
        TrustRoot::from_spki_base64(key).unwrap().key_id.as_str().to_owned()
    }

    /// One published package: its definition and its ZIP.
    #[derive(Clone)]
    struct Offer {
        definition: Value,
        zip: Vec<u8>,
    }

    impl Offer {
        /// The seed's `package:video`, its connectors replaced by the published sign-in connector and,
        /// when `local`, kept beside it.
        fn connector(local: bool) -> Offer {
            let seed = json_file(&format!("{SEED}/preinstall-seed.json"));
            let packages = seed["packages"].as_array().unwrap();
            let video = packages.iter().find(|package| package["id"] == "package:video").unwrap();
            let bundle = json_file(&format!("{SEED}/snapshot.json"));
            let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
            let payload: Value = serde_json::from_str(payload).unwrap();
            let published = payload["packages"].as_array().unwrap();
            let supabase = published.iter().find(|package| package["id"] == "package:supabase").unwrap();
            let entries = supabase["manifest"]["entries"].as_array().unwrap();
            let mut remote = entries.iter().find(|entry| entry["kind"] == "mcp").unwrap().clone();
            remote["sourcePath"] = json!("README.md");
            let mut definition = video["manifest"].clone();
            let mut entries = vec![remote];
            entries.extend(definition["entries"].as_array().unwrap().iter().filter(|_| local).cloned());
            definition["entries"] = json!(entries);
            let zip = repo(&format!("{SEED}/{}", video["zipRelPath"].as_str().unwrap()));
            Offer { definition, zip: read(&zip) }
        }

        /// The next version of [`Self::connector`], with other files.
        fn next() -> Offer {
            let seed = json_file(&format!("{SEED}/preinstall-seed.json"));
            let packages = seed["packages"].as_array().unwrap();
            let other = packages.iter().find(|package| package["id"] == "package:dev-kit").unwrap();
            let mut definition = other["manifest"].clone();
            let first = Self::connector(false).definition;
            for own in ["id", "name", "source"] {
                definition[own] = first[own].clone();
            }
            let mut connector = first["entries"][0].clone();
            connector["sourcePath"] = json!("agents/code-reviewer.md");
            definition["entries"].as_array_mut().unwrap().insert(0, connector);
            let zip = repo(&format!("{SEED}/{}", other["zipRelPath"].as_str().unwrap()));
            Offer { definition, zip: read(&zip) }
        }

        /// The same from somebody else: a newer version of it waits for the user.
        fn of_others(mut self) -> Offer {
            self.definition["ownership"]["supportTier"] = json!("curated");
            self
        }

        /// A published package that runs code of its own, which the user has to agree to: the files of
        /// [`superpowers`], as they are in the ZIP.
        fn with_code() -> Offer {
            Self::of(sample("opencode"))
        }

        /// A published package whose command has the name of one the application brings.
        fn with_a_command_of_ours() -> Offer {
            let mut plugin = sample("claude:feature-dev");
            let mut entries = plugin.definition["entries"].as_array_mut().unwrap().iter_mut();
            entries.find(|entry| entry["kind"] == "command").unwrap()["sourceName"] = json!("review");
            Self::of(plugin)
        }

        fn of(ConvertedPlugin { definition, files }: ConvertedPlugin) -> Offer {
            let long = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
            let (mut zip, mut listed) = (Vec::new(), Vec::new());
            for (path, content) in &files {
                let sizes = [long(content.len()), long(content.len())].concat();
                let named = [&u16::try_from(path.len()).unwrap().to_le_bytes()[..], &[0; 2]].concat();
                let local = long(zip.len());
                zip.extend(
                    [b"PK\x03\x04\x14\0\0\0\0\0", &[0; 8][..], &sizes, &named, path.as_bytes(), content].concat(),
                );
                let mode = (0o100_644_u32 << 16).to_le_bytes();
                let head = [b"PK\x01\x02\x14\x03\x14\0\0\0\0\0", &[0; 8][..], &sizes, &named, &[0; 6]].concat();
                listed.extend([&head, &mode[..], &local, path.as_bytes()].concat());
            }
            let count = u16::try_from(files.len()).unwrap().to_le_bytes();
            let end = [b"PK\x05\x06\0\0\0\0", &count[..], &count, &long(listed.len()), &long(zip.len()), &[0; 2]];
            let zip = [&zip, &listed, &end.concat()].map(Vec::as_slice).concat();
            Offer { definition, zip }
        }

        fn key(&self) -> PackageKey {
            let id = PackageId::new(self.definition["id"].as_str().unwrap()).unwrap();
            PackageKey { id, scope: InstallScope::Global }
        }

        fn address(&self) -> String {
            let digest = Sha256Digest::hash_bytes(&self.zip).to_hex();
            format!("{ORIGIN}/catalog/v2/packages/{}/{digest}.zip", self.definition["name"].as_str().unwrap())
        }

        fn envelope(&self) -> Value {
            json!({
                "id": self.definition["id"],
                "minKernelRevision": self.definition["requires"]["kernelRevision"],
                "manifest": self.definition,
                "payloadUrl": self.address(),
                "payloadSha256": format!("sha256:{}", Sha256Digest::hash_bytes(&self.zip).to_hex()),
                "payloadBytes": self.zip.len(),
            })
        }
    }

    /// The web as this app sees it: published files by address, and one MCP server that answers only
    /// who signed in. Anything else is unreachable.
    #[derive(Default)]
    struct Web {
        files: Mutex<HashMap<String, Vec<u8>>>,
        /// The addresses that were asked, in order.
        asked: Mutex<Vec<String>>,
        /// The address that does not answer for as long as it is this one.
        stalled: Mutex<Option<String>>,
        /// What the next answer of an address is, and only that one.
        once: Mutex<HashMap<String, Vec<u8>>>,
        /// The catalogs, by sequence, that the trust document takes back.
        revoked: Mutex<Vec<u32>>,
        /// Whether [`NEXT_CATALOG_KEY`] signs what is published.
        signs_with_next: std::sync::atomic::AtomicBool,
    }

    impl Web {
        fn put(&self, url: &str, body: Vec<u8>) {
            self.files.lock().unwrap().insert(url.to_owned(), body);
        }

        /// Answers `url` with `body` once, and with what is published there from then on.
        fn put_once(&self, url: &str, body: Vec<u8>) {
            self.once.lock().unwrap().insert(url.to_owned(), body);
        }

        fn sign(&self, url: &str, body: Vec<u8>) {
            self.put(&format!("{url}.sig"), signature_of(&body).into_bytes());
            self.put(url, body);
        }

        /// Whether `url` was asked, and how often.
        fn times(&self, url: &str) -> usize {
            self.asked.lock().unwrap().iter().filter(|asked| *asked == url).count()
        }

        fn stall(&self, url: Option<String>) {
            *self.stalled.lock().unwrap() = url;
        }

        /// What the `sequence`-th catalog lists.
        fn payload(sequence: u32, offers: &[Offer]) -> Vec<u8> {
            let payload = json!({
                "schema": "codepuppy.plugin-catalog.v2",
                "version": format!("2025-12-06.{sequence}"),
                "generatedAt": format_iso_utc(UtcTimestamp::from_epoch_millis(NOW)),
                "kernelRevision": 9,
                "packages": offers.iter().map(Offer::envelope).collect::<Vec<_>>(),
            });
            payload.to_string().into_bytes()
        }

        /// Publishes the `sequence`-th catalog the way alpha-web does (`catalog-channels.ts`).
        fn publish(&self, sequence: u32, offers: &[Offer]) {
            let base = format!("{ORIGIN}/catalog/v2");
            let is_next = self.signs_with_next.load(Ordering::SeqCst);
            let key = key_id(if is_next { NEXT_CATALOG_KEY } else { BUILTIN_CATALOG_KEY });
            let iso = |millis| format_iso_utc(UtcTimestamp::from_epoch_millis(millis));
            let version = format!("2025-12-06.{sequence}");
            for offer in offers {
                self.put(&offer.address(), offer.zip.clone());
            }
            let payload = Self::payload(sequence, offers);
            let payload_url = format!("{base}/releases/{version}/catalog.json");
            let digest = |body: &[u8]| Sha256Digest::hash_bytes(body).to_hex();
            let document = |schema: &str, fields: Value| {
                let mut document = json!({
                    "schema": format!("codepuppy.catalog.{schema}.v1"),
                    "sequence": sequence,
                    "publishedAt": iso(NOW),
                    "expires": iso(NOW + 30 * DAY),
                    "keyId": key.as_str(),
                });
                document.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
                document.to_string().into_bytes()
            };
            let trusted = [BUILTIN_CATALOG_KEY, NEXT_CATALOG_KEY].map(|public| {
                json!({
                    "keyId": key_id(public),
                    "publicKey": public,
                    "status": "active",
                    "notBefore": iso(NOW - DAY),
                    "notAfter": iso(NOW + 300 * DAY),
                })
            });
            let revoked = self.revoked.lock().unwrap();
            let revoked = revoked.iter().map(|sequence| {
                let sha256 = digest(&Self::payload(*sequence, offers));
                json!({ "sha256": sha256, "reason": "published by mistake", "revokedAt": iso(NOW) })
            });
            let revoked: Vec<_> = revoked.collect();
            let trust = document("trust", json!({ "keys": trusted, "revokedTargets": revoked }));
            let advisories = document("advisories", json!({ "records": [] }));
            let target = json!({
                "catalogVersion": version,
                "sha256": digest(&payload),
                "bytes": payload.len(),
                "url": payload_url,
                "sigUrl": format!("{payload_url}.sig"),
            });
            let stable = document("channel-metadata", json!({ "channel": "stable", "target": target }));
            let pin = |body: &[u8]| json!({ "sequence": sequence, "sha256": digest(body) });
            let entries = json!({ "trust": pin(&trust), "advisories": pin(&advisories), "stable": pin(&stable) });
            let snapshot = document("snapshot", json!({ "entries": entries }));
            for (name, body) in
                [("trust", trust), ("advisories", advisories), ("stable", stable), ("snapshot", snapshot)]
            {
                self.sign(&format!("{base}/channels/{name}.json"), body);
            }
            self.sign(&payload_url, payload);
        }
    }

    impl HttpExchangePort for Web {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            let answer = |status, body| {
                let headers = vec![(String::from("content-type"), String::from("application/json"))];
                Ok(HttpResponse { status, headers, body })
            };
            let url = request.url().as_str();
            self.asked.lock().unwrap().push(url.to_owned());
            let asked = std::time::Instant::now();
            while self.stalled.lock().unwrap().as_deref() == Some(url) && asked.elapsed() < PATIENCE {
                std::thread::sleep(Duration::from_millis(2));
            }
            let once = self.once.lock().unwrap().remove(url);
            match once.as_ref().or(self.files.lock().unwrap().get(url)) {
                Some(body) => answer(200, body.clone()),
                None => Err(TransportFailure::Unreachable),
            }
        }
    }

    // ── what the user and this computer do ──────────────────────────────────────────────────────

    /// Where the browser of [`SignIns`] ends.
    const BROWSER_ENDED_AT: &str = "http://127.0.0.1:19876/callback?code=c&state=s";
    /// How long the engine takes to end what it began with a service: longer than the next press of the user.
    const ENDS_WITHIN: Duration = Duration::from_millis(40);

    /// A user who signs in with every service that asks.
    #[derive(Default)]
    struct SignIns {
        /// The page stays open until its turn is over, it is given up, or somebody hands in where the browser ended.
        stays: std::sync::atomic::AtomicBool,
        /// How the next ones end instead, in order.
        ends: Mutex<VecDeque<AuthorizationFailure>>,
        /// How the next ways out end instead, in order.
        outs: Mutex<VecDeque<Result<bool, AuthorizationFailure>>>,
        /// How the user is signed out next, for as long as that takes.
        goes_out: Mutex<Option<WayOut>>,
        /// Whoever signs in had another account there, and the service does not confirm that it took that back.
        is_unconfirmed: std::sync::atomic::AtomicBool,
        /// What was wanted of them, in order.
        heard: Mutex<Vec<&'static str>>,
        turn: std::sync::atomic::AtomicU64,
        asked: AtomicUsize,
        /// The connector and the address they were asked for last.
        last: Mutex<Option<(String, String)>>,
    }

    impl SignIns {
        fn hears(&self, what: &'static str) {
            self.heard.lock().unwrap().push(what);
        }

        fn heard(&self) -> Vec<&'static str> {
            self.heard.lock().unwrap().clone()
        }
    }

    impl ConnectorAuthorizerPort for SignIns {
        fn take_turn(&self) -> u64 {
            self.turn.fetch_add(1, Ordering::SeqCst) + 1
        }

        fn authorize_in_turn(
            &self,
            turn: u64,
            request: &AuthorizationRequest,
            course: &SignInCourse,
        ) -> Result<SignedIn, AuthorizationFailure> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            *self.last.lock().unwrap() = Some(match &request.of {
                ConnectorOf::Package { entry, login, .. } => (entry.clone(), login.server_url.clone()),
                ConnectorOf::Written { name, .. } => (name.clone(), String::from("as it is written")),
            });
            if course.now().is_anew() {
                self.hears("anew");
            }
            course.tell(|sign_in| sign_in.is_shown(true));
            let asked = std::time::Instant::now();
            while self.stays.load(Ordering::SeqCst) {
                if self.turn.load(Ordering::SeqCst) != turn {
                    std::thread::sleep(ENDS_WITHIN);
                    self.hears("over");
                    return Err(AuthorizationFailure::Cancelled);
                }
                if asked.elapsed() >= PATIENCE {
                    return Err(SignInFault::Expired.into());
                }
                match course.wait(Duration::from_millis(2)) {
                    Some(SignInWish::GiveUp) => {
                        self.hears("given up");
                        return Err(AuthorizationFailure::Cancelled);
                    }
                    Some(SignInWish::OpenAgain) => self.hears("opened again"),
                    Some(SignInWish::HandIn(address)) if address.expose_secret() == BROWSER_ENDED_AT => break,
                    Some(SignInWish::HandIn(_)) => course.tell(|sign_in| sign_in.refuses(AddressRefusal::OfAnother)),
                    None => {}
                }
            }
            if let Some(failure) = self.ends.lock().unwrap().pop_front() {
                return Err(failure);
            }
            let account = AuthorizedAccount {
                handler_id: String::from("mcp-oauth"),
                service_id: request.service_id().to_owned(),
                account_label: String::from("someone@example.com"),
                reuse_key: String::from("supabase:someone"),
                expires_at: None,
            };
            Ok(SignedIn { account, is_confirmed: !self.is_unconfirmed.load(Ordering::SeqCst) })
        }

        fn sign_out(
            &self,
            request: &AuthorizationRequest,
            is_still: &dyn Fn() -> bool,
        ) -> Result<bool, AuthorizationFailure> {
            let goes_out = self.goes_out.lock().unwrap().take();
            if let Some(goes_out) = goes_out {
                return goes_out(request, is_still);
            }
            std::thread::sleep(ENDS_WITHIN);
            self.hears("signed out");
            self.outs.lock().unwrap().pop_front().unwrap_or(Ok(true))
        }
    }

    /// The denials the engine was told, in order.
    #[derive(Default)]
    struct Replies(Mutex<Vec<String>>);

    impl ApprovalReplyPort for Replies {
        fn reply_once(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
            panic!("{} was allowed", request.as_str());
        }

        fn reply_reject(&self, request: &ApprovalRequestId, _: &EpochFence) -> ReplyResult {
            self.0.lock().unwrap().push(request.as_str().to_owned());
            Ok(())
        }
    }

    type ReplyResult = Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_permissions::DomainError>>;

    /// Runs local connectors that need a moment to start, and counts them.
    #[derive(Default)]
    struct Launcher {
        started: AtomicUsize,
        stopped: Arc<AtomicUsize>,
        /// What the start of a connector ends in, by its name; any other runs.
        ends: Mutex<BTreeMap<&'static str, &'static str>>,
        /// The connectors that went on or off, as it was told.
        turned: Mutex<Vec<(String, bool)>>,
        /// The connectors that were on when it was told last, each with the credentials it is given.
        on: Mutex<Vec<(String, Vec<String>)>>,
        /// The services that are reached without a question, as it was told last.
        serves: Mutex<Vec<String>>,
        /// What the engine that runs lists of a connector, by its name.
        lists: Mutex<BTreeMap<&'static str, Works>>,
        /// Those of the user's own it keeps a sign-in for.
        signed_in: Mutex<BTreeSet<&'static str>>,
        /// Asked who is signed in where, it does not answer.
        is_unsaid: std::sync::atomic::AtomicBool,
        /// Those it is told to end go on running.
        keeps: std::sync::atomic::AtomicBool,
        /// It can be told of none that turned, as while it opens its folders.
        is_deaf: AtomicBool,
        /// The folders where the user has a connector of their own under every name.
        own: Mutex<Vec<CanonicalDirectory>>,
        /// The engine that runs and has loaded the packages.
        engine: Mutex<Option<ReportingEngine>>,
        /// What it was asked to load them again with.
        loads: Mutex<Vec<Value>>,
        /// How often that was for other code of a package.
        code_changes: AtomicUsize,
        /// The configuration says something else than the engine has loaded, once.
        is_configured_anew: AtomicBool,
        /// The number of the engine that runs; none does before the first is needed.
        generation: AtomicU64,
        /// An engine is there that only starts or has not ended yet, and answers nobody.
        is_in_between: AtomicBool,
        /// What happens while the next connector starts or ends.
        meanwhile: Meanwhile,
        /// The credentials each start was given.
        given: Mutex<Vec<Vec<String>>>,
        /// The starts it tells of.
        starts: Mutex<Arc<Starts>>,
        /// The connectors it was asked to start once more, each with the folder, and how often it was.
        again: Mutex<Vec<(String, String)>>,
        attempts: AtomicUsize,
        /// It knows none of them by now.
        forgot: AtomicBool,
        /// Who has the names, where an engine takes its time for what it is told of one. Any is free otherwise.
        names: OnceLock<EngineConnectorLauncher>,
    }

    type WayOut =
        Box<dyn FnOnce(&AuthorizationRequest, &dyn Fn() -> bool) -> Result<bool, AuthorizationFailure> + Send>;
    type Meanwhile = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

    fn happens(meanwhile: &Meanwhile) {
        let what = meanwhile.lock().unwrap().take();
        what.into_iter().for_each(|happens| happens());
    }

    struct Instance(Arc<AtomicUsize>, Meanwhile);

    impl ConnectorInstance for Instance {
        fn stop(&self, _within_ms: u32) -> StopReport {
            happens(&self.1);
            self.0.fetch_add(1, Ordering::SeqCst);
            StopReport::Released
        }
    }

    impl Launcher {
        /// Has `happens` go on while the next connector starts or ends.
        fn meanwhile(&self, happens: impl FnOnce() + Send + 'static) {
            *self.meanwhile.lock().unwrap() = Some(Box::new(happens));
        }

        /// How many connectors have ended, once `count` have, or have not for long.
        fn ended(&self, count: usize) -> usize {
            let (ended, waited) = (|| self.stopped.load(Ordering::SeqCst), std::time::Instant::now());
            while ended() < count && waited.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // Another that is to end does so on a thread of its own as well.
            std::thread::sleep(Duration::from_millis(100));
            ended()
        }

        /// Another engine takes the place of the one that runs.
        fn is_replaced(&self) -> EngineGeneration {
            EngineGeneration::new(self.generation.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn told(&self, on: &[ConnectorLaunch]) {
            let name = |launch: &ConnectorLaunch| launch.entry().unwrap().host_name.clone().unwrap();
            *self.on.lock().unwrap() = on.iter().map(|launch| (name(launch), given(launch))).collect();
        }

        /// Tells how far the start `attempt` of `connector` in `folder` is by now.
        fn tells(&self, folder: &str, connector: &str, attempt: &str, state: StartState) -> StartId {
            let [folder, connector, attempt] = [folder, connector, attempt].map(String::from);
            let of = StartId { folder, connector, attempt };
            let mut starts = self.starts.lock().unwrap();
            let number = starts.news();
            assert!(Arc::make_mut(&mut starts).hear(Start::new(of.clone(), state), number), "it is news");
            of
        }
    }

    fn given(launch: &ConnectorLaunch) -> Vec<String> {
        launch.credentials.values().map(|value| value.expose_secret().clone()).collect()
    }

    impl ConnectorLauncher for Launcher {
        fn launch(
            &self,
            launch: &ConnectorLaunch,
            _: &StartContext,
        ) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
            self.given.lock().unwrap().push(given(launch));
            self.started.fetch_add(1, Ordering::SeqCst);
            // It takes an engine to ask one.
            self.generation.fetch_max(1, Ordering::SeqCst);
            happens(&self.meanwhile);
            // Long enough for whoever asks at the same time to find it starting.
            std::thread::sleep(Duration::from_millis(80));
            let name = launch.entry().unwrap().host_name.as_deref().unwrap();
            match self.ends.lock().unwrap().get(name) {
                Some(code) => Err(StartFailure::clean(code)),
                None => Ok(Arc::new(Instance(Arc::clone(&self.stopped), Arc::clone(&self.meanwhile)))),
            }
        }

        fn present(&self) -> Option<EngineGeneration> {
            Some(self.generation.load(Ordering::SeqCst)).filter(|now| *now > 0).map(EngineGeneration::new)
        }

        fn engines(&self) -> Vec<EngineGeneration> {
            let in_between = self.is_in_between.load(Ordering::SeqCst).then(|| EngineGeneration::new(0));
            self.present().into_iter().chain(in_between).collect()
        }

        fn listed(&self, on: &[ConnectorLaunch], written: &[String]) -> Option<ListedConnectors> {
            let lists = self.lists.lock().unwrap();
            let works = |name: &str| lists.get(name).copied().unwrap_or(Works::Unseen);
            let of_packages = on.iter().map(|launch| works(launch.entry().unwrap().host_name.as_deref().unwrap()));
            let signed_in = self.signed_in.lock().unwrap();
            let is_said = !self.is_unsaid.load(Ordering::SeqCst);
            let written = written.iter();
            let written = written.map(|name| (works(name), is_said.then(|| signed_in.contains(name.as_str()))));
            Some(ListedConnectors {
                by: self.present()?,
                of_packages: of_packages.collect(),
                written: written.collect(),
            })
        }

        fn follow(&self, turned: &[ConnectorTurn], on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
            if self.is_deaf.load(Ordering::SeqCst) {
                return turned.to_vec();
            }
            self.told(on);
            self.turned.lock().unwrap().extend(turned.iter().map(|turn| (turn.name.clone(), turn.is_on)));
            let left = turned.iter().filter(|turn| !turn.is_on && self.keeps.load(Ordering::SeqCst));
            left.cloned().collect()
        }

        fn load_packages(&self, builtin: serde_json::Map<String, Value>, is_new: bool) -> Option<u64> {
            let engine = self.engine.lock().unwrap();
            let engine = engine.as_ref()?;
            self.code_changes.fetch_add(usize::from(is_new), Ordering::SeqCst);
            self.loads.lock().unwrap().push(Value::Object(builtin));
            Some(engine.is_asked(is_new))
        }

        fn hand_over_configuration(
            &self,
            _: serde_json::Map<String, Value>,
            _: &BTreeMap<String, Sha256Digest>,
        ) -> HandOver {
            match self.present() {
                None => HandOver::NoneRuns,
                Some(_) if self.is_configured_anew.swap(false, Ordering::SeqCst) => HandOver::Changed,
                Some(_) => HandOver::Same,
            }
        }

        fn leave_to_the_user(&self, written: BTreeMap<String, Sha256Digest>) -> BTreeMap<String, Sha256Digest> {
            match self.names.get() {
                Some(names) => names.leave_to_the_user(written),
                None => written,
            }
        }

        fn when_free(&self, go_on: Box<dyn Fn() + Send + Sync>) {
            if let Some(names) = self.names.get() {
                names.when_free(go_on);
            }
        }

        fn runs(&self, turn: &ConnectorTurn, folder: &CanonicalDirectory) -> bool {
            counts_in(turn.project.as_ref(), folder) && !self.own.lock().unwrap().contains(folder)
        }

        fn serve(&self, on: Vec<ConnectorService>) {
            *self.serves.lock().unwrap() = on.into_iter().map(|service| service.url).collect();
        }

        fn opened(&self, _: &[CanonicalDirectory], on: &[ConnectorLaunch]) -> Vec<ConnectorTurn> {
            self.told(on);
            Vec::new()
        }

        fn prepare(&self, _: &CanonicalDirectory, on: &[ConnectorLaunch]) {
            happens(&self.meanwhile);
            self.told(on);
        }

        fn starts(&self) -> Arc<Starts> {
            self.present().map(|_| Arc::clone(&self.starts.lock().unwrap())).unwrap_or_default()
        }

        /// As the engine does it: another start takes the place of the one before.
        fn start_again(&self, connector: &str, folder: &CanonicalDirectory) -> bool {
            if self.forgot.load(Ordering::SeqCst) {
                return false;
            }
            self.again.lock().unwrap().push((connector.to_owned(), folder.as_str().to_owned()));
            let attempt = format!("again-{}", self.attempts.fetch_add(1, Ordering::SeqCst) + 1);
            self.tells(folder.as_str(), connector, &attempt, StartState::Connecting);
            true
        }
    }

    /// In-memory key store for tests that can simulate the OS key store becoming unavailable,
    /// count master-key reads, and observe lock state during reads.
    #[derive(Default)]
    struct ToggleKeyStore {
        inner: InMemoryMasterKeyStore,
        locked: AtomicBool,
        /// It has no key any more: what was sealed with one stays sealed.
        is_lost: AtomicBool,
        loads: AtomicUsize,
        on_load: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
        user: Mutex<AskedUser>,
        moved: Condvar,
    }

    /// The question the system has for the user before it gives a key.
    #[derive(Default)]
    struct AskedUser {
        is_next: bool,
        waits: bool,
    }

    impl ToggleKeyStore {
        /// Whoever asks next waits until the user [answers](Self::answer). The others do not.
        fn hold_next(&self) {
            self.user.lock().unwrap().is_next = true;
        }

        /// Whether the user is asked and has not answered.
        fn is_held(&self) -> bool {
            self.user.lock().unwrap().waits
        }

        fn until_held(&self) {
            let user = self.user.lock().unwrap();
            let (user, waited) = self.moved.wait_timeout_while(user, PATIENCE, |user| !user.waits).unwrap();
            drop(user);
            assert!(!waited.timed_out(), "nobody asks the key store");
        }

        fn answer(&self) {
            self.user.lock().unwrap().waits = false;
            self.moved.notify_all();
        }

        fn ask_user(&self) {
            let mut user = self.user.lock().unwrap();
            if std::mem::take(&mut user.is_next) {
                user.waits = true;
                self.moved.notify_all();
                drop(self.moved.wait_timeout_while(user, PATIENCE, |user| user.waits).unwrap());
            }
        }

        fn set_locked(&self, locked: bool) {
            self.locked.store(locked, Ordering::SeqCst);
        }

        fn reset_loads(&self) -> usize {
            self.loads.swap(0, Ordering::SeqCst)
        }

        fn set_on_load(&self, hook: Option<Box<dyn Fn() + Send + Sync>>) {
            *self.on_load.lock().unwrap() = hook;
        }
    }

    impl MasterKeyStore for ToggleKeyStore {
        fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            if let Some(hook) = self.on_load.lock().unwrap().as_ref() {
                hook();
            }
            self.ask_user();
            if self.locked.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            if self.is_lost.load(Ordering::SeqCst) { Ok(None) } else { self.inner.load_key(label) }
        }

        fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
            self.ask_user();
            if self.locked.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            self.inner.load_or_create_key(label, source)
        }
    }

    /// Walks every regular file below `dir` and asserts none contains `secret` in plaintext.
    fn assert_no_plaintext_below(dir: &Path, secret: &str) {
        let canonical = codepuppy_platform::directory_identity(dir).unwrap().canonical;
        let root = CanonicalDirectory::new(canonical.to_string_lossy()).unwrap();
        let mut expanded = BTreeSet::new();
        let mut limits = BTreeMap::from([(String::new(), usize::MAX)]);
        let rows = loop {
            let rows =
                codepuppy_platform::filesystem::list_tree_with_limits(&root, &expanded, &limits, usize::MAX).unwrap();
            let mut more = false;
            for row in &rows {
                if row.kind == codepuppy_workspace::TreeRowKind::Folder && expanded.insert(row.path.clone()) {
                    limits.insert(row.path.clone(), usize::MAX);
                    more = true;
                }
            }
            if !more {
                break rows;
            }
        };
        let mut checked = 0usize;
        for row in rows {
            if row.kind == codepuppy_workspace::TreeRowKind::File {
                checked += 1;
                let path = canonical.join(&row.path);
                let bytes = read(&path);
                assert!(
                    !bytes.windows(secret.len()).any(|window| window == secret.as_bytes()),
                    "plaintext secret {secret:?} leaked into {}",
                    path.display()
                );
            }
        }
        assert!(checked > 0, "expected stored files under {}", dir.display());
    }

    // ── one data root and its windows ───────────────────────────────────────────────────────────

    struct Desk {
        root: PathBuf,
        clock: Arc<ManualClock>,
        web: Arc<Web>,
        user: Arc<SignIns>,
        launcher: Arc<Launcher>,
        replies: Arc<Replies>,
        keys: Arc<ToggleKeyStore>,
        npm: Arc<code::Npm>,
    }

    impl Drop for Desk {
        /// Clears the data root through the app's own data clear.
        fn drop(&mut self) {
            let mut clear = DataClearCoordinator::default();
            let now = self.clock.monotonic();
            let Ok(generation) = clear.begin(ClearLevel::Data, now, 5_000) else { return };
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).ok();
            }
            if let Ok(authorization) = clear.authorize_wipe(generation) {
                self.compose().wiper.wipe(&authorization).ok();
            }
        }
    }

    impl Desk {
        fn new(name: &str) -> Desk {
            let started = SystemClock::new().now_utc().epoch_millis();
            Desk {
                root: std::env::temp_dir().join(format!("cp-hub-{started}-{name}")),
                clock: Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW))),
                web: Arc::default(),
                user: Arc::default(),
                launcher: Arc::default(),
                replies: Arc::default(),
                keys: Arc::default(),
                npm: Arc::default(),
            }
        }

        fn account_sealer(&self) -> Arc<dyn CredentialSealer> {
            let label = KeyStoreLabel::new("com.tide.codepuppy.test", "dev").unwrap();
            Arc::new(PlatformCredentialSealer::new(self.keys.clone(), label, Arc::new(OsSecretSource)))
        }

        fn package_sealer(&self) -> Arc<dyn CredentialSealer> {
            let label = KeyStoreLabel::new("com.tide.codepuppy.test", "dev.packages").unwrap();
            Arc::new(
                PlatformCredentialSealer::new(self.keys.clone(), label, Arc::new(OsSecretSource))
                    .with_purpose("package-secrets"),
            )
        }

        fn compose(&self) -> Composition {
            let root = DataRoot::new(self.root.clone()).unwrap();
            let layout = DataRootLayout { channel: BuildChannel::Dev, root };
            crate::compose_with_sealer(&layout, &EngineStorageRoots::IsolatedUnderDataRoot, self.account_sealer())
                .unwrap()
                .with_package_sealer(self.package_sealer())
        }

        /// The folder the window starts in is there: only one that was looked at can be trusted.
        fn has_a_folder(&self) {
            let file = Path::new("/tmp/cp-hub-project/readme.md");
            write_durable(file, b"", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        }

        /// A start of the app that nothing outside this process is connected to.
        fn start_alone(&self) -> Runtime<WindowShell> {
            self.start_alone_in(
                Path::new("/tmp/cp-hub-project"),
                ForeignSourceEnv::isolated(self.root.join("home"), BTreeMap::new()),
            )
        }

        fn start_alone_in(&self, project: &Path, foreign_env: ForeignSourceEnv) -> Runtime<WindowShell> {
            self.start_alone_with_engine(project, foreign_env, None)
        }

        fn start_alone_with_engine(
            &self,
            project: &Path,
            foreign_env: ForeignSourceEnv,
            activator: Option<Arc<dyn crate::composition::engine::EngineActivatorPort>>,
        ) -> Runtime<WindowShell> {
            let mut environment = HostEnvironment::system(|_| None);
            environment.clock = Arc::<ManualClock>::clone(&self.clock);
            environment.engine_generation = GENERATION;
            environment.approvals = Some(Arc::<Replies>::clone(&self.replies));
            let composed = self.compose();
            environment.system.storage =
                Some(StoragePlaces::new(composed.layout.clone(), composed.engine_storage.clone()));
            if let Some(activator) = activator {
                let site = crate::composition::engine::EngineSite {
                    channel: BuildChannel::Dev,
                    data_root: crate::runtime::resource_registry::DataRootKey::of_path(composed.layout.root()),
                    account_epoch: ACCOUNT,
                    generation: GENERATION,
                };
                let lazy = Arc::new(crate::composition::engine::LazyEngine::new(
                    activator,
                    site,
                    Arc::clone(&environment.clock),
                    Arc::clone(&environment.ids),
                    Arc::clone(&environment.diagnostics),
                ));
                environment.approvals = Some(lazy.clone());
                environment.engine = Some(lazy);
            }
            let config = crate::bootstrap::launch_config(Some(project)).unwrap();
            let host = composed.desktop_host(config, environment);
            host.set_foreign_source_env(foreign_env);
            let window = host.open_window(Surface::Customization);
            let mut rt = window.headless((960.0, 4000.0), Env::new(false, 2.0));
            rt.frame(0.0);
            rt
        }

        fn start(&self) -> Runtime<WindowShell> {
            self.start_with_foreign(
                Path::new("/tmp/cp-hub-project"),
                ForeignSourceEnv::isolated(self.root.join("home"), BTreeMap::new()),
            )
        }

        fn start_with_foreign(&self, project: &Path, foreign_env: ForeignSourceEnv) -> Runtime<WindowShell> {
            self.start_with_foreign_and_engine(project, foreign_env, None)
        }

        fn start_with_foreign_and_engine(
            &self,
            project: &Path,
            foreign_env: ForeignSourceEnv,
            activator: Option<Arc<dyn crate::composition::engine::EngineActivatorPort>>,
        ) -> Runtime<WindowShell> {
            let mut rt = self.start_alone_with_engine(project, foreign_env, activator);
            rt.state.host().connect_customization(self.services()).unwrap();
            settle(&mut rt);
            rt
        }

        fn services(&self) -> CustomizationServices {
            let verifier = Arc::new(CatalogSignatureVerifier::new(Arc::new(Signatures)));
            CustomizationServices {
                http: Arc::<Web>::clone(&self.web),
                catalog: CatalogSource::published(ORIGIN, verifier),
                authorizer: Some(Arc::<SignIns>::clone(&self.user)),
                launcher: Some(Arc::<Launcher>::clone(&self.launcher)),
                code_tools: Some(Arc::<code::Npm>::clone(&self.npm)),
                ..CustomizationServices::default()
            }
        }

        /// A start that opens its ledger only after the first frame, before anything of that.
        fn staged(&self) -> DesktopHost {
            let mut environment = HostEnvironment::system(|_| None);
            environment.clock = Arc::<ManualClock>::clone(&self.clock);
            environment.engine_generation = GENERATION;
            environment.start = StartOrder::AfterFirstFrame;
            let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-hub-project"))).unwrap();
            self.compose().desktop_host(config, environment)
        }

        /// A start as the application makes it: it is connected before it draws, and opens its ledger after that.
        fn start_staged(&self) -> Runtime<WindowShell> {
            let host = self.staged();
            host.connect_customization(self.services()).unwrap();
            goes_on(&host)
        }

        /// An engine runs from now on that has loaded what `rt` has installed.
        fn runs_engine(&self, rt: &Runtime<WindowShell>) {
            let mut engine = self.launcher.engine.lock().unwrap();
            // One that ran before is gone first: they have the same folder.
            *engine = None;
            *engine = Some(ReportingEngine::new(&self.root.with_extension("engine"), host(rt).sidecar_answers()));
            drop(engine);
            self.launcher.is_replaced();
        }

        /// The engine of `generation` says that it goes by the list of the packages as it is published now.
        fn reads_the_list(&self, rt: &Runtime<WindowShell>, generation: EngineGeneration) {
            let answers = host(rt).sidecar_answers();
            let revision = self.published()["revision"].as_u64();
            let beat = EngineHeartbeat { monotonic_ms: 1, active_turns: 0, refusals: Vec::new(), revision };
            assert!(answers.engine_says(&answers.admit().unwrap(), generation, &beat));
        }

        /// Its extension reports how it took up `change`, which `then` is seen to follow from.
        fn reports(
            &self,
            rt: &mut Runtime<WindowShell>,
            (change, outcome): (u64, ReloadOutcome),
            then: impl Fn(&Runtime<WindowShell>) -> bool,
        ) {
            self.launcher.engine.lock().unwrap().as_ref().unwrap().reports(change, outcome);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !then(rt) {
                assert!(std::time::Instant::now() < deadline, "{change} {outcome:?}");
                settle(rt);
            }
        }

        fn installed_count(&self) -> usize {
            PackagesDb::open_existing_with_sealer(
                &self.compose().layout,
                Arc::new(PlatformWriteHardening),
                self.package_sealer(),
            )
            .unwrap()
            .map_or(0, |db| db.installed_packages().unwrap().len())
        }

        /// The ledger opened beside the app, as another reader or a process that dies would.
        fn ledger(&self) -> PackagesDb {
            PackagesDb::open_existing_with_sealer(
                &self.compose().layout,
                Arc::new(PlatformWriteHardening),
                self.package_sealer(),
            )
            .unwrap()
            .unwrap()
        }

        fn connections(&self) -> Vec<ConnectionRecord> {
            self.ledger().connections().unwrap()
        }

        /// `ExtensionRuntimeSnapshotV1` as the engine reads it.
        fn published(&self) -> Value {
            serde_json::from_slice(&read(self.compose().runtime_snapshot.path())).unwrap()
        }

        fn published_package(&self, key: &PackageKey) -> Option<Value> {
            let snapshot = self.published();
            let packages = snapshot["packages"].as_array().unwrap();
            packages.iter().find(|package| package["packageId"] == key.id.as_str()).cloned()
        }

        /// Where the files of `definition` are kept once it is installed.
        fn tree(&self, definition: &Value) -> PathBuf {
            let content = PackageDefinition::read(definition).unwrap().content;
            self.compose().layout.path(LayoutKey::Packages).join(content.digest().to_hex())
        }
    }

    /// The first frame of a [staged start](Desk::staged), and all that comes after it.
    fn goes_on(host: &DesktopHost) -> Runtime<WindowShell> {
        let mut rt = draws(host, Surface::Customization);
        settle(&mut rt);
        rt
    }

    /// The first frame of a [staged start](Desk::staged), which shows `page`.
    fn draws(host: &DesktopHost, page: Surface) -> Runtime<WindowShell> {
        let mut rt = host.open_window(page).headless((960.0, 4000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        rt
    }

    fn settle(rt: &mut Runtime<WindowShell>) {
        rt.state.flush_background();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    /// Presses `key` where it is drawn, and lets what it started finish.
    fn press(rt: &mut Runtime<WindowShell>, key: &str) {
        press_only(rt, key);
        settle(rt);
    }

    fn press_only(rt: &mut Runtime<WindowShell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    fn host(rt: &Runtime<WindowShell>) -> DesktopHost {
        rt.state.host().clone()
    }

    fn page(rt: &Runtime<WindowShell>) -> Node {
        host(rt).page(rt.state.window()).unwrap()
    }

    /// `words` as they are kept: the key of a message, or the text itself.
    fn told(words: &ChoiceLabel) -> String {
        match words {
            ChoiceLabel::Message(message) => (*message).to_owned(),
            ChoiceLabel::Text(text) => text.clone(),
        }
    }

    /// The word beside the name of the package that is shown.
    fn status(rt: &Runtime<WindowShell>) -> Option<String> {
        page(rt).component::<StatusMark>("customization/detail-status")?.label.as_ref().map(told)
    }

    /// What `window` answers a press with, and how it looks.
    fn toast(host: &DesktopHost, window: WindowId) -> Option<(ToastLook, String)> {
        let page = host.page(window).unwrap();
        let toast = page.component::<Toasts>("customization/notices")?.toasts.first()?;
        Some((toast.look, told(&toast.title)))
    }

    fn notice(rt: &Runtime<WindowShell>) -> Option<String> {
        toast(&host(rt), rt.state.window()).map(|(_, words)| words)
    }

    fn says(message: Message) -> Option<String> {
        Some(message.key().to_owned())
    }

    /// That the package of [`Offer::connector`] was added.
    fn added() -> Option<String> {
        Some(String::from("已添加『音视频理解』"))
    }

    /// The cards of the list whose key begins with `kind`, each with its name.
    fn cards(rt: &Runtime<WindowShell>, kind: &str) -> Vec<(String, String)> {
        fn all(node: &Node) -> Vec<&Node> {
            std::iter::once(node).chain(node.children().iter().flat_map(all)).collect()
        }
        let page = page(rt);
        let rows = all(&page).into_iter().filter_map(|node| <&DirectoryRow>::try_from(node).ok());
        rows.filter(|row| row.key.starts_with(kind)).map(|row| (row.key.to_string(), told(&row.name))).collect()
    }

    /// The names the page offers for an install.
    fn offered(rt: &Runtime<WindowShell>) -> Vec<String> {
        cards(rt, "customization/offer/").into_iter().map(|(_, name)| name).collect()
    }

    /// The button that installs the first of [`offered`].
    fn first_offer(rt: &Runtime<WindowShell>) -> String {
        format!("{}:install", cards(rt, "customization/offer/").first().expect("the catalog offers something").0)
    }

    fn install_first(rt: &mut Runtime<WindowShell>) {
        let install = first_offer(rt);
        press(rt, &install);
    }

    /// The button on the card of the only installed package that brings its newer version.
    fn update_key(rt: &Runtime<WindowShell>) -> String {
        format!("{}:update", cards(rt, "customization/installed/")[0].0)
    }

    /// Asks what is published now, and lets the answer come.
    fn refresh(rt: &mut Runtime<WindowShell>) {
        host(rt).customization_action(rt.state.window(), CustomizationAction::RefreshCatalog).unwrap();
        settle(rt);
    }

    /// Shows the page of the first installed package of the list.
    fn open_installed(rt: &mut Runtime<WindowShell>) {
        host(rt).customization_action(rt.state.window(), CustomizationAction::Show(Shown::List)).unwrap();
        settle(rt);
        let card = cards(rt, "customization/installed/").first().expect("something is installed").0.clone();
        press(rt, &open_key(&card));
    }

    /// Opens the menu of `key` and presses the entry that says `message`.
    fn choose_in(rt: &mut Runtime<WindowShell>, key: &str, message: Message) {
        let is_it =
            |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.label == ChoiceLabel::from(message));
        let page = page(rt);
        let menu = page.component::<Menu>(key).unwrap_or_else(|| panic!("{key} has no menu"));
        let at = menu.entries.iter().position(is_it).unwrap_or_else(|| panic!("{key} has no {message:?}"));
        press(rt, key);
        press(rt, &menu_item_key(key, at));
    }

    /// Does what the menu of the package that is shown calls `message`.
    fn choose(rt: &mut Runtime<WindowShell>, message: Message) {
        choose_in(rt, "customization/detail:menu", message);
    }

    fn error(rt: &Runtime<WindowShell>) -> Option<HostError> {
        host(rt).job_error(rt.state.window())
    }

    /// The dialog over the page.
    fn dialog(rt: &Runtime<WindowShell>) -> Option<Node> {
        host(rt).place(rt.state.window(), Place::Dialog)
    }

    /// The first thing on the page whose key ends like this.
    fn ending(rt: &Runtime<WindowShell>, end: &str) -> Option<String> {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(end))
    }

    /// How every account stands that somebody signed in to a connector with.
    fn accounts(desk: &Desk) -> Vec<ConnectionState> {
        let read = |row: &ConnectionRecord| ConnectionRecordV1::read(&row.record_json).unwrap().state();
        desk.connections().iter().map(read).collect()
    }

    /// The way to hand in the address of a browser that did not come back.
    const NOT_BACK: &str = "customization/sign-in:not-back:fold";

    /// Why the last press failed, as the window says it.
    fn failure(rt: &Runtime<WindowShell>) -> Option<&'static str> {
        match host(rt).presented(rt.state.window()).unwrap().find(WINDOW_ERROR_KEY)? {
            Node::Alert { message, .. } => Some(message),
            other => panic!("{other:?}"),
        }
    }

    fn state(rt: &Runtime<WindowShell>, key: &PackageKey) -> Option<PackageRuntimeState> {
        host(rt).package_state(&key.id, &key.scope)
    }

    /// Refreshes the catalog on the page of the packages, installs its first entry and shows its page.
    fn install_connector(rt: &mut Runtime<WindowShell>) {
        press(rt, "app/customize-packages");
        refresh(rt);
        install_first(rt);
        assert_eq!((error(rt), notice(rt)), (None, added()));
        open_installed(rt);
    }

    /// The last tab of a package with a connector asks the engine for its calls each time the page turns to it, and not
    /// for a page that turned to something else. Without an engine it says that they cannot be read, until the user asks
    /// again.
    #[test]
    fn the_calls_of_a_connector_are_read_each_time_the_page_turns_to_them() {
        let desk = Desk::new("calls");
        desk.web.publish(1, &[Offer::connector(false)]);
        let mut rt = desk.start();
        install_connector(&mut rt);
        let shown = page(&rt);
        let labels: Vec<_> =
            shown.component::<Tabs>(TABS_KEY).unwrap().items.iter().map(|tab| told(&tab.label)).collect();
        let called = [Message::CustomizationConnectors, Message::CustomizationTools, Message::CustomizationCalls];
        assert_eq!(labels, called.map(|word| told(&word.into())));
        let [first, last] = [0, 2].map(|at| list_item_key(TABS_KEY, at));
        let hold = |rt: &Runtime<WindowShell>| host(rt).core.borrow_mut().hold_lane(LaneName::Engine);
        let calls = |rt: &Runtime<WindowShell>| props_of(rt).calls;
        let reading = Some(CallsView { is_reading: true, ..CallsView::default() });
        let unread = Some(CallsView { is_unread: true, has_more: true, ..CallsView::default() });

        assert_eq!(calls(&rt), None, "nobody turned to them");
        let release = hold(&rt);
        press_only(&mut rt, &last);
        assert_eq!(calls(&rt), reading);
        drop(release);
        settle(&mut rt);
        assert_eq!(calls(&rt), unread, "there is no engine that could say");
        let release = hold(&rt);
        press_only(&mut rt, CALLS_AGAIN);
        assert_eq!(calls(&rt), reading);
        drop(release);
        settle(&mut rt);
        assert_eq!(calls(&rt), unread, "as often as the user asks");

        for goes_back in [false, true] {
            press_only(&mut rt, &first);
            let release = hold(&rt);
            press_only(&mut rt, &last);
            assert_eq!(calls(&rt), reading, "anew");
            if goes_back {
                host(&rt).customization_action(rt.state.window(), CustomizationAction::Show(Shown::List)).unwrap();
            } else {
                press_only(&mut rt, &first);
            }
            assert_eq!(calls(&rt), None);
            drop(release);
            settle(&mut rt);
            assert_eq!(calls(&rt), None, "what comes of it afterwards is not for the page any more");
        }

        // A window that is given back what it showed is turned to them once more.
        let (mut left, mut back) = (CustomizationWindow::default(), CustomizationWindow::default());
        left.turn_to(PageTab::Calls);
        let looked = left.look.clone();
        back.take_back(left, true);
        assert_eq!((back.calls.is_open(), back.tab(), &back.look), (true, PageTab::Calls, &looked));
    }

    /// The tools of a package are read once the page turned to them, for the place it is installed for: for every
    /// project, or for its own. Nobody starts an engine only to count them. Without one the page says so, and asks
    /// again when the user does.
    #[test]
    fn the_tools_of_a_package_are_read_for_the_place_it_is_installed_for() {
        let desk = Desk::new("tools");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let read = |rt: &Runtime<WindowShell>| {
            let host = host(rt);
            let core = host.core.borrow();
            super::super::tool_rules::tests::read_in(core.windows.get(&rt.state.window()).unwrap())
        };
        let list = |rt: &Runtime<WindowShell>| props_of(rt).tools.map(|tools| tools.list);
        let hold = |rt: &Runtime<WindowShell>| host(rt).core.borrow_mut().hold_lane(LaneName::Engine);
        let item = |key: PackageKey| ItemRef { id: key.id, scope: key.scope };
        assert_eq!((list(&rt), read(&rt)), (None, None), "no engine runs that would say it by the way");

        let release = hold(&rt);
        press_only(&mut rt, &list_item_key(TABS_KEY, 1));
        assert_eq!(list(&rt), Some(ToolList::Loading));
        assert_eq!(read(&rt), Some((true, Some(item(offer.key())))));
        drop(release);
        settle(&mut rt);
        let unread = Some(ToolList::Unread(Message::SettingsToolsEngineNotReady));
        assert_eq!(list(&rt), unread);
        let release = hold(&rt);
        press_only(&mut rt, "customization/tools-again");
        assert_eq!(list(&rt), Some(ToolList::Loading), "as often as the user asks");
        drop(release);
        settle(&mut rt);
        assert_eq!(list(&rt), unread);
        press(&mut rt, &list_item_key(TABS_KEY, 0));
        assert_eq!(list(&rt), unread, "the number stays on the tab while the page is there");

        // A press that was made on the page of another package is none.
        let act = |rt: &Runtime<WindowShell>, action| {
            host(rt).customization_action(rt.state.window(), action).unwrap();
        };
        let only = |rt: &Runtime<WindowShell>| props_of(rt).tools.and_then(|tools| tools.only);
        let press_of = |of: ItemRef| {
            let press = ToolsPress::Only(Some(String::from("mcp:supabase")));
            CustomizationAction::Tools { of, press }
        };
        act(&rt, press_of(ItemRef { id: PackageId::new("package:other").unwrap(), scope: InstallScope::Global }));
        assert_eq!(only(&rt), None);
        act(&rt, press_of(item(offer.key())));
        assert_eq!(only(&rt).as_deref(), Some("mcp:supabase"));

        let folder = CanonicalDirectory::new("/tmp/cp-hub-project").unwrap();
        let own = item(notes_in(&rt, "a", &folder, true));
        settle(&mut rt);
        act(&rt, CustomizationAction::Show(Shown::Package(own.clone())));
        settle(&mut rt);
        assert_eq!(read(&rt), None, "another page begins anew");
        act(&rt, CustomizationAction::ShowTab(PageTab::Tools));
        assert_eq!(read(&rt), Some((false, Some(own))), "one of a project goes by the rules of that");
        act(&rt, CustomizationAction::Show(Shown::List));
        settle(&mut rt);
        assert_eq!(read(&rt), None);
    }

    // ── AC-14 ───────────────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_connector_goes_from_the_catalog_to_its_tombstone_by_presses_and_a_cold_start_agrees() {
        let desk = Desk::new("lifecycle");
        let offer = Offer::connector(false);
        let (key, tree) = (offer.key(), desk.tree(&offer.definition));
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!((error(&rt), notice(&rt)), (None, None), "nobody pressed anything");
        assert_eq!(offered(&rt), ["音视频理解"], "the page shows what is published as it opens");

        // The press returns at once; what it asked for is on its way.
        let install = first_offer(&rt);
        press_only(&mut rt, &install);
        assert!(page(&rt).component::<StatusMark>(&install).is_some(), "it says so in the place of the button");
        settle(&mut rt);
        assert_eq!((error(&rt), notice(&rt), offered(&rt)), (None, added(), Vec::new()));
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn)));
        let readme = read(&tree.join("README.md"));
        assert_eq!(readme.len(), 570, "the file the published tree lists");
        assert_eq!(desk.published_package(&key).unwrap()["entries"][0]["entry"]["id"], "mcp:supabase");
        open_installed(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationWordSignIn));

        // A connector that waits for its authorization is not asked, and is not called broken.
        choose(&mut rt, Message::CustomizationTestConnection);
        assert_eq!(failure(&rt), Some(Message::CustomizationNeedsAuth.key()));
        assert_eq!((notice(&rt), desk.launcher.started.load(Ordering::SeqCst)), (None, 0));

        // A sign-in the user gives up authorizes nothing, and nothing is said about it.
        desk.user.stays.store(true, Ordering::SeqCst);
        press_only(&mut rt, "customization/detail:authorize");
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        press(&mut rt, "customization/sign-in:cancel");
        assert!(dialog(&rt).is_none());
        assert_eq!((error(&rt), notice(&rt), desk.user.heard()), (None, None, vec!["given up"]));
        assert_eq!((desk.connections(), status(&rt)), (Vec::new(), says(Message::CustomizationWordSignIn)));

        desk.user.stays.store(false, Ordering::SeqCst);
        press(&mut rt, "customization/detail:authorize");
        assert_eq!((error(&rt), notice(&rt)), (None, None));
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled), "nobody has seen it work yet");
        assert!(rt.find("customization/detail:authorize").is_none(), "nothing is left to authorize");
        let [connection] = &desk.connections()[..] else { panic!("one authorization") };
        assert_eq!(connection.package.as_ref(), Some(&key));
        assert!(connection.record_json.contains("someone@example.com"));

        choose(&mut rt, Message::CustomizationTestConnection);
        assert_eq!((error(&rt), notice(&rt)), (None, says(Message::CustomizationConnectorHealthy)));
        assert_eq!(status(&rt), says(Message::CustomizationWordReady));

        // What an engine said that is gone says nothing of the one in its place.
        desk.launcher.is_replaced();
        settle(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled));

        choose(&mut rt, Message::CustomizationTurnOn);
        assert_eq!((error(&rt), status(&rt)), (None, says(Message::CustomizationWordOff)));
        assert_eq!(desk.published_package(&key).unwrap()["entries"][0]["enabled"], json!(false));

        choose(&mut rt, Message::CustomizationRemove);
        assert_eq!((error(&rt), state(&rt, &key)), (None, None));
        assert_eq!(notice(&rt).as_deref(), Some("已移除『音视频理解』"));
        assert!(tree.exists(), "the engine that runs has read of it");
        assert_eq!(offered(&rt), ["音视频理解"], "it can be installed again");
        drop(rt);

        let mut rt = desk.start();
        assert!(!tree.exists(), "the files go once no engine has them");
        assert_eq!((state(&rt, &key), desk.published_package(&key)), (None, None));
        assert!(host(&rt).package_tombstoned(&key.id).unwrap());
        assert_eq!(host(&rt).ledger_recovery(), LedgerRecovery::default(), "every change was finished");
        // The tombstone keeps the app from bringing it back; the user may, and need not sign in again.
        install_connector(&mut rt);
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Active));
        assert_eq!(desk.user.asked.load(Ordering::SeqCst), 2);
    }

    /// Every ZIP alpha-web packed for the preinstall seed.
    #[test]
    fn every_shipped_package_unpacks_to_exactly_the_files_its_definition_lists() {
        let seed = json_file(&format!("{SEED}/preinstall-seed.json"));
        let packages = seed["packages"].as_array().unwrap();
        assert!(!packages.is_empty());
        for package in packages {
            let definition = PackageDefinition::read(&package["manifest"]).unwrap();
            let zip = read(&repo(&format!("{SEED}/{}", package["zipRelPath"].as_str().unwrap())));
            let files = read_package_archive(&zip, &definition.tree).unwrap();
            assert_eq!(verify_files(&definition, &files), Ok(()), "{}", package["id"]);
        }
    }

    #[test]
    fn a_catalog_that_cannot_be_fetched_or_verified_is_named_and_the_last_good_one_stays() {
        let desk = Desk::new("refusals");
        let offer = Offer::connector(false);
        let unreachable = Some(Message::CustomizationConnectorFailed.key());
        let untrusted = Some(Message::CustomizationCatalogUntrusted.key());
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        // Nobody pressed for it, so nobody is told of a failure but where the catalog would be.
        let retry = "customization/catalog-unread:retry";
        assert_eq!((error(&rt), notice(&rt), offered(&rt)), (None, None, Vec::new()));
        press(&mut rt, retry);
        assert_eq!((failure(&rt), notice(&rt), offered(&rt)), (unreachable, None, Vec::new()));

        desk.web.publish(2, std::slice::from_ref(&offer));
        press(&mut rt, retry);
        assert_eq!((error(&rt), offered(&rt).len()), (None, 1), "a later press clears the refusal");
        assert_eq!((notice(&rt), rt.find(retry)), (says(Message::CustomizationUpToDate), None));

        // Published without a signature over these bytes.
        desk.web.publish(3, &[]);
        let stable = format!("{ORIGIN}/catalog/v2/channels/stable.json");
        desk.web.put(&format!("{stable}.sig"), signature_of(b"another document").into_bytes());
        refresh(&mut rt);
        assert_eq!((failure(&rt), notice(&rt), offered(&rt).len()), (untrusted, None, 1));

        // An older publication, signed as it was, is refused by this run and by the next.
        desk.web.publish(1, &[]);
        refresh(&mut rt);
        assert_eq!((failure(&rt), offered(&rt).len()), (untrusted, 1));

        // A download that is not the published file installs nothing.
        desk.web.put(&offer.address(), vec![0; offer.zip.len()]);
        install_first(&mut rt);
        let unverified = Some(Message::CustomizationNotVerified.key());
        assert_eq!((failure(&rt), notice(&rt), state(&rt, &offer.key())), (unverified, None, None));
        assert!(!desk.tree(&offer.definition).exists());
        drop(rt);
        let mut rt = desk.start();
        assert_eq!(offered(&rt).len(), 1, "the last good one is there after a start too");
        refresh(&mut rt);
        assert_eq!((failure(&rt), offered(&rt).len()), (untrusted, 1));
    }

    /// A host with a catalog, an extension and its key comes to rest on every page. Red where drawing one waits for what
    /// it holds itself, as the page of the extensions did for how the catalog was asked last, and where a turn puts in
    /// line again what the one before it has done. It is played on a thread of its own, so that it fails then and the
    /// program ends all the same.
    #[test]
    fn every_page_is_drawn_and_a_host_at_rest_begins_nothing_by_itself() {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let desk = Desk::new("at-rest");
            desk.web.publish(2, &[Offer::connector(false)]);
            let rt = desk.start();
            notes_in(&rt, "a", &CanonicalDirectory::new("/tmp/cp-hub-a").unwrap(), true);
            drop(rt);
            let mut rt = desk.start();
            for page in Surface::ALL {
                host(&rt).set_surface(rt.state.window(), page);
                // What one turn reads may lead to more in the next few.
                let mut quiet = 0;
                let rests = (0..40).any(|_| {
                    settle(&mut rt);
                    host(&rt).run_due_work();
                    quiet = if host(&rt).pending_background_jobs() == 0 { quiet + 1 } else { 0 };
                    quiet == 3
                });
                let Ok(()) = tell.send(rests) else { return };
            }
        });
        for page in Surface::ALL {
            assert_eq!(told.recv_timeout(COMES_WITHIN), Ok(true), "it does not come to rest, {page:?} being the next");
        }
    }

    /// The key the app knows signs the trust that names another one, and that one all that follows.
    #[test]
    fn the_last_good_catalog_is_there_after_a_start_also_when_a_key_signed_it_that_came_later() {
        let desk = Desk::new("rotated");
        let offers = [Offer::connector(false), Offer::with_code()];
        desk.web.publish(3, &offers[..1]);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        assert_eq!((error(&rt), offered(&rt).len()), (None, 1));
        desk.web.signs_with_next.store(true, Ordering::SeqCst);
        for (sequence, count) in [(4, 2), (5, 1)] {
            desk.web.publish(sequence, &offers[..count]);
            refresh(&mut rt);
            assert_eq!((error(&rt), offered(&rt).len()), (None, count));
        }
        // Twice: what is kept of a kept one is no less.
        for _ in 0..2 {
            drop(rt);
            rt = desk.start();
            press(&mut rt, "app/customize-packages");
            assert_eq!(offered(&rt).len(), 1);
        }
        desk.web.publish(6, &offers);
        refresh(&mut rt);
        drop(rt);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        assert_eq!(offered(&rt).len(), 2);
    }

    #[test]
    fn without_services_a_press_is_refused_by_name_and_never_left_loading() {
        let desk = Desk::new("alone");
        let mut rt = desk.start_alone();
        let retry = "customization/catalog-unread:retry";
        // The start looks for the catalog by itself, and the page says that there is none once that ended.
        until(&mut rt, "the look of the start ends", |rt| rt.find(retry).is_some());
        settle(&mut rt);
        press(&mut rt, retry);
        assert_eq!(failure(&rt), Some(Message::AppServiceMissing.key()));
        assert_eq!(notice(&rt), None);
    }

    #[test]
    fn an_install_that_died_before_its_commit_is_never_active_and_is_cleaned_up() {
        let desk = Desk::new("interrupted");
        let offer = Offer::connector(false);
        let tree = desk.tree(&offer.definition);
        desk.web.publish(1, std::slice::from_ref(&offer));
        // The ledger exists: something else was installed before.
        let mut rt = desk.start();
        install_connector(&mut rt);
        choose(&mut rt, Message::CustomizationRemove);
        assert!(!tree.exists());
        drop(rt);
        {
            // The process dies after the files were written and before the rows were committed.
            let ledger = desk.ledger();
            ledger.recover_incomplete_transactions(desk.clock.now_utc()).unwrap();
            let prepared = ledger.begin(TxOp::Install, desk.clock.now_utc()).unwrap();
            let half = tree.join("README.md");
            write_durable(&half, b"half an install", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
            drop(prepared);
        }
        let mut rt = desk.start();
        assert_eq!(host(&rt).ledger_recovery(), LedgerRecovery { aborted: 1, republished: 0 });
        assert_eq!((state(&rt, &offer.key()), desk.published_package(&offer.key())), (None, None));
        assert!(!tree.exists(), "what the interrupted install wrote is gone");
        // The same package installs cleanly afterwards.
        install_connector(&mut rt);
        assert_eq!(state(&rt, &offer.key()), Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn)));
        assert_eq!(read(&tree.join("README.md")).len(), 570);
    }

    /// A call of `tool`, a connector's, that waits for the user in `session`.
    fn waits(host: &DesktopHost, request: &str, session: &str, tool: &str) {
        waits_in(host, request, session, tool, None);
    }

    /// [`waits`] in a chat of `folder`.
    fn waits_in(host: &DesktopHost, request: &str, session: &str, tool: &str, folder: Option<&CanonicalDirectory>) {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new(format!("mcp:{tool}")).unwrap(),
            origin: ToolOrigin::Mcp,
            namespace: tool.split(':').next().map(str::to_owned),
            action: ApprovalAction::Tool,
            normalized_resources: Vec::new(),
            binding_evidence_digest: None,
            workspace_directory: folder.cloned(),
            target_identity: None,
        };
        let request = ApprovalRequestId::new(request).unwrap();
        host.approval_asked(request, SessionId::new(session).unwrap(), facts, tool).unwrap();
    }

    /// `package-disable-pending-mcp-requests`, RT-05: whatever waits in a connector ends with its package,
    /// once, and nothing else does.
    #[test]
    fn what_waits_in_a_connector_is_denied_once_when_its_package_is_switched_off_or_removed() {
        let desk = Desk::new("settled");
        let offer = Offer::connector(true);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let host = host(&rt);
        let turn = || {
            host.poll_background();
            host.flush_background();
            std::mem::take(&mut *desk.launcher.turned.lock().unwrap())
        };
        let video = |is_on| (String::from("codepuppy-video"), is_on);
        assert_eq!(turn(), [video(true)], "what waits for nothing goes on without the sign-in of the other");
        press(&mut rt, "customization/detail:authorize");
        assert_eq!(turn(), [(String::from("supabase"), true)]);
        let own = |is_on| vec![(String::from("supabase"), is_on), video(is_on)];

        let left =
            || host.pending_approvals().into_iter().map(|asked| asked.request.as_str().to_owned()).collect::<Vec<_>>();
        let denied = || desk.replies.0.lock().unwrap().clone();
        waits(&host, "apr_1", "ses_1", "supabase:list_tables");
        waits(&host, "apr_2", "ses_2", "codepuppy-video:cut");
        waits(&host, "apr_3", "ses_2", "github:create_issue");
        waits(&host, "apr_4", "ses_3", "supabase-other:list_tables");
        choose(&mut rt, Message::CustomizationTurnOn);
        assert_eq!(turn(), own(false));
        assert_eq!(left(), ["apr_3", "apr_4"], "another connector's calls go on waiting");
        assert_eq!(denied(), ["apr_1", "apr_2"]);
        assert_eq!((turn(), denied().len()), (Vec::new(), 2), "each is settled once");

        choose(&mut rt, Message::CustomizationTurnOn);
        assert_eq!(turn(), own(true));
        // A denial releases the whole chat in the engine: the second one is the engine's to settle.
        waits(&host, "apr_5", "ses_1", "supabase:list_tables");
        waits(&host, "apr_6", "ses_1", "supabase:run_sql");
        choose(&mut rt, Message::CustomizationRemove);
        assert_eq!(turn(), own(false));
        assert_eq!(denied(), ["apr_1", "apr_2", "apr_5"]);
        assert_eq!(error(&rt), None);
    }

    #[test]
    fn what_waits_in_a_connector_is_denied_once_when_the_code_of_its_package_breaks() {
        let desk = Desk::new("settled-broken");
        let mut rt = desk.start();
        // The converted plugin, which runs code, with the connector of another real package.
        let mut plugin = superpowers();
        let mut connector = Offer::connector(false).definition["entries"][0].take();
        connector["sourcePath"] = plugin.definition["entries"][0]["sourcePath"].clone();
        plugin.definition["entries"].as_array_mut().unwrap().push(connector);
        let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
        let host = host(&rt);
        host.import_plugin(rt.state.window(), plugin, InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, "customization/consent:allow");
        assert_eq!(error(&rt), None);
        let turn = || {
            look(&host);
            std::mem::take(&mut *desk.launcher.turned.lock().unwrap())
        };
        assert_eq!(turn(), [], "it waits for a sign-in");
        open_installed(&mut rt);
        press(&mut rt, "customization/detail:authorize");
        assert_eq!(turn(), [(String::from("supabase"), true)]);

        waits(&host, "apr_1", "ses_1", "supabase:list_tables");
        let attempt_id = HostCodeAttemptId::new("hca_1").unwrap();
        let started_at = desk.clock.now_utc();
        host.begin_host_code(BeginAttempt {
            attempt_id: attempt_id.clone(),
            package: PackageKey { id, scope: InstallScope::Global },
            generation: GENERATION,
            started_at,
        })
        .unwrap();
        let reason = TripReason::UncaughtException;
        let broke = CrashReport { generation: GENERATION, attempt: Some(attempt_id), reason };
        assert!(!host.report_host_code_crash(&broke).is_empty());
        assert_eq!(turn(), [(String::from("supabase"), false)]);
        assert_eq!((host.pending_approvals().len(), turn()), (0, Vec::new()));
        assert_eq!(*desk.replies.0.lock().unwrap(), ["apr_1"]);
    }

    /// An engine runs that began to load the code of a package, which does not come to an end.
    fn loads_forever(desk: &Desk) -> (Runtime<WindowShell>, EngineGeneration) {
        use codepuppy_contracts::primitives::LeaseOwner;

        use crate::composition::engine::EngineDemand;

        let home = ForeignSourceEnv::isolated(desk.root.join("home"), BTreeMap::new());
        let engine = Arc::new(CountingIdleEngine::default());
        let rt = desk.start_with_foreign_and_engine(Path::new("/tmp/cp-hub-project"), home, Some(engine));
        let engine = host(&rt).core.borrow().server.engine().cloned().unwrap();
        let (owner, demand) = (LeaseOwner::Application, EngineDemand::user("test"));
        let held = engine.request_blocking(owner, demand).unwrap();
        engine.give_back(held);
        let generation = engine.running_generation().unwrap();
        let begun = BeginAttempt {
            attempt_id: HostCodeAttemptId::new("hca_1").unwrap(),
            package: PackageKey { id: PackageId::new("superpowers").unwrap(), scope: InstallScope::Global },
            generation,
            started_at: desk.clock.now_utc(),
        };
        host(&rt).begin_host_code(begun).unwrap();
        (rt, generation)
    }

    /// Whether the engine of [`loads_forever`] still runs after `millis` more, in which the host looks at it every
    /// `step`. Once it is gone the host brings up another one by itself.
    fn runs_after(
        desk: &Desk,
        (rt, engine): &(Runtime<WindowShell>, EngineGeneration),
        millis: u32,
        step: u32,
    ) -> bool {
        let host = host(rt);
        for _ in 0..(millis / step) {
            desk.clock.advance_millis(step);
            host.poll_background();
            // Full, it does not come to an end.
            if host.core.borrow().kernel.lanes.host.pending() < crate::runtime::task_supervisor::DEFAULT_CAPACITY {
                host.flush_background();
                host.poll_background();
            }
        }
        host.core.borrow().server.engine().unwrap().running_generation() == Some(*engine)
    }

    /// The lane of the packages takes nothing more until the answer is dropped.
    fn fills_the_lane(rt: &Runtime<WindowShell>) -> std::sync::mpsc::Sender<()> {
        let host = host(rt);
        let mut core = host.core.borrow_mut();
        let release = core.hold_lane(LaneName::Host);
        let more = || Job::on(LaneName::Host, nothing::<ExtensionsScope>).within(&[]).in_a_kept_place();
        while core.queue(more()).is_ok() {}
        release
    }

    /// The code of a package that is being loaded as the lid closes is not held to the hours it slept through. That the
    /// computer woke arrives also while the lane of the packages is full.
    #[test]
    fn the_supervisor_of_the_code_of_packages_hears_of_the_sleep_and_of_the_wake() {
        let seen = [false, true].map(|is_full| {
            let desk = Desk::new(&format!("told-of-the-sleep-{is_full}"));
            let loading = loads_forever(&desk);
            let host = host(&loading.0);
            assert!(runs_after(&desk, &loading, 5_000, 5_000));
            host.power_changed(PowerChange::WillSleep);
            assert!(runs_after(&desk, &loading, 80_000, 20_000), "nothing is judged while the computer sleeps");
            let full = is_full.then(|| fills_the_lane(&loading.0));
            host.power_changed(PowerChange::Woke { for_user: true });
            drop(full);
            host.flush_background();
            // It has the time it is given at any other start.
            [55_000, 15_000].map(|millis| runs_after(&desk, &loading, millis, 5_000))
        });
        assert_eq!(seen, [[true, false]; 2]);
    }

    /// The engine that waits for that code for too long is ended also when the lane of the packages was full as it was
    /// found out.
    #[test]
    fn an_engine_whose_plugin_never_ends_loading_goes_though_the_lane_was_full_as_that_was_seen() {
        let desk = Desk::new("hangs-behind-a-full-lane");
        let loading = loads_forever(&desk);
        assert!(runs_after(&desk, &loading, 50_000, 5_000));
        let full = fills_the_lane(&loading.0);
        assert!(runs_after(&desk, &loading, 15_000, 5_000), "it is not told yet");
        drop(full);
        host(&loading.0).flush_background();
        assert!(!runs_after(&desk, &loading, 15_000, 5_000));
    }

    /// The connector `notes` of a file of another tool: a process that is given a key.
    fn notes_plugin() -> ConvertedPlugin {
        notes_as("notes")
    }

    /// [`notes_plugin`] with the program `command`.
    fn notes_as(command: &str) -> ConvertedPlugin {
        let servers =
            json!({ "mcpServers": { "notes": { "command": command, "env": { "NOTES_TOKEN": "FAKE-old" } } } });
        convert("/home/me/notes.json", LocalFile::Servers(servers)).unwrap()
    }

    /// The project `name` at `path`, as the ledger knows it.
    fn project_at(name: &str, path: &CanonicalDirectory) -> LedgerScope {
        LedgerScope::Project { project: ProjectId::new(name).unwrap(), path: path.clone() }
    }

    /// The files of `plugin`, which the user agreed to for `scope`.
    fn agreed(rt: &Runtime<WindowShell>, scope: LedgerScope, plugin: ConvertedPlugin) -> PackageFiles {
        let window = rt.state.window();
        host(rt).core.borrow_mut().extensions_inline(|host, _| {
            host.request_import((window, ACCOUNT), &BTreeSet::from([window]), plugin, Vec::new(), scope).unwrap();
            let digest = host.view().consents[&window].definition.digest;
            let InstallStep::Fetch(fetch) = host.allow_consent((window, ACCOUNT), &digest).unwrap() else {
                panic!("it is new")
            };
            fetch.run().unwrap().seal().unwrap()
        })
    }

    /// Imports `plugin` for `scope`.
    fn install_for(rt: &Runtime<WindowShell>, scope: LedgerScope, plugin: ConvertedPlugin) {
        let files = agreed(rt, scope, plugin);
        let install = |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.install_files(files, clock.now_utc());
        host(rt).core.borrow_mut().extensions_inline(install).unwrap();
    }

    /// Imports [`notes_plugin`] into the project at `path`, enters its key and, when `trusted`, trusts the project.
    fn notes_in(rt: &Runtime<WindowShell>, name: &str, path: &CanonicalDirectory, trusted: bool) -> PackageKey {
        let (project, plugin) = (ProjectId::new(name).unwrap(), notes_plugin());
        let key = PackageKey {
            id: PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap(),
            scope: InstallScope::Project { project_id: project.clone() },
        };
        let need = format!("secret:{}", plugin.definition["secrets"][0]["id"].as_str().unwrap());
        install_for(rt, project_at(name, path), plugin);
        host(rt).core.borrow_mut().extensions_inline(|host, clock| {
            let now = clock.now_utc();
            let typed = BTreeMap::from([(need, Redacted::new(format!("FAKE-{name}")))]);
            let read = host.read_options(&key, &typed, now).unwrap();
            assert_eq!(host.save_options(read.seal().unwrap(), now), Ok(()));
            if trusted {
                host.decide_project_trust(project, path.clone(), TrustDecision::Trusted, now).unwrap();
            }
            key
        })
    }

    /// Lets the host look at its connectors and tell whoever runs them.
    fn look(host: &DesktopHost) {
        host.poll_background();
        host.flush_background();
    }

    /// ADR-049#project-trust: a process of a package of a project is started for nobody before the user trusts
    /// that project, however it was installed and whoever asks for it.
    #[test]
    fn a_connector_of_a_project_is_started_only_once_the_user_trusts_the_project() {
        let desk = Desk::new("untrusted");
        let mut offer = Offer::connector(true);
        // Its process alone, which waits for no sign-in.
        offer.definition["entries"].as_array_mut().unwrap().remove(0);
        let id = offer.definition["id"].as_str().unwrap().to_owned();
        desk.web.publish(1, std::slice::from_ref(&offer));
        desk.has_a_folder();
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        refresh(&mut rt);
        let asked = ask_to_install(&mut rt, install_request(&id, "this-project", "/tmp/cp-hub-project"));
        press(&mut rt, "customization/request:allow");
        assert_eq!(became(&rt, &asked), "committed");
        let host = host(&rt);
        let (project_id, _, directory) = host.core.borrow().chat_project(rt.state.window()).unwrap();
        let key = PackageKey { scope: InstallScope::Project { project_id }, ..offer.key() };
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::NeedsConsent(Unagreed::Project)));

        // The engine opens the folder of the project.
        let opens = || {
            host.core.borrow_mut().server.folder_opened(directory.clone());
            look(&host);
            let turned = std::mem::take(&mut *desk.launcher.turned.lock().unwrap());
            (turned, std::mem::take(&mut *desk.launcher.on.lock().unwrap()))
        };
        assert_eq!(opens(), (Vec::new(), Vec::new()));
        open_installed(&mut rt);
        choose(&mut rt, Message::CustomizationTestConnection);
        assert_eq!(desk.launcher.started.load(Ordering::SeqCst), 0, "nor to see whether it answers");

        press(&mut rt, "customization/project-trust-allow");
        let name = || String::from("codepuppy-video");
        assert_eq!(opens(), (vec![(name(), true)], vec![(name(), Vec::new())]));
        choose(&mut rt, Message::CustomizationTestConnection);
        assert_eq!(desk.launcher.started.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_credentials_of_a_package_are_handed_out_only_once_it_may_run() {
        let desk = Desk::new("untrusted-key");
        let rt = desk.start();
        let host = host(&rt);
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let key = notes_in(&rt, "a", &folder, false);
        let held = || {
            let held = host.core.borrow().extensions.lock().package_credentials().held();
            held.into_iter().map(|held| held.value.expose_secret().clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            (state(&rt, &key), held()),
            (Some(PackageRuntimeState::NeedsConsent(Unagreed::Project)), Vec::new())
        );
        let InstallScope::Project { project_id } = key.scope.clone() else { panic!("a project's") };
        host.core.borrow_mut().extensions_inline(|host, clock| {
            host.decide_project_trust(project_id, folder, TrustDecision::Trusted, clock.now_utc()).unwrap();
        });
        assert_eq!((state(&rt, &key), held()), (Some(PackageRuntimeState::Active), vec!["FAKE-a".to_owned()]));
    }

    /// Two projects each have the connector `notes`: what one of them does with it is not the other's.
    #[test]
    fn a_connector_that_goes_off_in_one_project_goes_on_in_another() {
        let desk = Desk::new("two-projects");
        let rt = desk.start();
        let host = host(&rt);
        let [a, b] = ["a", "b"].map(|name| CanonicalDirectory::new(format!("/tmp/cp-hub-{name}")).unwrap());
        let of_a = notes_in(&rt, "a", &a, true);
        notes_in(&rt, "b", &b, true);
        let turn = || {
            look(&host);
            std::mem::take(&mut *desk.launcher.turned.lock().unwrap())
        };
        let notes = |is_on| (String::from("notes"), is_on);
        assert_eq!(turn(), [notes(true), notes(true)]);
        for folder in [&a, &b] {
            drop(host.open_window_in(folder.clone()));
        }

        waits_in(&host, "apr_a", "ses_a", "notes:find", Some(&a));
        waits_in(&host, "apr_b", "ses_b", "notes:find", Some(&b));
        let item = ItemRef { id: of_a.id, scope: of_a.scope };
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host.customization_action(rt.state.window(), off).unwrap();
        host.flush_background();
        assert_eq!(turn(), [notes(false)]);
        assert_eq!(*desk.replies.0.lock().unwrap(), ["apr_a"]);
        let left: Vec<_> = host.pending_approvals().into_iter().map(|asked| asked.request).collect();
        assert_eq!(left, [ApprovalRequestId::new("apr_b").unwrap()]);
        assert_eq!(*desk.launcher.on.lock().unwrap(), [(String::from("notes"), vec![String::from("FAKE-b")])]);
    }

    /// Whoever runs a connector is asked to end it until it is ended, and its tools do nothing meanwhile.
    #[test]
    fn a_connector_that_could_not_be_ended_is_asked_to_again_unless_it_is_on_again() {
        let desk = Desk::new("kept");
        let rt = desk.start();
        let host = host(&rt);
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let of_a = notes_in(&rt, "a", &folder, true);
        drop(host.open_window_in(folder.clone()));
        // What home reads of the configuration is not a change of a package.
        host.flush_background();
        let turn = || {
            look(&host);
            std::mem::take(&mut *desk.launcher.turned.lock().unwrap())
        };
        let later = || {
            desk.clock.advance_millis(1_000);
            look(&host);
            turn()
        };
        let switch = |enabled| {
            let item = ItemRef { id: of_a.id.clone(), scope: of_a.scope.clone() };
            host.customization_action(rt.state.window(), CustomizationAction::ToggleEnabled { item, enabled }).unwrap();
            host.flush_background();
        };
        let notes = |is_on| (String::from("notes"), is_on);
        assert_eq!(turn(), [notes(true)]);

        desk.launcher.keeps.store(true, Ordering::SeqCst);
        switch(false);
        assert_eq!((turn(), turn()), (vec![notes(false)], Vec::new()));
        waits_in(&host, "apr_1", "ses_1", "notes:find", Some(&folder));
        assert_eq!(later(), [notes(false)]);
        assert_eq!(*desk.replies.0.lock().unwrap(), ["apr_1"]);
        switch(true);
        assert_eq!((turn(), later()), (vec![notes(true)], Vec::new()), "it is on, and nobody ends it after all");

        switch(false);
        assert_eq!(turn(), [notes(false)]);
        desk.launcher.keeps.store(false, Ordering::SeqCst);
        assert_eq!((later(), later()), (vec![notes(false)], Vec::new()), "it is ended now");
    }

    #[test]
    fn what_waits_in_a_connector_of_the_users_own_outlasts_a_package_with_one_of_its_name() {
        let desk = Desk::new("own-waits");
        let rt = desk.start();
        let host = host(&rt);
        let [work, sub] = ["/tmp/cp-hub-a", "/tmp/cp-hub-a/sub"].map(|path| CanonicalDirectory::new(path).unwrap());
        let of_a = notes_in(&rt, "a", &work, true);
        for folder in [&work, &sub] {
            drop(host.open_window_in(folder.clone()));
        }
        look(&host);
        desk.launcher.own.lock().unwrap().push(sub.clone());
        waits_in(&host, "apr_own", "ses_1", "notes:find", Some(&sub));
        waits_in(&host, "apr_package", "ses_2", "notes:find", Some(&work));
        let item = ItemRef { id: of_a.id, scope: of_a.scope };
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host.customization_action(rt.state.window(), off).unwrap();
        host.flush_background();
        look(&host);
        assert_eq!(*desk.replies.0.lock().unwrap(), ["apr_package"]);
    }

    /// The sign-in a package waits for ends with it, instead of holding the page up for a quarter of an hour.
    #[test]
    fn a_sign_in_that_waits_ends_with_its_package() {
        let desk = Desk::new("sign-in-ends");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        desk.user.stays.store(true, Ordering::SeqCst);
        press_only(&mut rt, "customization/detail:authorize");
        let asked = std::time::Instant::now();
        while desk.user.asked.load(Ordering::SeqCst) == 0 {
            assert!(asked.elapsed() < PATIENCE, "nobody was asked");
            host(&rt).poll_background();
            std::thread::sleep(Duration::from_millis(2));
        }
        let item = ItemRef { id: offer.key().id, scope: InstallScope::Global };
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host(&rt).customization_action(rt.state.window(), off).unwrap();
        settle(&mut rt);
        assert!(asked.elapsed() < PATIENCE, "the sign-in was waited for");
        assert_eq!((desk.connections(), notice(&rt), dialog(&rt)), (Vec::new(), None, None));
        assert_eq!(state(&rt, &offer.key()), Some(PackageRuntimeState::Disabled));
    }

    /// `PackageOAuthDialog` of the released client, over the page it was asked for on: it waits for the browser, opens
    /// the page there again, and takes the address of a browser that did not come back.
    #[test]
    fn a_sign_in_waits_in_its_dialog_and_takes_the_address_the_browser_ended_at() {
        let desk = Desk::new("sign-in-dialog");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        assert_eq!(dialog(&rt), None);
        desk.user.stays.store(true, Ordering::SeqCst);
        press_only(&mut rt, "customization/detail:authorize");
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        assert_eq!((error(&rt), notice(&rt)), (None, None), "the dialog alone says what goes on");
        let shown = dialog(&rt).unwrap();
        let title =
            shown.component::<Dialog>(feature_customization::sign_in::SIGN_IN).map(|dialog| told(&dialog.title));
        assert_eq!(title.as_deref(), Some("连接 音视频理解 账户"));
        press_only(&mut rt, "customization/sign-in:open-again");
        until(&mut rt, "the page is not opened again", |_| desk.user.heard() == ["opened again"]);

        // What the browser shows is handed in: of another sign-in first.
        let another = BROWSER_ENDED_AT.replace("state=s", "state=another");
        press_only(&mut rt, NOT_BACK);
        // The press of the button took the caret out of the field.
        let types = |rt: &mut Runtime<WindowShell>, address: &str| {
            press_only(rt, SIGN_IN_ADDRESS);
            rt.key(KeyEvent { key: Key::Text(String::from("a")), mods: Mods::CMD });
            rt.key(KeyEvent { key: Key::Text(address.to_owned()), mods: Mods::NONE });
            rt.frame(0.0);
        };
        types(&mut rt, &another);
        let field = |rt: &Runtime<WindowShell>| {
            let shown = dialog(rt)?;
            let field = shown.component::<TextField>(SIGN_IN_ADDRESS)?;
            Some((field.value.clone(), field.error.as_ref().map(told)))
        };
        assert_eq!(field(&rt), Some((another.clone(), None)));
        press_only(&mut rt, "customization/sign-in:hand-in");
        let refused = Some((another, says(Message::SignInAddressOfAnother)));
        until(&mut rt, "nobody says that it was not taken", |rt| field(rt) == refused);
        types(&mut rt, BROWSER_ENDED_AT);
        assert_eq!(field(&rt).map(|(typed, _)| typed).as_deref(), Some(BROWSER_ENDED_AT));
        press(&mut rt, "customization/sign-in:hand-in");
        assert_eq!((dialog(&rt), error(&rt), notice(&rt)), (None, None, None));
        assert_eq!((status(&rt), desk.connections().len()), (says(Message::CustomizationStatusEnabled), 1));
    }

    /// One that came to nothing says why until it is left, gives the user what somebody who can help has to know, and is
    /// asked for again in the way that helps.
    #[test]
    fn a_sign_in_that_failed_says_why_and_is_asked_for_again() {
        let desk = Desk::new("sign-in-failed");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let ends = [(SignInFault::Denied, "Authorization was denied"), (SignInFault::ClientInvalid, "It was rejected")];
        let ends = ends.map(|(fault, said)| SignInFailure::saying(fault, said).into());
        desk.user.ends.lock().unwrap().extend(ends);
        let shown = |rt: &Runtime<WindowShell>| {
            let shown = dialog(rt)?;
            let button = |key: &str| Some(told(&shown.component::<Button>(key)?.label));
            let why = told(&shown.component::<InlineNotice>("customization/sign-in:failed")?.words);
            Some([why, button("customization/sign-in:copy")?, button("customization/sign-in:again")?])
        };
        let is = |words: [Message; 3]| Some(words.map(|words| words.key().to_owned()));

        press(&mut rt, "customization/detail:authorize");
        assert_eq!((error(&rt), notice(&rt)), (None, None));
        assert_eq!(shown(&rt), is([Message::SignInDenied, Message::SignInCopy, Message::CommonRetry]));
        press(&mut rt, "customization/sign-in:copy");
        let copied = rt.take_copy_request().expect("why it failed");
        assert_eq!(copied.content().text(), "access_denied: Authorization was denied");
        assert_eq!(
            shown(&rt),
            is([Message::SignInDenied, Message::SignInCopy, Message::CommonRetry]),
            "nobody knows yet"
        );
        rt.complete_copy(copied.id().unwrap(), Ok(()));
        settle(&mut rt);
        assert_eq!(shown(&rt), is([Message::SignInDenied, Message::SignInCopied, Message::CommonRetry]));

        press(&mut rt, "customization/sign-in:again");
        assert_eq!(shown(&rt), is([Message::SignInClientInvalid, Message::SignInCopy, Message::SignInAnew]));
        assert_eq!((desk.user.heard(), desk.connections()), (Vec::new(), Vec::new()));
        press(&mut rt, "customization/sign-in:again");
        assert_eq!((desk.user.heard(), desk.user.asked.load(Ordering::SeqCst)), (vec!["anew"], 3));
        assert_eq!((dialog(&rt), error(&rt), desk.connections().len()), (None, None, 1));
    }

    /// The user takes another account for a connector they are signed in to, or leaves it. What they have is left only once
    /// the next one is complete, and with it whatever the connector was seen to do.
    #[test]
    fn the_account_of_a_connector_is_changed_or_left_in_its_menu() {
        let desk = Desk::new("connector-account");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        assert_eq!(ending(&rt, ":account"), None, "nobody is signed in to it");
        press(&mut rt, "customization/detail:authorize");
        let menu = ending(&rt, ":account").expect("the menu of the account");
        assert_eq!((accounts(&desk), desk.user.heard()), (vec![ConnectionState::Ready], vec![]));

        // Another one is wanted, and given up again.
        desk.user.stays.store(true, Ordering::SeqCst);
        let entries = [Message::CustomizationTestConnection, Message::ConnectorAccountChange, Message::AccountSignOut];
        let choose_only = |rt: &mut Runtime<WindowShell>, message| {
            press_only(rt, &menu);
            press_only(rt, &menu_item_key(&menu, entries.iter().position(|entry| *entry == message).unwrap()));
        };
        choose_only(&mut rt, Message::ConnectorAccountChange);
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        assert_eq!(desk.user.heard(), ["anew"], "as another client, or the service takes the account it knows");
        press(&mut rt, "customization/sign-in:cancel");
        assert_eq!((dialog(&rt), error(&rt), desk.user.heard()), (None, None, vec!["anew", "given up"]));
        assert_eq!(
            (accounts(&desk), status(&rt)),
            (vec![ConnectionState::Ready], says(Message::CustomizationStatusEnabled))
        );

        // The user leaves while another window waits for the next account: nothing comes of that any more.
        choose_only(&mut rt, Message::ConnectorAccountChange);
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        let view = Rc::clone(&host(&rt).core).borrow().extensions.view().packages[0].clone();
        let item = ItemRef { id: view.package.key.id.clone(), scope: InstallScope::Global };
        let part = view.connectors[0].entry_id.clone();
        let of = AccountOf::Package { item, part: Some(part) };
        let out = CustomizationAction::SignOutConnector(of.clone());
        let another = host(&rt).open_window(Surface::Customization).window();
        host(&rt).customization_action(another, out.clone()).unwrap();
        settle(&mut rt);
        assert_eq!(desk.user.heard()[2..], ["anew", "over", "signed out"], "one after the other");
        assert_eq!((dialog(&rt), error(&rt), accounts(&desk)), (None, None, vec![ConnectionState::Disconnected]));
        assert_eq!((ending(&rt, ":account"), status(&rt)), (None, says(Message::CustomizationWordSignIn)));

        // The next one is signed in as if there never was another.
        desk.user.stays.store(false, Ordering::SeqCst);
        press(&mut rt, "customization/detail:authorize");
        assert_eq!(
            (accounts(&desk), status(&rt)),
            (vec![ConnectionState::Ready], says(Message::CustomizationStatusEnabled))
        );
        // Or they leave there and want another account here before that is done: they have it in the end.
        host(&rt).customization_action(another, out).unwrap();
        let change = CustomizationAction::ChangeConnectorAccount(of);
        host(&rt).customization_action(rt.state.window(), change).unwrap();
        settle(&mut rt);
        assert_eq!(desk.user.heard()[5..], ["signed out", "anew"]);
        assert_eq!(
            (accounts(&desk), dialog(&rt), error(&rt), status(&rt)),
            (vec![ConnectionState::Ready], None, None, says(Message::CustomizationStatusEnabled))
        );
        // What could not be left stays, and the page says so.
        let outs = [Err(SignInFault::OutOfReach.into()), Ok(false), Ok(true)];
        desk.user.outs.lock().unwrap().extend(outs);
        let row = menu.strip_suffix(":account").unwrap();
        let about = |rt: &Runtime<WindowShell>| page(rt).component::<SettingRow>(row).unwrap().description.clone();
        let purpose = about(&rt);
        choose_in(&mut rt, &menu, Message::AccountSignOut);
        assert_eq!(failure(&rt), Some(Message::ConnectorAccountNotLeft.key()));
        assert_eq!(
            (accounts(&desk), status(&rt)),
            (vec![ConnectionState::Ready], says(Message::CustomizationStatusEnabled))
        );
        // They are out here whatever the service says. That it did not confirm it stands there until they are in again.
        for told in [Some(Message::ConnectorAccountUnconfirmed.into()), purpose.clone()] {
            choose_in(&mut rt, &menu, Message::AccountSignOut);
            assert_eq!((error(&rt), notice(&rt), accounts(&desk)), (None, None, vec![ConnectionState::Disconnected]));
            assert_eq!((status(&rt), about(&rt)), (says(Message::CustomizationWordSignIn), told));
            press(&mut rt, "customization/detail:authorize");
            assert_eq!((about(&rt), accounts(&desk)), (purpose.clone(), vec![ConnectionState::Ready]));
        }
    }

    /// Nor does it go on where the change that ends it could not be published, or for a service the package is not at
    /// any more.
    #[test]
    fn a_sign_in_that_waits_ends_once_nothing_can_come_of_it() {
        let mut elsewhere = Offer::next().of_others();
        elsewhere.definition["entries"][0]["oauth"]["serviceId"] = json!("elsewhere");
        for is_held in [true, false] {
            let desk = Desk::new(if is_held { "sign-in-ends-unpublished" } else { "sign-in-elsewhere" });
            let offer = Offer::connector(false).of_others();
            desk.web.publish(1, std::slice::from_ref(&offer));
            let mut rt = desk.start();
            install_connector(&mut rt);
            desk.web.publish(2, std::slice::from_ref(&elsewhere));
            refresh(&mut rt);
            let key = offer.key();
            let to = SignInTo::Package(key.clone(), None);
            let ask = |rt: &Runtime<WindowShell>| {
                host(rt).core.borrow_mut().extensions_inline(|host, _| host.authorization(&to, false)).unwrap()
            };
            let run = |asked: PendingSignIn| asked.run(&SignInCourse::default());
            let [finished, later] = [ask(&rt), ask(&rt)].map(|asked| run(asked).unwrap());

            desk.user.stays.store(true, Ordering::SeqCst);
            let waiting = std::thread::spawn({
                let pending = ask(&rt);
                move || run(pending).err()
            });
            let item = ItemRef { id: key.id.clone(), scope: InstallScope::Global };
            let change = if is_held {
                hold_the_list(&desk);
                CustomizationAction::ToggleEnabled { item, enabled: false }
            } else {
                CustomizationAction::Install(item)
            };
            let changed = std::time::Instant::now();
            host(&rt).customization_action(rt.state.window(), change).unwrap();
            settle(&mut rt);
            assert_eq!(waiting.join().unwrap(), Some(AuthorizationFailure::Cancelled));
            assert!(changed.elapsed() < PATIENCE, "it was waited for");
            // Nor does anything come of one the user had just finished: it is of the service they signed in with, and
            // ended with the package they finished it for, whatever that is switched to afterwards.
            let record = |rt: &Runtime<WindowShell>, granted| {
                let host = host(rt);
                let mut core = host.core.borrow_mut();
                core.extensions_inline(|host, clock| host.record_account(granted, clock.now_utc()))
            };
            let late = record(&rt, finished);
            let item = ItemRef { id: key.id.clone(), scope: InstallScope::Global };
            let on = CustomizationAction::ToggleEnabled { item, enabled: true };
            host(&rt).customization_action(rt.state.window(), on).unwrap();
            settle(&mut rt);
            let cancelled = || Err(AuthorizationFailure::Cancelled.into());
            assert_eq!([late, record(&rt, later)], [cancelled(), cancelled()]);
            assert_eq!(desk.connections(), Vec::new());
        }
    }

    /// The page offers the sign-in of a connector whose project the user did not decide about yet. What they finish then
    /// counts, whatever else changes meanwhile.
    #[test]
    fn a_sign_in_counts_that_the_user_finished_before_they_trusted_the_project() {
        let desk = Desk::new("signs-in-first");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        let (window, open) = (rt.state.window(), BTreeSet::from([rt.state.window()]));
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let project_id = ProjectId::new("a").unwrap();
        let key = PackageKey { scope: InstallScope::Project { project_id: project_id.clone() }, ..offer.key() };
        let core = Rc::clone(&host(&rt).core);
        let granted = core.borrow_mut().extensions_inline(|host, clock| {
            let step = host.request_install((window, ACCOUNT), &open, &key.id, project_at("a", &folder)).unwrap();
            let InstallStep::Fetch(fetch) = step else { panic!("it runs no code") };
            assert_eq!(host.install_files(fetch.run().unwrap().seal().unwrap(), clock.now_utc()), Ok(true));
            let to = SignInTo::Package(key.clone(), None);
            host.authorization(&to, false).unwrap().run(&SignInCourse::default()).unwrap()
        });
        install_for(&rt, LedgerScope::Global, notes_plugin());
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::NeedsConsent(Unagreed::Project)));
        core.borrow_mut().extensions_inline(|host, clock| {
            let at = clock.now_utc();
            assert_eq!(host.record_account(granted, at), Ok(()));
            host.decide_project_trust(project_id, folder, TrustDecision::Trusted, at).unwrap();
        });
        assert_eq!((desk.connections().len(), state(&rt, &key)), (1, Some(PackageRuntimeState::Active)));
    }

    /// Whatever it is that takes a connector out of use or sets it to something else: what was started of it ends at
    /// once, and nothing else does.
    #[test]
    fn what_was_started_of_a_connector_ends_as_soon_as_it_is_not_on_as_it_was() {
        let desk = Desk::new("out-of-use");
        let rt = desk.start();
        let host = host(&rt);
        let window = rt.state.window();
        let [a, b] = ["a", "b"].map(|name| CanonicalDirectory::new(format!("/tmp/cp-hub-{name}")).unwrap());
        let (of_a, of_b) = (notes_in(&rt, "a", &a, true), notes_in(&rt, "b", &b, true));
        let extensions = Arc::clone(&host.core.borrow().extensions.host);
        let start = |key: &PackageKey, folder: &CanonicalDirectory| {
            let project = (WorkspaceId::new(folder.as_str()).unwrap(), folder.clone());
            let test = extensions.lock().unwrap().connection_test(key, None, window, Some(&project)).unwrap();
            let outcome = test.run(&extensions);
            assert_eq!(extensions.lock().unwrap().record_test(outcome), Ok(Verdict::Healthy));
        };
        let ended = |count: usize, why: &str| assert_eq!(desk.launcher.ended(count), count, "{why}");
        let decide = |decision| {
            let InstallScope::Project { project_id } = of_a.scope.clone() else { panic!("a project's") };
            host.core.borrow_mut().extensions_inline(|host, clock| {
                host.decide_project_trust(project_id, a.clone(), decision, clock.now_utc()).unwrap();
            });
        };
        start(&of_a, &a);
        start(&of_b, &b);
        ended(0, "both are on");
        decide(TrustDecision::Denied);
        ended(1, "its project is not trusted any more");

        decide(TrustDecision::Trusted);
        start(&of_a, &a);
        install_for(&rt, project_at("a", &a), notes_as("notes-2"));
        ended(2, "it is another program now, for its project alone");

        hold_the_list(&desk);
        let item = ItemRef { id: of_b.id, scope: of_b.scope };
        host.customization_action(window, CustomizationAction::ToggleEnabled { item, enabled: false }).unwrap();
        host.flush_background();
        ended(3, "it is switched off, though no engine could be told");
    }

    /// A test has the connectors of a package start one after the other, and each takes its time. What is not on any
    /// more as it was when its turn comes is not started. What came up too late ends, and whoever runs it is told once
    /// more how it is now. None of it is called working.
    #[test]
    fn a_test_starts_and_finds_nothing_of_what_went_out_of_use_meanwhile() {
        #[derive(Clone, Copy, PartialEq)]
        enum When {
            TheFirstStarts,
            TheOneBeforeItEnds,
            BothAnswered,
        }
        let two = |program: &str| {
            let servers = json!({ "mcpServers": { "docs": { "command": program }, "notes": { "command": program } } });
            convert("/home/me/two.json", LocalFile::Servers(servers)).unwrap()
        };
        let id = PackageId::new(two("one").definition["id"].as_str().unwrap()).unwrap();
        let key = &PackageKey { id, scope: InstallScope::Global };
        let of = |change: &str, when, ends| {
            let desk = Desk::new(&format!("meanwhile-{}-{}", change.replace(' ', "-"), when as usize));
            let mut rt = desk.start();
            // An engine runs already.
            desk.launcher.is_replaced();
            press(&mut rt, "app/customize-packages");
            install_for(&rt, LedgerScope::Global, two("one"));
            open_installed(&mut rt);
            let host = host(&rt);
            let told = || {
                desk.clock.advance_millis(1_000);
                look(&host);
                look(&host);
                desk.launcher.turned.lock().unwrap().iter().filter(|(name, _)| name == "docs").count()
            };
            let before = told();
            let started = || desk.launcher.started.load(Ordering::SeqCst);
            let test = CustomizationAction::TestConnection {
                item: ItemRef { id: key.id.clone(), scope: key.scope.clone() },
                part: None,
            };
            let window = rt.state.window();
            if when == When::TheOneBeforeItEnds {
                host.customization_action(window, test.clone()).unwrap();
                host.flush_background();
            }

            let (extensions, launcher) = (Arc::clone(&host.core.borrow().extensions.host), Arc::clone(&desk.launcher));
            let next = (change == "updated").then(|| agreed(&rt, LedgerScope::Global, two("another")));
            let (key, at, change) = (key.clone(), desk.clock.now_utc(), change.to_owned());
            let happens = move || {
                let mut host = extensions.lock().unwrap();
                match (&*change, next) {
                    ("removed", _) => host.uninstall(&key, at).unwrap(),
                    ("switched off", _) => host.set_enabled(&key, false, at).unwrap(),
                    ("updated", Some(next)) => assert_eq!(host.install_files(next, at), Ok(true)),
                    _ => drop(launcher.is_replaced()),
                }
            };
            if when == When::BothAnswered {
                host.customization_action(window, test).unwrap();
                until(&mut rt, "they do not start", |_| started() == 2);
                // They answered long ago, and nobody has heard of it yet.
                std::thread::sleep(Duration::from_millis(400));
                happens();
            } else {
                desk.launcher.meanwhile(happens);
                host.customization_action(window, test).unwrap();
            }
            settle(&mut rt);
            let answer = (error(&rt), notice(&rt));
            let ended = desk.launcher.ended(ends);
            (started(), ended, told() - before, answer)
        };
        let gone = || (Some(CustomizationError::Domain(codepuppy_extensions::DomainError::NotInstalled).into()), None);
        let nobody_knows = || (Some(CustomizationError::Untestable.into()), None);
        let expected = [
            (("removed", When::TheFirstStarts), (1, 1, 2, gone())),
            (("switched off", When::TheFirstStarts), (1, 1, 2, nobody_knows())),
            (("updated", When::TheFirstStarts), (1, 1, 2, nobody_knows())),
            (("another engine", When::TheFirstStarts), (2, 0, 0, nobody_knows())),
            // Both ran, and both end; the first was asked to start anew by then, which it does not. So nothing of it
            // comes up that its engine had to be told of once more.
            (("removed", When::TheOneBeforeItEnds), (2, 2, 1, gone())),
            (("removed", When::BothAnswered), (2, 2, 1, gone())),
            (("updated", When::BothAnswered), (2, 2, 1, nobody_knows())),
            (("another engine", When::BothAnswered), (2, 0, 0, nobody_knows())),
        ];
        let seen = expected.iter().map(|((change, when), all)| ((*change, *when as usize), of(change, *when, all.1)));
        let seen: Vec<_> = seen.collect();
        let expected: Vec<_> =
            expected.into_iter().map(|((change, when), all)| ((change, when as usize), all)).collect();
        assert_eq!(seen, expected, "how many started and ended, how often it was told of the first, and what is said");
    }

    /// A connector may take long to start, and go out of use meanwhile. Nobody waits for it then: the window has its
    /// answer at once. What comes up after all ends, and whoever runs it is told once more how it is now.
    #[test]
    fn a_connector_that_goes_out_of_use_while_its_start_hangs_is_not_waited_for() {
        let desk = Desk::new("hangs");
        let servers = json!({ "mcpServers": { "docs": { "command": "docs" } } });
        let one = convert("/home/me/one.json", LocalFile::Servers(servers)).unwrap();
        let id = PackageId::new(one.definition["id"].as_str().unwrap()).unwrap();
        let key = PackageKey { id, scope: InstallScope::Global };
        let mut rt = desk.start();
        // An engine runs already.
        desk.launcher.is_replaced();
        press(&mut rt, "app/customize-packages");
        install_for(&rt, LedgerScope::Global, one);
        open_installed(&mut rt);
        let host = host(&rt);
        let told = || {
            desk.clock.advance_millis(1_000);
            look(&host);
            look(&host);
            desk.launcher.turned.lock().unwrap().clone()
        };
        let (comes_up, hangs) = std::sync::mpsc::channel::<()>();
        desk.launcher.meanwhile(move || _ = hangs.recv_timeout(PATIENCE));
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let window = rt.state.window();
        host.customization_action(window, CustomizationAction::TestConnection { item, part: None }).unwrap();
        until(&mut rt, "it does not start", |_| desk.launcher.started.load(Ordering::SeqCst) == 1);
        let extensions = Arc::clone(&host.core.borrow().extensions.host);
        extensions.lock().unwrap().set_enabled(&key, false, desk.clock.now_utc()).unwrap();
        until(&mut rt, "it is waited for", |rt| error(rt).is_some());
        assert_eq!((error(&rt), notice(&rt)), (Some(CustomizationError::Untestable.into()), None));

        let off = (String::from("docs"), false);
        assert_eq!(told().last(), Some(&off));
        let before = told().len();
        comes_up.send(()).unwrap();
        assert_eq!(desk.launcher.ended(1), 1);
        assert_eq!(told()[before..], [off]);
    }

    /// Another window removes a package just as work begins in a folder, and whoever runs its connector was told of that
    /// before the one that begins the work: nothing of it goes on running there.
    #[test]
    fn work_that_begins_while_a_connector_goes_off_has_it_told_how_it_is_now() {
        let desk = Desk::new("prepares");
        let rt = desk.start();
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let key = notes_in(&rt, "a", &folder, true);
        let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
        let on = || Some(extensions.lock().unwrap().launches());
        let told = || desk.launcher.on.lock().unwrap().len();
        desk.launcher.prepare_with(&folder, &on);
        assert_eq!(told(), 1);
        desk.launcher.meanwhile({
            let (extensions, at) = (Arc::clone(&extensions), desk.clock.now_utc());
            move || extensions.lock().unwrap().uninstall(&key, at).unwrap()
        });
        desk.launcher.prepare_with(&folder, &on);
        assert_eq!(told(), 0, "it runs what is removed");
    }

    /// Another window enters another key while a connector is started with the one before, and tests it at once: it is
    /// told of what runs with its own key, and what was started with the other one ends.
    #[test]
    fn a_connector_that_is_set_to_something_else_is_another_instance() {
        let desk = Desk::new("set-anew");
        let rt = desk.start();
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let key = notes_in(&rt, "a", &folder, true);
        let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
        let (window, at) = (rt.state.window(), desk.clock.now_utc());
        let project = (WorkspaceId::new(folder.as_str()).unwrap(), folder);
        let ask = {
            let (extensions, key, project) = (Arc::clone(&extensions), key.clone(), project);
            move || {
                let test = extensions.lock().unwrap().connection_test(&key, None, window, Some(&project)).unwrap();
                let outcome = test.run(&extensions);
                extensions.lock().unwrap().record_test(outcome)
            }
        };
        let (other, asked) = std::sync::mpsc::channel();
        desk.launcher.meanwhile({
            let ask = ask.clone();
            move || {
                let need = extensions.lock().unwrap().view().packages[0].options[0].key.clone();
                let typed = BTreeMap::from([(need, Redacted::new(String::from("FAKE-new")))]);
                let read = extensions.lock().unwrap().read_options(&key, &typed, at).unwrap();
                let sealed = read.seal().unwrap();
                assert_eq!(extensions.lock().unwrap().save_options(sealed, at), Ok(()));
                other.send(std::thread::spawn(ask)).unwrap();
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        let first = ask();
        let second = asked.recv_timeout(PATIENCE).unwrap().join().unwrap();
        assert_eq!((first, second), (Err(CustomizationError::Untestable), Ok(Verdict::Healthy)));
        assert_eq!(*desk.launcher.given.lock().unwrap(), [["FAKE-a"], ["FAKE-new"]]);
        assert_eq!(desk.launcher.ended(1), 1, "the first");
    }

    #[test]
    fn reclaiming_an_idle_connector_keeps_its_authorization_and_the_next_use_starts_one_instance() {
        let desk = Desk::new("idle");
        let offer = Offer::connector(true);
        let key = offer.key();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let started = || desk.launcher.started.load(Ordering::SeqCst);
        let stopped = || desk.launcher.stopped.load(Ordering::SeqCst);
        let mut rt = desk.start();
        install_connector(&mut rt);
        press(&mut rt, "customization/detail:authorize");
        assert_eq!(started(), 0, "neither an install nor a sign-in starts a connector");
        for _ in 0..2 {
            choose(&mut rt, Message::CustomizationTestConnection);
            assert_eq!((error(&rt), notice(&rt)), (None, says(Message::CustomizationConnectorHealthy)));
        }
        assert_eq!((started(), stopped()), (4, 2), "each test has both of its connectors start and answer anew");
        let authorized = desk.connections();
        let shown = status(&rt);

        desk.clock.advance_millis(IDLE_MS - 1);
        host(&rt).reclaim_idle_connectors();
        assert_eq!((state(&rt, &key), stopped()), (Some(PackageRuntimeState::Works), 2));
        desk.clock.advance_millis(2);
        let waited = std::time::Instant::now();
        while stopped() < 4 {
            assert!(waited.elapsed() < PATIENCE, "the idle instance was not reclaimed");
            // The loop of the host looks again by itself.
            desk.clock.advance_millis(1_000);
            host(&rt).poll_background();
            std::thread::sleep(Duration::from_millis(5));
        }
        settle(&mut rt);
        assert_eq!((status(&rt), desk.connections()), (shown, authorized), "it still is what it was");
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Works), "nobody uses it, and it did answer");
        assert!(rt.find("customization/detail:authorize").is_none(), "nobody has to sign in again");

        // Two ask at once: they share the one start of each.
        let window = rt.state.window();
        let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
        let asked: Vec<_> =
            (0..2).map(|_| extensions.lock().unwrap().connection_test(&key, None, window, None).unwrap()).collect();
        let asking = asked.into_iter().map(|test| {
            let extensions = Arc::clone(&extensions);
            std::thread::spawn(move || test.run(&extensions))
        });
        let asking: Vec<_> = asking.collect();
        for asking in asking {
            let outcome = asking.join().unwrap();
            assert_eq!(extensions.lock().unwrap().record_test(outcome), Ok(Verdict::Healthy));
        }
        assert_eq!((started(), stopped()), (6, 4));
        drop(rt);

        let rt = desk.start();
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Active), "nor after a restart");
    }

    /// One package brings two services that announce no sign-in: one works, the other asks for one once it is
    /// started.
    #[test]
    fn each_connector_of_a_package_is_tested_and_signed_in_to_by_itself() {
        let desk = Desk::new("two-services");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        let servers = json!({ "mcpServers": {
            "docs": { "type": "http", "url": "https://docs.example/mcp" },
            "notes": { "type": "http", "url": "https://notes.example/mcp" },
        } });
        let plugin = convert("/home/me/two.json", LocalFile::Servers(servers)).unwrap();
        host(&rt).import_plugin(rt.state.window(), plugin, InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, &format!("{CONSENT_KEY}:allow"));
        open_installed(&mut rt);
        let package = host(&rt).core.borrow().extensions.view.packages[0].package.key.id.clone();
        let package = package.as_str();
        let row = |name: &str| format!("customization/installed/all/{package}/mcp:{name}");
        let words = |rt: &Runtime<WindowShell>, name| {
            let status = page(rt).component::<StatusMark>(&format!("{}:status", row(name))).cloned();
            let ChoiceLabel::Message(word) = status.unwrap().label.unwrap() else { panic!("a word of ours") };
            word
        };
        let offers = |rt: &Runtime<WindowShell>, name: &str, button: &str| {
            page(rt).component::<Button>(&format!("{}:{button}", row(name))).is_some()
        };
        let (ready, sign_in) = (Message::CustomizationWordReady.key(), Message::CustomizationWordSignIn.key());
        let enabled = Message::CustomizationStatusEnabled.key();
        desk.launcher.ends.lock().unwrap().insert("notes", CONNECTOR_NEEDS_SIGN_IN);

        press(&mut rt, &format!("{}:test", row("docs")));
        assert_eq!(notice(&rt), says(Message::CustomizationConnectorHealthy));
        assert_eq!(desk.launcher.started.load(Ordering::SeqCst), 1, "nobody asked for the other");
        assert_eq!([words(&rt, "docs"), words(&rt, "notes")], [ready, enabled]);

        press(&mut rt, &format!("{}:test", row("notes")));
        assert_eq!(notice(&rt), says(Message::CustomizationNeedsAuth));
        assert_eq!([words(&rt, "docs"), words(&rt, "notes")], [ready, sign_in]);
        assert!(offers(&rt, "docs", "test") && offers(&rt, "notes", "authorize"));

        press(&mut rt, &format!("{}:authorize", row("notes")));
        let asked = desk.user.last.lock().unwrap().clone().unwrap();
        assert_eq!((asked.0.as_str(), asked.1.as_str()), ("mcp:notes", "https://notes.example/mcp"));
        let [connection] = &desk.connections()[..] else { panic!("one sign-in") };
        assert!(connection.record_json.contains("mcp:notes") && !connection.record_json.contains("mcp:docs"));
        assert_eq!([words(&rt, "docs"), words(&rt, "notes")], [ready, enabled]);

        // The engine's own word for what is missing reaches the row and the message.
        desk.launcher.ends.lock().unwrap().insert("notes", ConnectorFailure::ProgramMissing.code());
        choose_in(&mut rt, &format!("{}:account", row("notes")), Message::CustomizationTestConnection);
        let because = "本次测试失败：缺少启动它需要的程序";
        assert_eq!(notice(&rt).as_deref(), Some(because));
        assert_eq!([words(&rt, "docs"), words(&rt, "notes")], [ready, Message::CustomizationConnectorFailed.key()]);
        let shown = page(&rt);
        let shown = shown.component::<SettingRow>(&row("notes")).unwrap();
        assert_eq!(shown.description, Some(ChoiceLabel::Text(because.to_owned())));
        assert_eq!(status(&rt), says(Message::CustomizationConnectorFailed), "nor is the package called ready");

        // Left, it asks for a sign-in again whatever it was seen to do, though its package announces none.
        choose_in(&mut rt, &format!("{}:account", row("notes")), Message::AccountSignOut);
        assert_eq!((error(&rt), accounts(&desk)), (None, vec![ConnectionState::Disconnected]));
        assert_eq!([words(&rt, "docs"), words(&rt, "notes")], [ready, sign_in]);
        assert!(offers(&rt, "docs", "test") && offers(&rt, "notes", "authorize"));
    }

    /// The engine that asks the host in these tests.
    fn engine() -> AskingEngine {
        AskingEngine { generation: GENERATION, account_epoch: ACCOUNT, fence: None }
    }

    /// What the host answers that engine.
    fn ask(rt: &Runtime<WindowShell>, asked: SidecarInbound) -> HostReply {
        host(rt).sidecar_answers().answer(&engine(), &asked).expect("the host answers")
    }

    /// The kernel's conversion of `obra/superpowers`: a skill and an engine plugin module.
    fn superpowers() -> ConvertedPlugin {
        sample("opencode")
    }

    /// What the kernel made of a real plugin.
    fn sample(name: &str) -> ConvertedPlugin {
        let samples = json_file("codepuppy-desktop/crates/codepuppy-extensions/testdata/converted-plugins.json");
        let sample = &samples["samples"][name];
        let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
        ConvertedPlugin {
            definition: serde_json::from_slice(&bytes(&sample["definition"])).unwrap(),
            files: sample["files"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(path, file)| (path.clone(), bytes(file)))
                .collect(),
        }
    }

    fn plugin_entry(desk: &Desk, key: &PackageKey) -> Value {
        let package = desk.published_package(key).unwrap();
        let entries = package["entries"].as_array().unwrap();
        entries.iter().find(|entry| entry["entry"]["kind"] == "opencode-plugin").unwrap().clone()
    }

    fn load_request(desk: &Desk, key: &PackageKey) -> HostCodeBeginRequest {
        let entry = plugin_entry(desk, key);
        let digest = entry["hostCode"]["runtimeDigest"].as_str().unwrap();
        HostCodeBeginRequest {
            request_id: HostCodeRequestId::new("4e1c").unwrap(),
            package_id: key.id.clone(),
            scope_key: String::new(),
            entry_id: entry["entry"]["id"].as_str().unwrap().to_owned(),
            directory: CanonicalDirectory::new("/tmp/cp-hub-project").unwrap(),
            digest: HostCodeDigest::Pinned { runtime_digest: Sha256Digest::parse_prefixed(digest).unwrap() },
        }
    }

    #[test]
    fn an_imported_plugin_waits_for_consent_and_one_that_keeps_crashing_stays_out_until_let_back_in() {
        let desk = Desk::new("breaker");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        let window = rt.state.window();
        let id = superpowers().definition["id"].as_str().unwrap().to_owned();
        let key = PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global };
        let import = |rt: &mut Runtime<WindowShell>| {
            host(rt).import_plugin(window, superpowers(), InstallScope::Global).unwrap();
            settle(rt);
        };

        import(&mut rt);
        assert!(page(&rt).find("customization/consent").is_some());
        press(&mut rt, "customization/consent:deny");
        assert!(page(&rt).find("customization/consent").is_none());
        assert_eq!((state(&rt, &key), self::error(&rt)), (None, None), "a refusal installs nothing");

        import(&mut rt);
        // Agreeing covers the definition that was shown, not one that took its place.
        let other = Sha256Digest::hash_bytes(b"another definition");
        let refused = host(&rt).core.borrow().extensions.lock().allow_consent((window, ACCOUNT), &other).err();
        assert_eq!((refused, state(&rt, &key)), (Some(CustomizationError::ConsentChanged), None));
        press(&mut rt, "customization/consent:allow");
        assert_eq!((self::error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Active)));
        assert_eq!(plugin_entry(&desk, &key)["enabled"], json!(true));

        let begin = |rt: &Runtime<WindowShell>, request: &HostCodeBeginRequest| match ask(
            rt,
            SidecarInbound::HostCodeBegin(request.clone()),
        ) {
            HostReply::HostCodeBegin(reply) => reply,
            other => panic!("{other:?}"),
        };
        let load = load_request(&desk, &key);
        let swapped = HostCodeDigest::Pinned { runtime_digest: other };
        assert_eq!(
            begin(&rt, &HostCodeBeginRequest { digest: swapped, ..load.clone() }),
            HostCodeBeginReply::Refused(HostCodeError::IntegrityMismatch)
        );
        // Each time the plugin loads in a new engine, and then takes that one down with it.
        for crash in 1..=2 {
            assert!(!matches!(state(&rt, &key), Some(PackageRuntimeState::Quarantined(_))), "before crash {crash}");
            let engine = AskingEngine { generation: EngineGeneration::new(10 + crash), ..engine() };
            let answers = host(&rt).sidecar_answers();
            let admitted = answers.answer(&engine, &SidecarInbound::HostCodeBegin(load.clone()));
            let Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(attempt))) = admitted else {
                panic!("crash {crash}: {admitted:?}")
            };
            let settled = HostCodeSettleRequest {
                request_id: load.request_id.clone(),
                attempt_id: attempt.clone(),
                outcome: HostCodeOutcome::SetupComplete,
            };
            let settled = answers.answer(&engine, &SidecarInbound::HostCodeSettle(settled));
            assert_eq!(settled, Some(HostReply::HostCodeSettle(HostCodeSettleReply { ok: true })));
            answers.engine_broke(engine.generation, TripReason::SidecarUnexpectedExit);
            desk.clock.advance_millis(1_000);
            settle(&mut rt);
        }
        assert!(matches!(state(&rt, &key), Some(PackageRuntimeState::Quarantined(_))));
        assert_eq!(plugin_entry(&desk, &key)["tripped"], json!(true));
        assert_eq!(begin(&rt, &load), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
        open_installed(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationWordCrashed));

        // The same code asked for once more is the code that broke.
        import(&mut rt);
        press(&mut rt, "customization/consent:allow");
        assert_eq!(self::error(&rt), None);
        assert_eq!(plugin_entry(&desk, &key)["tripped"], json!(true), "installing it lets nothing back in");
        open_installed(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationWordCrashed));

        press(&mut rt, "customization/detail:reset");
        assert_eq!((self::error(&rt), status(&rt)), (None, says(Message::CustomizationStatusEnabled)));
        assert_eq!(plugin_entry(&desk, &key)["tripped"], json!(false));
        assert!(matches!(begin(&rt, &load), HostCodeBeginReply::Admitted(_)), "it loads again");
    }

    /// A connector is ready without a test once the engine that runs says that it is, and is said to be broken once that
    /// engine tells that something changed. What an engine said that is gone counts for nothing.
    #[test]
    fn a_connector_is_ready_once_the_engine_that_runs_says_so_and_nobody_tested_it() {
        let desk = Desk::new("listed");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        let servers = json!({ "mcpServers": { "docs": { "type": "http", "url": "https://docs.example/mcp" } } });
        let plugin = convert("/home/me/one.json", LocalFile::Servers(servers)).unwrap();
        host(&rt).import_plugin(rt.state.window(), plugin, InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, &format!("{CONSENT_KEY}:allow"));
        open_installed(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled), "no engine runs");
        let lists = |works| desk.launcher.lists.lock().unwrap().insert("docs", works);
        let changes = |rt: &mut Runtime<WindowShell>| {
            host(rt).core.borrow_mut().connectors_changed();
            settle(rt);
        };

        // An engine starts, and is asked by itself; one that still connects is asked once more a while later.
        lists(Works::Loading);
        desk.launcher.is_replaced();
        settle(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationWordApplies));
        lists(Works::Yes);
        desk.clock.advance_millis(5_000);
        settle(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationWordReady));

        lists(Works::Failed(Some(ConnectorFailure::NothingServes)));
        changes(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationConnectorFailed));
        // It says nothing of one it does not run now, which is no news of it.
        lists(Works::Unseen);
        changes(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationConnectorFailed));

        desk.launcher.is_replaced();
        settle(&mut rt);
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled));
        assert_eq!(desk.launcher.started.load(Ordering::SeqCst), 0, "nobody tested it");
    }

    /// The code of a plugin works once the engine that runs has loaded it, as it is installed now. An engine of an
    /// automation, or one that was there before, says nothing about that one.
    #[test]
    fn the_code_of_a_plugin_works_once_the_engine_that_runs_has_loaded_it() {
        let desk = Desk::new("generations");
        let mut rt = desk.start();
        let window = rt.state.window();
        press(&mut rt, "app/customize-packages");
        host(&rt).import_plugin(window, superpowers(), InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, "customization/consent:allow");
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let key = &PackageKey { id, scope: InstallScope::Global };
        let present = desk.launcher.is_replaced();
        let load = load_request(&desk, key);
        let loads = |rt: &mut Runtime<WindowShell>, generation: EngineGeneration| {
            let answers = host(rt).sidecar_answers();
            let engine = AskingEngine { generation, ..engine() };
            let admitted = answers.answer(&engine, &SidecarInbound::HostCodeBegin(load.clone()));
            let Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(attempt_id))) = admitted else {
                panic!("{admitted:?}")
            };
            let settled = HostCodeSettleRequest {
                request_id: load.request_id.clone(),
                attempt_id,
                outcome: HostCodeOutcome::SetupComplete,
            };
            answers.answer(&engine, &SidecarInbound::HostCodeSettle(settled)).unwrap();
            // Its next load is another one.
            desk.clock.advance_millis(1);
            settle(rt);
            state(rt, key)
        };
        settle(&mut rt);
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::Active));
        let automation = EngineGeneration::new(present.get() + 100);
        assert_eq!(
            loads(&mut rt, automation),
            Some(PackageRuntimeState::Active),
            "it is not the one the user works with"
        );
        desk.reads_the_list(&rt, present);
        assert_eq!(loads(&mut rt, present), Some(PackageRuntimeState::Works));
        assert_eq!(loads(&mut rt, automation), Some(PackageRuntimeState::Works), "nor does it take that back");

        let next = desk.launcher.is_replaced();
        settle(&mut rt);
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::Active), "the one that loaded it is gone");
        // The next one finds other files than those the user agreed to, and goes on without them.
        let swapped = HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"other files") };
        let begin = SidecarInbound::HostCodeBegin(HostCodeBeginRequest { digest: swapped, ..load.clone() });
        let refused = host(&rt).sidecar_answers().answer(&AskingEngine { generation: next, ..engine() }, &begin);
        let because = HostCodeBeginReply::Refused(HostCodeError::IntegrityMismatch);
        assert_eq!(refused, Some(HostReply::HostCodeBegin(because)));
        settle(&mut rt);
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::NotLoaded));
        desk.reads_the_list(&rt, next);
        assert_eq!(loads(&mut rt, next), Some(PackageRuntimeState::Works));
    }

    /// An engine says with each sign of life which published list of the packages it goes by and which plugins it did
    /// not run. One that started while a package changed may have read the list before, however late it runs.
    #[test]
    fn the_page_of_a_package_goes_by_what_the_engine_says_with_its_signs_of_life() {
        let desk = Desk::new("signs-of-life");
        let mut rt = desk.start();
        let window = rt.state.window();
        press(&mut rt, "app/customize-packages");
        host(&rt).import_plugin(window, superpowers(), InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, "customization/consent:allow");
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let key = &PackageKey { id, scope: InstallScope::Global };
        desk.runs_engine(&rt);
        let load = load_request(&desk, key);
        let list = desk.published()["revision"].as_u64().unwrap();
        let shows = |rt: &mut Runtime<WindowShell>, list: Option<u64>, not_run: &[PluginRefusal]| {
            desk.launcher.engine.lock().unwrap().as_ref().unwrap().keeps_saying(list, not_run);
            settle(rt);
            state(rt, key)
        };
        let refused = PluginRefusal {
            package_id: key.id.clone(),
            scope_key: String::new(),
            entry_id: load.entry_id.clone(),
            directory: "/projects/one".to_owned(),
            code: HostCodeError::IntegrityMismatch,
        };
        let in_it = std::slice::from_ref(&refused);
        assert_eq!(shows(&mut rt, Some(list), in_it), Some(PackageRuntimeState::NotLoaded));
        assert_eq!(shows(&mut rt, Some(list), &[]), Some(PackageRuntimeState::Active), "nobody said that it runs");

        let answers = host(&rt).sidecar_answers();
        let engine = AskingEngine { generation: desk.launcher.present().unwrap(), ..engine() };
        let admitted = answers.answer(&engine, &SidecarInbound::HostCodeBegin(load.clone()));
        let Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(attempt_id))) = admitted else {
            panic!("{admitted:?}")
        };
        let (request_id, outcome) = (load.request_id.clone(), HostCodeOutcome::SetupComplete);
        let settled = HostCodeSettleRequest { request_id, attempt_id, outcome };
        answers.answer(&engine, &SidecarInbound::HostCodeSettle(settled)).unwrap();

        assert_eq!(shows(&mut rt, Some(list - 1), &[]), Some(PackageRuntimeState::Active), "it read what was before");
        assert_eq!(shows(&mut rt, Some(list), &[]), Some(PackageRuntimeState::Works));
        assert_eq!(shows(&mut rt, None, &[]), Some(PackageRuntimeState::Active), "it can read none any more");
        // Said before that load, and taken in after it: the next sign of life puts it right.
        assert_eq!(shows(&mut rt, Some(list), in_it), Some(PackageRuntimeState::NotLoaded));

        // While somebody else is at the packages, the thread that reads the engine's pipe does not wait for them, and
        // what was said meanwhile is told with a later sign of life.
        let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
        let is_busy = extensions.lock().unwrap();
        let (says, said) = std::sync::mpsc::channel();
        let launcher = Arc::clone(&desk.launcher);
        std::thread::spawn(move || {
            for list in [list + 1, list + 2] {
                launcher.engine.lock().unwrap().as_ref().unwrap().says(Some(list), &[]);
            }
            says.send(()).ok();
        });
        assert_eq!(said.recv_timeout(PATIENCE), Ok(()), "it waits");
        drop(is_busy);
        assert_eq!(shows(&mut rt, Some(list + 2), &[]), Some(PackageRuntimeState::Works), "off the list, it runs");
    }

    /// Installed for everybody and for one project it is two packages. What the code of one did is not held against
    /// the other, to let it run again switches nothing else on, and an update of the other lets it off nothing.
    #[test]
    fn what_the_code_of_a_package_did_is_held_against_it_where_it_is_installed_and_nowhere_else() {
        let desk = Desk::new("two-copies");
        let mut rt = desk.start();
        let host = host(&rt);
        let window = rt.state.window();
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let folder = CanonicalDirectory::new("/tmp/cp-hub-project").unwrap();
        let project = project_at("a", &folder);
        let [everywhere, here] = [LedgerScope::Global, project.clone()]
            .map(|scope| ItemRef { id: id.clone(), scope: scope.install_scope() });
        install_for(&rt, LedgerScope::Global, superpowers());
        install_for(&rt, project.clone(), superpowers());
        host.core.borrow_mut().extensions_inline(|host, clock| {
            let now = clock.now_utc();
            host.decide_project_trust(ProjectId::new("a").unwrap(), folder.clone(), TrustDecision::Trusted, now)
                .unwrap();
        });
        let act = |rt: &mut Runtime<WindowShell>, action| {
            host.customization_action(window, action).unwrap();
            settle(rt);
        };
        // It takes the engine down while that loads it, which counts at once.
        let break_it = |rt: &mut Runtime<WindowShell>, generation| {
            let key = PackageKey { id: everywhere.id.clone(), scope: everywhere.scope.clone() };
            let load = SidecarInbound::HostCodeBegin(load_request(&desk, &key));
            let engine = AskingEngine { generation: EngineGeneration::new(generation), ..engine() };
            let answers = host.sidecar_answers();
            let admitted = answers.answer(&engine, &load);
            assert!(
                matches!(admitted, Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(_)))),
                "{admitted:?}"
            );
            answers.engine_broke(engine.generation, TripReason::SidecarUnexpectedExit);
            settle(rt);
        };
        let stand = || {
            [&everywhere, &here].map(|item| match host.package_state(&item.id, &item.scope) {
                Some(PackageRuntimeState::Quarantined(_)) => "held back",
                Some(PackageRuntimeState::Active) => "on",
                Some(PackageRuntimeState::Disabled) => "off",
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(stand(), ["on", "on"]);
        break_it(&mut rt, 11);
        let broken = stand();
        act(&mut rt, CustomizationAction::ToggleEnabled { item: here.clone(), enabled: false });
        act(&mut rt, CustomizationAction::ResetQuarantine(everywhere.clone()));
        let back_in = stand();
        act(&mut rt, CustomizationAction::ToggleEnabled { item: here.clone(), enabled: true });
        break_it(&mut rt, 12);
        let mut next = superpowers();
        next.definition["version"] = json!("99.0.0");
        install_for(&rt, project, next);
        assert_eq!([broken, back_in, stand()], [["held back", "on"], ["on", "off"], ["held back", "on"]]);
    }

    /// Who updates a plugin that breaks the engine gets the new version, although the old one breaks it once more
    /// before another engine starts.
    #[test]
    fn a_new_version_is_not_held_back_for_what_the_old_one_does_until_the_engine_has_it() {
        let desk = Desk::new("replaced-breaks");
        let mut rt = desk.start();
        install_for(&rt, LedgerScope::Global, superpowers());
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let key = PackageKey { id, scope: InstallScope::Global };
        let load = SidecarInbound::HostCodeBegin(load_request(&desk, &key));
        let answers = host(&rt).sidecar_answers();
        let admitted = answers.answer(&engine(), &load);
        assert!(matches!(admitted, Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(_)))), "{admitted:?}");
        let mut next = superpowers();
        next.definition["version"] = json!("99.0.0");
        install_for(&rt, LedgerScope::Global, next);
        answers.engine_broke(GENERATION, TripReason::SidecarUnexpectedExit);
        settle(&mut rt);
        assert_eq!((state(&rt, &key), generation(&desk, &key)), (Some(PackageRuntimeState::Active), Some(2)));
        assert_eq!(plugin_entry(&desk, &key)["tripped"], json!(false));
    }

    /// Nor is it after a start that finds the old version still under way: the application ended before its engine did.
    /// It is all the same whether the new one took its place or came after the user had removed the old one, which the
    /// engine then hears.
    #[test]
    fn a_new_version_is_not_held_back_for_what_the_old_one_had_under_way_when_the_app_ended() {
        for (is_removed, installed) in [(false, 2), (true, 1)] {
            let desk = Desk::new(&format!("replaced-and-ended-{is_removed}"));
            let rt = desk.start();
            install_for(&rt, LedgerScope::Global, superpowers());
            let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
            let key = PackageKey { id, scope: InstallScope::Global };
            let load = load_request(&desk, &key);
            let answers = host(&rt).sidecar_answers();
            let admitted = answers.answer(&engine(), &SidecarInbound::HostCodeBegin(load.clone()));
            let Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(attempt_id))) = admitted else {
                panic!("{admitted:?}")
            };
            if is_removed {
                let remove = |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.uninstall(&key, clock.now_utc());
                host(&rt).core.borrow_mut().extensions_inline(remove).unwrap();
            }
            let mut next = superpowers();
            next.definition["version"] = json!("99.0.0");
            install_for(&rt, LedgerScope::Global, next);
            let (request_id, outcome) = (load.request_id, HostCodeOutcome::SetupComplete);
            let settled = SidecarInbound::HostCodeSettle(HostCodeSettleRequest { request_id, attempt_id, outcome });
            let ok = !is_removed;
            assert_eq!(
                answers.answer(&engine(), &settled),
                Some(HostReply::HostCodeSettle(HostCodeSettleReply { ok }))
            );
            drop(rt);
            let rt = desk.start();
            let stands = (state(&rt, &key), generation(&desk, &key));
            assert_eq!(stands, (Some(PackageRuntimeState::Active), Some(installed)), "{is_removed}");
        }
    }

    /// A package may be gone by the time the ledger is told what its code did. That is nobody's then, and what another
    /// did in the same engine is kept all the same.
    #[test]
    fn what_a_package_did_that_is_gone_keeps_nothing_of_the_others_from_the_ledger() {
        for gone in [0, 1] {
            let desk = Desk::new(&format!("gone-and-broken-{gone}"));
            let rt = desk.start();
            let mut other = superpowers();
            other.definition["id"] = json!("claude-code:other");
            let keys = [superpowers(), other].map(|plugin| {
                let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
                install_for(&rt, LedgerScope::Global, plugin);
                PackageKey { id, scope: InstallScope::Global }
            });
            let answers = host(&rt).sidecar_answers();
            for key in &keys {
                let load = SidecarInbound::HostCodeBegin(load_request(&desk, key));
                let admitted = answers.answer(&engine(), &load);
                assert!(matches!(admitted, Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(_)))));
            }
            let (ledger, at) = (desk.ledger(), desk.clock.now_utc());
            ledger.recover_incomplete_transactions(at).unwrap();
            ledger.uninstall_package_tx(&keys[gone], at).unwrap();
            answers.engine_broke(GENERATION, TripReason::SidecarUnexpectedExit);
            let held = desk.ledger().load_quarantined_packages().unwrap();
            let held: Vec<_> = held.into_iter().map(|row| row.package).collect();
            assert_eq!(held, [keys[1 - gone].clone()], "{gone} is gone");
            let looks = |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.look_at_code(None, clock);
            assert_eq!(host(&rt).core.borrow_mut().extensions_inline(looks), None, "nothing is left to record");
        }
    }

    /// What the user has to do for a package is a problem in the title bar of every page (`problems.ts`); its button
    /// does it where it can, on the page of the package where that says how it goes.
    #[test]
    fn a_package_that_waits_for_a_sign_in_is_a_problem_whose_button_signs_in() {
        let desk = Desk::new("problem");
        let offer = Offer::connector(false);
        let key = offer.key();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        let listed = |rt: &Runtime<WindowShell>| {
            let host = host(rt);
            let core = host.core.borrow();
            let state = core.windows.get(&rt.state.window()).unwrap();
            let words = codepuppy_ui::I18nCatalog::new(state.summary.locale);
            let problems = core.problem_views(state).into_iter();
            let title = words.filled(Message::ProblemNeedsSignIn, "音视频理解");
            problems.map(|problem| (problem.title == title, problem.action)).collect::<Vec<_>>()
        };
        assert_eq!(listed(&rt), []);
        install_connector(&mut rt);
        assert_eq!(listed(&rt), [(true, Message::ProblemSignIn)]);
        choose(&mut rt, Message::CustomizationTurnOn);
        assert_eq!((state(&rt, &key), listed(&rt)), (Some(PackageRuntimeState::Disabled), Vec::new()), "it is off");
        choose(&mut rt, Message::CustomizationTurnOn);

        host(&rt).set_surface(rt.state.window(), Surface::Conversation);
        settle(&mut rt);
        press(&mut rt, PROBLEMS_KEY);
        press(&mut rt, "app/problems-list/app/package/all/package:video-solve");
        assert_eq!((error(&rt), desk.user.asked.load(Ordering::SeqCst)), (None, 1));
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled), "on its own page");
        assert_eq!(listed(&rt), []);
        assert!(rt.find(PROBLEMS_KEY).is_none());
    }

    #[test]
    fn a_project_package_and_the_projects_own_settings_wait_for_the_users_trust() {
        let desk = Desk::new("trust");
        desk.has_a_folder();
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        let window = rt.state.window();
        let (project, _, directory) = host(&rt).core.borrow().chat_project(window).unwrap();
        let scope = InstallScope::Project { project_id: project };
        host(&rt).import_plugin(window, superpowers(), scope.clone()).unwrap();
        settle(&mut rt);
        press(&mut rt, "customization/consent:allow");
        open_installed(&mut rt);
        assert_eq!((self::error(&rt), status(&rt)), (None, says(Message::CustomizationWordConfirm)));
        desk.runs_engine(&rt);
        let decided = || desk.published()["projectTrust"].clone();
        let loads = || desk.launcher.loads.lock().unwrap().len();
        assert_eq!((decided(), loads()), (json!([]), 0));

        press(&mut rt, "customization/project-trust-allow");
        // The engine that runs has the code of the plugin only with its next start.
        assert_eq!((self::error(&rt), status(&rt)), (None, says(Message::CustomizationWordApplies)));
        let decided = decided();
        let [only] = &decided.as_array().unwrap()[..] else { panic!("only this project: {decided}") };
        assert_eq!((&only["projectPath"], &only["decision"]), (&json!(directory.as_str()), &json!("trusted")));
        assert_eq!(loads(), 1);
    }

    /// The window comes into another folder, which brings a package along as well, before the press on the banner of
    /// the first reaches the host. Nobody was asked about that folder, and nobody trusts it.
    #[test]
    fn a_yes_to_the_banner_of_one_folder_trusts_no_other() {
        let desk = Desk::new("trust-elsewhere");
        let mut rt = desk.start();
        let window = rt.state.window();
        let first = host(&rt).chat(window).unwrap().directory;
        let other = Path::new(first.as_str()).join("another");
        write_durable(&other.join("a.md"), b"a", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        let open = |rt: &Runtime<WindowShell>, path: &str| {
            let opens = feature_workspace::FeatureAction::OpenDirectory { path: path.to_owned() };
            host(rt).workspace_action(window, opens).unwrap();
            host(rt).flush_background();
            assert!(host(rt).chat(window).unwrap().directory.as_str().ends_with(path));
        };
        for folder in [other.to_str().unwrap(), first.as_str()] {
            open(&rt, folder);
            settle(&mut rt);
            let (project, ..) = host(&rt).core.borrow().chat_project(window).unwrap();
            press(&mut rt, "app/customize-packages");
            host(&rt).import_plugin(window, superpowers(), InstallScope::Project { project_id: project }).unwrap();
            settle(&mut rt);
            press(&mut rt, "customization/consent:allow");
        }
        open_installed(&mut rt);
        desk.runs_engine(&rt);
        settle(&mut rt);
        open(&rt, other.to_str().unwrap());

        press(&mut rt, "customization/project-trust-allow");
        assert_eq!((self::error(&rt), desk.published()["projectTrust"].clone()), (None, json!([])));
        press(&mut rt, "customization/project-trust-allow");
        let decided = desk.published()["projectTrust"].clone();
        assert!(decided[0]["projectPath"].as_str().unwrap().ends_with("another"), "now it is asked about: {decided}");
    }

    /// An engine that runs is asked to take up a project's own settings when the user allowed them, and nothing when
    /// they did not: it has none of them.
    #[test]
    fn an_engine_that_runs_takes_up_a_project_once_the_user_allowed_it() {
        let desk = Desk::new("trusted-anew");
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        let loads = || desk.launcher.loads.lock().unwrap().len();
        let decide = |rt: &Runtime<WindowShell>, folder: &str, decision| {
            let path = CanonicalDirectory::new(folder).unwrap();
            let project = ProjectId::new(Sha256Digest::hash_bytes(folder.as_bytes()).to_hex()).unwrap();
            let decide = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
                host.decide_project_trust(project, path, decision, clock.now_utc())
            };
            host(rt).core.borrow_mut().extensions_inline(decide).unwrap();
        };
        decide(&rt, "/tmp/cp-hub-words", TrustDecision::Denied);
        assert_eq!(loads(), 0);
        decide(&rt, "/tmp/cp-hub-programs", TrustDecision::Trusted);
        assert_eq!(loads(), 1);
        decide(&rt, "/tmp/cp-hub-programs", TrustDecision::Trusted);
        assert_eq!(loads(), 1, "that is nothing new");
        decide(&rt, "/tmp/cp-hub-programs", TrustDecision::Denied);
        assert_eq!(loads(), 2, "it may not keep what is no longer allowed");
        settle(&mut rt);
    }

    #[test]
    fn the_engine_reads_the_same_packages_and_states_as_the_page() {
        let desk = Desk::new("sidecar");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let published = format!("{ORIGIN}/catalog/v2/channels/stable.json");
        desk.web.stall(Some(published.clone()));
        let mut rt = desk.start();
        let directory = String::from("/tmp/cp-hub-project");
        let rows = |rt: &Runtime<WindowShell>| {
            let request = HubViewRequest { directory: directory.clone(), session_id: None, agent: None, query: None };
            let HostReply::HubView(HubViewReply::View { view }) = ask(rt, SidecarInbound::HubView(request)) else {
                panic!("no view")
            };
            let rows = view.rows.into_iter().map(|row| (row.display_name, row.installed, row.enabled));
            (rows.collect::<Vec<_>>(), view.warnings.len())
        };
        let items = |rt: &Runtime<WindowShell>| {
            let request = HubStatusRequest { directory: directory.clone(), package_id: None, kind: None };
            let HostReply::HubStatus(HubStatusReply::Items { items }) = ask(rt, SidecarInbound::HubStatus(request))
            else {
                panic!("no items")
            };
            items.into_iter().map(|item| (item.state, item.actions)).collect::<Vec<_>>()
        };
        let name = String::from("音视频理解");
        until(&mut rt, "the open page asks for the catalog", |_| desk.web.times(&published) > 0);
        assert_eq!((rows(&rt), items(&rt)), ((Vec::new(), 1), Vec::new()), "the catalog was not refreshed yet");
        desk.web.stall(None);
        press(&mut rt, "app/customize-connectors");
        refresh(&mut rt);
        assert_eq!(rows(&rt), (vec![(name.clone(), false, false)], 0));
        install_first(&mut rt);
        assert_eq!(rows(&rt), (vec![(name, true, true)], 0));
        assert_eq!(items(&rt), [(String::from("needs_auth"), vec![String::from("authorize")])]);
        open_installed(&mut rt);
        press(&mut rt, "customization/detail:authorize");
        let authorized = items(&rt);
        assert_ne!(authorized[0].0, "needs_auth");
    }

    /// A start opens the ledger only after its first frame. An engine that runs before that is not
    /// told that nothing is installed.
    #[test]
    fn an_engine_that_asks_before_the_ledger_is_open_is_answered_from_it() {
        let desk = Desk::new("asks-first");
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let shown = state(&rt, &offer.key());
        assert!(shown.is_some());
        drop(rt);

        let host = desk.staged();
        let known = || host.package_state(&offer.key().id, &offer.key().scope);
        assert_eq!(known(), None, "the ledger is still closed");

        let request = HubStatusRequest { directory: String::from("/tmp/cp-hub-project"), package_id: None, kind: None };
        let answered = host.sidecar_answers().answer(&engine(), &SidecarInbound::HubStatus(request));
        let Some(HostReply::HubStatus(HubStatusReply::Items { items })) = answered else { panic!("{answered:?}") };
        assert_eq!(items.len(), 1);

        // The start itself goes on as if nobody had asked.
        let _rt = goes_on(&host);
        assert_eq!(known(), shown);
    }

    /// The connector `docs` of a file of another tool: a service that waits for no sign-in.
    fn docs_plugin() -> ConvertedPlugin {
        docs_at("https://docs.example/mcp")
    }

    /// [`docs_plugin`] with the service at `address`.
    fn docs_at(address: &str) -> ConvertedPlugin {
        let servers = json!({ "mcpServers": { "docs": { "type": "http", "url": address } } });
        convert("/home/me/docs.json", LocalFile::Servers(servers)).unwrap()
    }

    /// Where connectors download from in an application that speaks Chinese.
    const IN_CHINA: [&str; 4] = [
        "https://pypi.tuna.tsinghua.edu.cn/simple",
        "https://pypi.tuna.tsinghua.edu.cn/simple",
        "https://registry.npmmirror.com",
        "https://cdn.npmmirror.com",
    ];

    /// `SPEC-tool-network-egress` AC-02: which services are reached without a question follows what is on, whoever
    /// changed that. A clear of all data leaves none, and a start has those the ledger says, whether it opens that
    /// before or after it is connected. What downloads its packages goes where the application told it to, by the
    /// language that started in.
    #[test]
    fn what_is_reached_without_a_question_is_what_is_on_after_a_clear_and_after_a_start() {
        let desk = Desk::new("reached");
        let serves = || desk.launcher.serves.lock().unwrap().clone();
        let rt = desk.start();
        install_for(&rt, LedgerScope::Global, docs_plugin());
        let docs = vec![String::from("https://docs.example/mcp")];
        assert_eq!(serves(), docs);
        drop(rt);
        let started = [Desk::start, Desk::start_staged].map(|start| {
            desk.launcher.serves.lock().unwrap().clear();
            drop(start(&desk));
            serves()
        });

        let mut rt = desk.start();
        install_for(&rt, LedgerScope::Global, notes_plugin());
        let there = [&["https://docs.example/mcp"], &IN_CHINA[..]].concat();
        let with_notes: Vec<String> = there.into_iter().map(str::to_owned).collect();
        let are_told = |rt: &Runtime<WindowShell>| {
            let launches = host(rt).core.borrow().extensions.lock().launches();
            launches.iter().any(|launch| launch.mirrors.is_some())
        };
        assert_eq!((serves(), are_told(&rt)), (with_notes.clone(), true));
        host(&rt).settings_action(rt.state.window(), SettingsAction::SetLanguage(Locale::EnUs)).unwrap();
        settle(&mut rt);
        assert_eq!(serves(), with_notes, "a connector that runs goes on as it is");
        drop(rt);
        let mut rt = desk.start();
        assert_eq!((serves(), are_told(&rt)), (docs.clone(), false), "the next start is in English");
        host(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
        until(&mut rt, "the clear", |rt| matches!(host(rt).clear_phase(), ClearPhase::Completed { .. }));
        assert_eq!((started, serves()), ([docs.clone(), docs], Vec::new()));

        // A key in its address says nothing about where the service is, and is told to nobody.
        let mut rt = desk.start();
        install_for(&rt, LedgerScope::Global, docs_at("https://docs.example/mcp?tavilyApiKey=tvly-0123456789"));
        settle(&mut rt);
        assert_eq!(serves(), ["https://docs.example/mcp?tavilyApiKey="]);
    }

    // ── what engines ask the user for ───────────────────────────────────────────────────────────

    /// `HubInstallRequest` as `requestHubInstall` of `packages/ext/src/hub-bridge.ts` sends it, under a name no other has.
    fn install_request(id: &str, scope: &str, directory: &str) -> Box<HubInstallRequest> {
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let request = json!({
            "requestId": format!("install_{:04}", ASKED.fetch_add(1, Ordering::SeqCst)),
            "directory": directory, "sessionID": "ses_1", "agent": "build",
            "ref": { "kind": "id", "id": id }, "scope": scope,
        });
        serde_json::from_value(request).unwrap()
    }

    /// The engine asks for `request`, which is taken on at once. Comes back with the name it goes by.
    fn ask_in_chat(rt: &Runtime<WindowShell>, request: Box<HubInstallRequest>) -> String {
        let asked = request.request_id.clone();
        let taken_on = HostReply::HubInstall(HubInstallReply::ACCEPTED);
        assert_eq!(ask(rt, SidecarInbound::HubInstall(request)), taken_on);
        asked
    }

    /// The same for one the user allowed on no card: the page asks about it.
    fn ask_to_install(rt: &mut Runtime<WindowShell>, request: Box<HubInstallRequest>) -> String {
        let asked = ask_in_chat(rt, request);
        until(rt, "nobody asks the user", |rt| page(rt).find("customization/request").is_some());
        asked
    }

    /// How an install stands by what the tool reads of it: the stage, or why nothing came of it.
    fn standing(told: HostReply) -> String {
        let HostReply::HubRequest(HubRequestReply::Known { record: Some(record) }) = told else {
            return String::from("unknown");
        };
        let told = serde_json::to_value(record).unwrap();
        let outcome = &told["outcome"];
        let was_there = outcome["alreadyInstalled"] == json!(true);
        let word = outcome["code"].as_str().or(told["stage"].as_str().filter(|_| !was_there));
        word.unwrap_or("was there").to_owned()
    }

    /// What became of the install the engine asked for as `asked`.
    fn became(rt: &Runtime<WindowShell>, asked: &str) -> String {
        standing(ask(rt, SidecarInbound::HubRequest(HubRequestQuery { request_id: asked.to_owned() })))
    }

    /// What becomes of `request` of an engine of `account` at once, which the user allowed on no card.
    fn asks(packages: &mut ExtensionsHost, request: &HubInstallRequest, account: AccountEpoch) -> String {
        packages.request_from_chat(request, account, &Mutex::default(), "zh", false).unwrap();
        stands(packages, request, account)
    }

    fn stands(packages: &ExtensionsHost, request: &HubInstallRequest, account: AccountEpoch) -> String {
        let query = HubRequestQuery { request_id: request.request_id.clone() };
        standing(HostReply::HubRequest(packages.hub_request(&query, account)))
    }

    /// Whether anything at all was put on record for `key`.
    fn on_record(desk: &Desk, key: &PackageKey) -> bool {
        let ledger = PackagesDb::open_existing(&desk.compose().layout, Arc::new(PlatformWriteHardening)).unwrap();
        ledger.is_some_and(|ledger| ledger.installed_packages().unwrap().iter().any(|package| &package.key == key))
    }

    /// `chat-install-main-owned`: what an engine says installs nothing. One it asks for that the user allowed on no card
    /// here waits for them on the page, and the tool hears so instead of waiting along.
    #[test]
    fn an_install_no_card_was_allowed_for_is_on_record_only_after_the_user_confirmed_it_on_the_page() {
        let desk = Desk::new("chat-install");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        press(&mut rt, "app/customize-connectors");
        let unknown = ask_in_chat(&rt, install_request("package:unknown", "all-projects", "/tmp/cp-hub-project"));
        assert_eq!(became(&rt, &unknown), "unknown-id");

        // Declined: nothing was written.
        let asked = ask_to_install(&mut rt, everywhere());
        assert_eq!(became(&rt, &asked), "consent-required");
        assert!(!on_record(&desk, &key) && !desk.tree(&offer.definition).exists());
        press(&mut rt, "customization/request:deny");
        assert_eq!(became(&rt, &asked), "consent-required");
        assert_eq!((error(&rt), state(&rt, &key)), (None, None));
        assert!(page(&rt).find("customization/request").is_none() && !on_record(&desk, &key));

        // Confirmed: files, rows and snapshot are there before the engine hears of it.
        let asked = ask_to_install(&mut rt, everywhere());
        assert!(!on_record(&desk, &key));
        press(&mut rt, "customization/request:allow");
        assert_eq!(became(&rt, &asked), "committed");
        assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn))));
        assert!(on_record(&desk, &key) && desk.published_package(&key).is_some());
        assert!(page(&rt).find("customization/request").is_none());
        let again = ask_in_chat(&rt, everywhere());
        assert_eq!((became(&rt, &again), became(&rt, "install_other")), ("was there".into(), "unknown".into()));
    }

    /// What the tool of the assistant is told that asks why something does not work.
    fn diagnosis(rt: &Runtime<WindowShell>) -> Value {
        let everywhere = SidecarInbound::HubDiagnostics(HubDiagnosticsRequest { directory: None });
        let HostReply::HubDiagnostics(told) = ask(rt, everywhere) else { panic!() };
        serde_json::to_value(told).unwrap()["report"].take()
    }

    /// The chat of a window whose engine `engine` runs, and which nobody showed the packages in.
    fn chat_of(desk: &Desk, engine: &CountingIdleEngine) -> Runtime<WindowShell> {
        let nothing = ForeignSourceEnv::isolated(desk.root.join("home"), BTreeMap::new());
        let folder = Path::new("/tmp/cp-hub-project");
        let mut rt = desk.start_with_foreign_and_engine(folder, nothing, Some(Arc::new(engine.clone())));
        let (host, window) = (host(&rt), rt.state.window());
        let runs = host.core.borrow().server.engine().cloned().unwrap();
        let demand = crate::composition::engine::EngineDemand::user("test");
        runs.give_back(runs.request_blocking(LeaseOwner::Application, demand).unwrap());
        let of_the_extension = ["codepuppy_hub_install", "codepuppy_hub_create"].map(String::from).into();
        host.set_trusted_tool_bindings(TrustedBindingSet::of(OwnTools { of_the_extension, ..OwnTools::default() }));
        host.set_surface(window, Surface::Conversation);
        host.open_chat_session(window, Some(SessionId::new("ses_1").unwrap())).unwrap();
        settle(&mut rt);
        rt
    }

    /// The engine of `rt` asks the user whether `args` may be installed, as the gate of the extension does it for the
    /// tool (`confirm` of `packages/ext/src/policy/gate.ts` for `askInstall` of `packages/ext/src/hub-tools.ts`).
    fn asks_on_a_card(rt: &mut Runtime<WindowShell>, engine: &CountingIdleEngine, request: &str, args: Value) {
        let is_listed = args["id"].is_string();
        let canonical = if is_listed { "plugin::codepuppy_hub_install" } else { "plugin::codepuppy_hub_create" };
        let folder = "/tmp/cp-hub-project";
        let policy = json!({ "directory": folder, "canonical": canonical, "askedBy": "install" });
        engine.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(EngineApproval {
            request: ApprovalRequestId::new(request).unwrap(),
            session: SessionId::new("ses_1").unwrap(),
            fence: host(rt).core.borrow().fence(),
            directory: Ok(CanonicalDirectory::new(folder).unwrap()),
            action: canonical.to_owned(),
            resources: vec![format!("call:{request}")],
            save: Vec::new(),
            source: None,
            metadata: json!({ "args": args, "authority": { "kind": "not-asserted" }, "policy": policy }),
            message: None,
        }));
        until(rt, "no card asks the user", |rt| page(rt).find("conversation/approval").is_some());
    }

    const INSTALL_CARD: &str = "conversation/item-tool:call_1:extension";

    /// The call of the tool that installs, in the chat of `rt`: how far it came, and the name the install goes by, as
    /// `codepuppy_engine` reads it off what the tool notes.
    fn notes(rt: &mut Runtime<WindowShell>, seq: u64, stage: InstallStage, request: Option<&str>) {
        let install = InstallCall {
            name: String::from("音视频理解"),
            source: Some(String::from("catalog")),
            request: request.map(str::to_owned),
            package: None,
            is_for_project: true,
            stage,
        };
        notes_of(rt, seq, "codepuppy_hub_install", install);
    }

    fn notes_of(rt: &mut Runtime<WindowShell>, seq: u64, tool: &str, install: InstallCall) {
        let is_over =
            matches!(install.stage, InstallStage::Committed | InstallStage::Declined | InstallStage::Failed(_));
        let evidence_digest = Sha256Digest::from_bytes([7; 32]);
        let tool = ReportedToolCall {
            canonical_id: CanonicalToolId::new(format!("plugin:%2Fserver.js:{tool}")).unwrap(),
            origin: ToolOrigin::Plugin,
            claimed_authority: ToolAuthority::CodepuppyBundled {
                binding_id: String::from("plugin:codepuppy-ext"),
                evidence_digest,
            },
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: if is_over { ToolCallStatus::Completed } else { ToolCallStatus::Running },
            title: tool.replacen('_', ":", 1),
            summary: String::new(),
            facts: CallFacts { install: Some(Box::new(install)), ..CallFacts::default() },
        };
        let event = TimelineEvent::PartUpserted {
            message_id: MessageId::new("msg_1").unwrap(),
            part_id: PartId::new("tool:call_1").unwrap(),
            part: PartPayload::ToolCall(Box::new(tool)),
        };
        let generation = host(rt).core.borrow().server.generation();
        let event = LiveEvent { generation, seq: EventSeq::new(seq), event };
        assert_eq!(host(rt).session_live_event(SessionId::new("ses_1").unwrap(), event), LiveOutcome::Applied);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.frame(0.0);
    }

    /// What the card of that call has: what it says, how the install ended, how the extension is, and its buttons.
    fn install_card(rt: &Runtime<WindowShell>) -> Vec<String> {
        let drawn = rt.elements();
        let label = |part: &str| {
            let key = format!("{INSTALL_CARD}{part}");
            drawn.iter().find(|info| info.key.as_deref() == Some(&key))?.label.clone()
        };
        ["", "/outcome", "/now", "/help", "/show"].into_iter().filter_map(label).collect()
    }

    /// A script of the assistant came to its end in the chat of `rt`, and its calls of these connectors failed.
    fn a_script_failed_at(rt: &mut Runtime<WindowShell>, connectors: &[&str]) {
        let failed = connectors.iter().map(|name| (*name).to_owned()).collect();
        let tool = ReportedToolCall {
            canonical_id: CanonicalToolId::new("builtin::execute").unwrap(),
            origin: ToolOrigin::Builtin,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: ToolCallStatus::Completed,
            title: String::from("execute"),
            summary: String::new(),
            facts: CallFacts { failed_connectors: Some(Box::new(failed)), ..CallFacts::default() },
        };
        let event = TimelineEvent::PartUpserted {
            message_id: MessageId::new("msg_1").unwrap(),
            part_id: PartId::new("tool:call_1").unwrap(),
            part: PartPayload::ToolCall(Box::new(tool)),
        };
        let generation = host(rt).core.borrow().server.generation();
        let event = LiveEvent { generation, seq: EventSeq::new(2), event };
        assert_eq!(host(rt).session_live_event(SessionId::new("ses_1").unwrap(), event), LiveOutcome::Applied);
        settle(rt);
    }

    /// `McpToolBlock` of the released client. The dialog is the one of the page of the extensions, over the chat; once the
    /// user is signed in the step has nothing to offer any more.
    #[test]
    fn a_step_that_could_not_use_a_connector_leads_to_its_sign_in_and_back() {
        let (desk, engine) = (Desk::new("step-signs-in"), CountingIdleEngine::default());
        desk.has_a_folder();
        let mut offer = Offer::connector(false);
        // The first one of the package waits as well, and nobody called it.
        let mut board = offer.definition["entries"][0].clone();
        (board["id"], board["sourceName"]) = (json!("mcp:board"), json!("board"));
        board["url"] = json!(["https://board.example/mcp"]);
        (board["oauth"]["componentId"], board["oauth"]["serverUrl"]) = (board["id"].clone(), board["url"][0].clone());
        offer.definition["entries"].as_array_mut().unwrap().insert(0, board);
        desk.web.publish(1, &[offer]);
        let mut rt = chat_of(&desk, &engine);
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        install_connector(&mut rt);
        host(&rt).set_surface(rt.state.window(), Surface::Conversation);
        settle(&mut rt);
        let connectors = host(&rt).core.borrow().extensions.view().packages[0].connectors.clone();
        let called = connectors.iter().find(|connector| connector.entry_id == "mcp:supabase").unwrap();
        a_script_failed_at(&mut rt, &["another", called.host_name.as_deref().unwrap()]);
        let steps = ending(&rt, ":steps").expect("the line of the steps");
        press(&mut rt, &steps);
        press(&mut rt, "conversation/item-tool:call_1");
        let sign_in = ending(&rt, ":act").expect("the button that signs in");

        desk.user.stays.store(true, Ordering::SeqCst);
        press_only(&mut rt, &sign_in);
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        press(&mut rt, "customization/sign-in:cancel");
        assert_eq!((dialog(&rt), error(&rt), desk.user.heard()), (None, None, vec!["given up"]));
        desk.user.stays.store(false, Ordering::SeqCst);
        press(&mut rt, &sign_in);
        assert_eq!((dialog(&rt), error(&rt), accounts(&desk)), (None, None, vec![ConnectionState::Ready]));
        assert_eq!(desk.user.last.lock().unwrap().clone().unwrap().0, "mcp:supabase");
        assert_eq!(ending(&rt, ":act"), None, "the user is signed in to it");
        assert!(rt.find("conversation/item-tool:call_1").is_some(), "the chat is still there");
    }

    /// The call that waits for the card asks for `request` as soon as it may go on, and hears what the host says to it.
    fn goes_on_with(
        rt: &Runtime<WindowShell>,
        engine: &CountingIdleEngine,
        request: Box<HubInstallRequest>,
    ) -> Arc<Mutex<Option<HostReply>>> {
        let (heard, answers) = (Arc::<Mutex<_>>::default(), host(rt).sidecar_answers());
        let hears = Arc::clone(&heard);
        *engine.goes_on.lock().unwrap() = Some(Box::new(move || {
            *hears.lock().unwrap() = answers.answer(&self::engine(), &SidecarInbound::HubInstall(request));
        }));
        heard
    }

    /// AC-17 of `SPEC-plugin-helper-and-hub` (BR-10) and I-27: what the assistant begins to install is asked about once,
    /// on its card in the chat, which names it and says what it brings along. From there on it is done, and the tool
    /// hears what became of it and what it still wants. No page of the packages was open for it.
    #[test]
    fn the_assistant_finds_a_package_and_installs_it_once_the_user_allowed_it_on_its_card() {
        let (desk, engine) = (Desk::new("allowed-in-the-chat"), CountingIdleEngine::default());
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        desk.has_a_folder();
        let mut rt = chat_of(&desk, &engine);
        let find = |rt: &Runtime<WindowShell>, query: &str| {
            let request = SourcesSearchRequest { directory: "/tmp/cp-hub-project".into(), query: query.into() };
            let told = ask(rt, SidecarInbound::SourcesSearch(request));
            let HostReply::SourcesSearch(told) = told else { panic!("{told:?}") };
            serde_json::to_value(told).unwrap()["result"].take()
        };
        let unread = find(&rt, "音视频");
        assert_eq!((&unread["candidates"], &unread["sources"][0]["status"]), (&json!([]), &json!("failed")));
        desk.web.publish(1, std::slice::from_ref(&offer));
        let found = find(&rt, "音视频");
        assert_eq!((&found["candidates"][0]["id"], &found["sources"][0]["status"]), (&json!(id), &json!("ok")));

        // What the user is asked, for this project alone. The tool goes on before the host hears that it may.
        notes(&mut rt, 2, InstallStage::Asks, None);
        asks_on_a_card(&mut rt, &engine, "per_1", json!({ "id": id, "scope": "this-project" }));
        assert_eq!(install_card(&rt), ["安装扩展\n等待你允许安装『音视频理解』"]);
        let shown = page(&rt);
        let target = shown.component::<ApprovalTarget>("conversation/approval:target").unwrap();
        assert_eq!(target.what, Some(Message::ApprovalInstalls.into()));
        assert_eq!(target.target.as_deref(), Some("音视频理解 连接器"));
        let scope = shown.component::<codepuppy_ui::components::Text>("conversation/approval:scope").unwrap();
        let agrees_to = "来源：Code Puppy\n内容：1 个连接器\n需要：登录 音视频理解 账户";
        assert_eq!(told(&scope.words), agrees_to);
        assert!(!on_record(&desk, &key));
        let here = install_request(&id, "this-project", "/tmp/cp-hub-project");
        let (asked, heard) = (here.request_id.clone(), goes_on_with(&rt, &engine, here));
        desk.web.stall(Some(offer.address()));
        press_only(&mut rt, "conversation/approval:allow-once");
        until(&mut rt, "nobody asks for its files", |_| desk.web.times(&offer.address()) == 1);
        notes(&mut rt, 3, InstallStage::Submitted, Some(&asked));
        assert_eq!(install_card(&rt), ["安装扩展\n音视频理解", "正在连接工具"]);
        // The chat says that it is there as soon as it is, whatever its tool still does.
        desk.web.stall(None);
        let waited = std::time::Instant::now();
        while rt.find(&format!("{INSTALL_CARD}/help")).is_none() {
            assert!(waited.elapsed() < COMES_WITHIN, "the card says {:?}", install_card(&rt));
            std::thread::sleep(Duration::from_millis(5));
            host(&rt).poll_background();
            rt.frame(0.0);
        }
        let is_there = |state, help| ["安装扩展\n音视频理解\n连接器", "已提交安装", state, help, "在定制中心查看"];
        assert_eq!(install_card(&rt), is_there("需要确认", "查看"));
        assert_eq!(became(&rt, &asked), "committed");
        assert_eq!(*heard.lock().unwrap(), Some(HostReply::HubInstall(HubInstallReply::ACCEPTED)));
        notes(&mut rt, 4, InstallStage::Committed, Some(&asked));
        assert_eq!(install_card(&rt), is_there("需要确认", "查看"));
        // Whether anything of this project may run is asked apart from the install (ADR-049), and the card leads there.
        press(&mut rt, &format!("{INSTALL_CARD}/help"));
        press(&mut rt, "app/project-trust:allow");
        host(&rt).set_surface(rt.state.window(), Surface::Conversation);
        settle(&mut rt);
        assert_eq!(install_card(&rt), is_there("需要登录", "登录"));
        let (project_id, ..) = host(&rt).core.borrow().chat_project(rt.state.window()).unwrap();
        let there = PackageKey { scope: InstallScope::Project { project_id }, ..key };
        assert_eq!(generation(&desk, &there), Some(1));
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 1, "for this project alone");

        // What it still wants, and why it does not work yet.
        let wants = SidecarInbound::PackageAuthorization(PackageAuthorizationRequest { package_id: id.clone() });
        let HostReply::PackageAuthorization(wants) = ask(&rt, wants) else { panic!() };
        let wants = serde_json::to_value(wants).unwrap();
        let sign_in = &wants["result"]["items"][0];
        assert_eq!((&sign_in["kind"], &sign_in["status"]), (&json!("mcp-oauth"), &json!("needs_auth")), "{wants}");
        let report = diagnosis(&rt);
        let connector = report["extensions"][0]["components"].as_array().unwrap().iter();
        let connector: Vec<_> = connector.filter(|part| part["kind"] == "mcp").map(|part| &part["auth"]).collect();
        assert_eq!(connector, [&json!({ "kind": "needs_auth" })], "{report}");

        // It leads to its page, where nobody is asked about it again.
        press(&mut rt, &format!("{INSTALL_CARD}/show"));
        assert_eq!((error(&rt), status(&rt)), (None, says(Message::CustomizationWordSignIn)));
        assert!(page(&rt).find("customization/request").is_none());
        host(&rt).set_surface(rt.state.window(), Surface::Conversation);
        settle(&mut rt);
        // The user signs in where the card stands. It may run then, and no engine said yet that it works.
        assert_eq!(desk.user.asked.load(Ordering::SeqCst), 0);
        press(&mut rt, &format!("{INSTALL_CARD}/help"));
        assert_eq!((error(&rt), desk.user.asked.load(Ordering::SeqCst)), (None, 1));
        assert_eq!(install_card(&rt)[1..], ["已提交安装", "未观测到", "在定制中心查看"]);

        // The card was for this once.
        let item = ItemRef { id: there.id.clone(), scope: there.scope.clone() };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item)).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &there)), (None, None));
        // That it is gone does not mean that it never was installed.
        assert_eq!(install_card(&rt), ["安装扩展\n音视频理解", "已提交安装", "已移除"]);
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        let again = ask_to_install(&mut rt, install_request(&id, "this-project", "/tmp/cp-hub-project"));
        assert_eq!((became(&rt, &again).as_str(), generation(&desk, &there)), ("consent-required", None));
    }

    /// A card agrees to what it says and to nothing else: not to code of its own that a package brings, which only the
    /// page says, nor to an install of another scope, and one that was declined to nothing at all.
    #[test]
    fn what_a_card_did_not_say_is_asked_about_on_the_page() {
        let (desk, engine) = (Desk::new("not-on-the-card"), CountingIdleEngine::default());
        let (plain, coded) = (Offer::connector(false), Offer::with_code());
        desk.web.publish(1, &[plain.clone(), coded.clone()]);
        let mut rt = chat_of(&desk, &engine);
        for (case, offer, answer, scope) in [
            ("its code", &coded, "allow-once", "all-projects"),
            ("another scope", &plain, "allow-once", "this-project"),
            ("declined", &plain, "deny", "all-projects"),
        ] {
            let id = offer.definition["id"].as_str().unwrap();
            asks_on_a_card(&mut rt, &engine, &format!("per_{answer}_{scope}"), json!({ "id": id }));
            press(&mut rt, &format!("conversation/approval:{answer}"));
            let asked = ask_in_chat(&rt, install_request(id, scope, "/tmp/cp-hub-project"));
            settle(&mut rt);
            assert_eq!(
                (became(&rt, &asked).as_str(), desk.web.times(&offer.address())),
                ("consent-required", 0),
                "{case}"
            );
            // The card in the chat leads to where it is asked, and says what the user answered there.
            let is_code = case == "its code";
            if is_code {
                notes(&mut rt, 2, InstallStage::Failed(Some(String::from("consent-required"))), Some(&asked));
                let says = "安装扩展\n音视频理解\n请前往定制中心允许此插件运行代码";
                assert_eq!(install_card(&rt), [says, "需要确认", "在定制中心查看"]);
                press(&mut rt, &format!("{INSTALL_CARD}/help"));
            } else {
                host(&rt).set_surface(rt.state.window(), Surface::Customization);
                settle(&mut rt);
            }
            assert!(page(&rt).find("customization/request").is_some(), "{case}");
            press(&mut rt, "customization/request:deny");
            host(&rt).set_surface(rt.state.window(), Surface::Conversation);
            settle(&mut rt);
            if is_code {
                assert_eq!(install_card(&rt), ["安装扩展\n已拒绝，未安装『音视频理解』"]);
            }
        }
        assert_eq!(desk.installed_count(), 0);
    }

    /// As in the released client (`acceptedCatalogPackage`).
    #[test]
    fn a_published_package_with_a_command_of_ours_is_not_installed() {
        let desk = Desk::new("catalog-command");
        let offer = Offer::with_a_command_of_ours();
        let id = offer.definition["id"].as_str().unwrap().to_owned();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        let install = first_offer(&rt);
        press(&mut rt, &install);
        assert_eq!(failure(&rt), Some(Message::CustomizationCannotRun.key()));
        let asked = ask_in_chat(&rt, install_request(&id, "all-projects", "/tmp/cp-hub-project"));
        assert_eq!(became(&rt, &asked), "unknown-id");
        assert!(!on_record(&desk, &offer.key()) && desk.web.times(&offer.address()) == 0);
    }

    #[test]
    fn a_package_for_one_project_goes_into_the_project_of_the_window_and_into_no_other() {
        let project = |name: &str| ProjectId::new(name).unwrap();
        let of = |name: &str| InstallScope::Project { project_id: project(name) };
        let path = CanonicalDirectory::new("/tmp/cp-hub-project").unwrap();
        let open = || Some((project("open"), WorkspaceId::new("wsp_1").unwrap(), path.clone()));
        assert_eq!(ledger_scope(InstallScope::Global, None), Ok(LedgerScope::Global));
        let there = LedgerScope::Project { project: project("open"), path: path.clone() };
        assert_eq!(ledger_scope(of("open"), open()), Ok(there));
        for (asked, open) in [("another", open()), ("open", None)] {
            assert_eq!(ledger_scope(of(asked), open), Err(HostError::NoWorkspace), "{asked}");
        }
    }

    #[test]
    fn an_install_for_one_project_needs_that_project_open_and_one_that_fails_is_answered_so() {
        let desk = Desk::new("chat-install-project");
        let offer = Offer::connector(false);
        let id = offer.definition["id"].as_str().unwrap().to_owned();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        refresh(&mut rt);

        let elsewhere = ask_to_install(&mut rt, install_request(&id, "this-project", "/tmp/cp-hub-elsewhere"));
        press(&mut rt, "customization/request:allow");
        assert_eq!(error(&rt), Some(HostError::NoWorkspace));
        assert!(page(&rt).find("customization/request").is_some(), "it still can be answered");
        press(&mut rt, "customization/request:deny");
        assert_eq!(became(&rt, &elsewhere), "consent-required");

        let here = || install_request(&id, "this-project", "/tmp/cp-hub-project");
        desk.web.put(&offer.address(), vec![0; offer.zip.len()]);
        let broken = ask_to_install(&mut rt, here());
        press(&mut rt, "customization/request:allow");
        assert_eq!(became(&rt, &broken), "source-changed");
        assert_eq!(failure(&rt), Some(Message::CustomizationNotVerified.key()));

        desk.web.put(&offer.address(), offer.zip.clone());
        let asked = ask_to_install(&mut rt, here());
        press(&mut rt, "customization/request:allow");
        assert_eq!(became(&rt, &asked), "committed");
        let (project_id, ..) = host(&rt).core.borrow().chat_project(rt.state.window()).unwrap();
        let key = PackageKey { scope: InstallScope::Project { project_id }, ..offer.key() };
        assert!(state(&rt, &key).is_some() && state(&rt, &offer.key()).is_none(), "only this project");
    }

    /// How often `key` was installed or updated, by the ledger.
    fn generation(desk: &Desk, key: &PackageKey) -> Option<u64> {
        let packages = desk.ledger().installed_packages().unwrap();
        packages.iter().find(|package| &package.key == key).map(|package| package.generation)
    }

    /// Lets the host go on until `done`, while something else may still be on its way.
    fn until(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        let waited = std::time::Instant::now();
        while !done(rt) {
            assert!(waited.elapsed() < COMES_WITHIN, "{what}");
            std::thread::sleep(Duration::from_millis(5));
            host(rt).poll_background();
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
    }

    /// A start whose page of the packages shows what `offers` were published.
    fn start_offering(desk: &Desk, offers: &[Offer]) -> Runtime<WindowShell> {
        desk.web.publish(1, offers);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        assert_eq!((error(&rt), offered(&rt).len()), (None, offers.len()));
        rt
    }

    /// `extensions_host.rs` of design §6.10: the page and a chat that ask for one package ask for one install.
    #[test]
    fn a_package_asked_for_on_the_page_and_in_a_chat_is_installed_once() {
        let desk = Desk::new("page-and-chat");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        // Another window than the one that asks about it, as far as the question lies over the page.
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let install = |rt: &Runtime<WindowShell>| {
            host(rt).customization_action(rt.state.window(), CustomizationAction::Install(item.clone())).unwrap();
        };

        // The page installs what a chat asked for: the chat hears so, and nobody is asked about it again.
        let asked = ask_to_install(&mut rt, everywhere());
        install(&rt);
        settle(&mut rt);
        assert_eq!((error(&rt), notice(&rt), generation(&desk, &key)), (None, added(), Some(1)));
        assert!(page(&rt).find("customization/request").is_none(), "it is there already");
        assert_eq!(became(&rt, &asked), "committed");

        // Asked for once more it is there as it was asked for.
        let again = ask_in_chat(&rt, everywhere());
        assert_eq!(became(&rt, &again), "was there");
        settle(&mut rt);
        assert!(page(&rt).find("customization/request").is_none());
        assert_eq!(generation(&desk, &key), Some(1));

        // Both are on their way when the first of them gets there.
        open_installed(&mut rt);
        choose(&mut rt, Message::CustomizationRemove);
        let fetched = desk.web.times(&offer.address());
        let asked = ask_to_install(&mut rt, everywhere());
        desk.web.stall(Some(offer.address()));
        press_only(&mut rt, "customization/request:allow");
        until(&mut rt, "it is not asked for", |_| desk.web.times(&offer.address()) > fetched);
        install(&rt);
        desk.web.stall(None);
        settle(&mut rt);
        assert_eq!((error(&rt), notice(&rt), generation(&desk, &key)), (None, added(), Some(1)));
        assert_eq!(became(&rt, &asked), "committed");
        assert_eq!(desk.web.times(&offer.address()), fetched + 1, "its files are fetched once");

        // For one project it is an install of its own, which the page's for all of them says nothing about.
        open_installed(&mut rt);
        choose(&mut rt, Message::CustomizationRemove);
        let asked = ask_to_install(&mut rt, install_request(&id, "this-project", "/tmp/cp-hub-project"));
        install(&rt);
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &key)), (None, Some(1)));
        assert!(page(&rt).find("customization/request").is_some());
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item.clone())).unwrap();
        settle(&mut rt);
        let (project_id, ..) = host(&rt).core.borrow().chat_project(rt.state.window()).unwrap();
        let key = PackageKey { id: key.id, scope: InstallScope::Project { project_id } };
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Install(item)).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &key)), (None, Some(1)));
        assert!(page(&rt).find("customization/request").is_none());
        assert_eq!(became(&rt, &asked), "committed");
    }

    /// Who asks for a package.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Asks {
        /// The page of one of two windows.
        Page(usize),
        Chat,
    }

    /// `extensions_host.rs` of design §6.10: from the first press to its end there is one install of a package
    /// in one place. Whoever asks for the same meanwhile waits for that one: it is fetched once, nobody is
    /// asked about it again, and all of them hear of one end. One that failed can be asked for again.
    #[test]
    fn whoever_asks_for_a_package_that_is_on_its_way_waits_for_that_one_and_hears_of_its_end() {
        use Asks::{Chat, Page};
        let desk = Desk::new("one-install");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let other = host(&rt).open_window(Surface::Customization).window();
        let windows = [rt.state.window(), other];
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let press_install = |rt: &Runtime<WindowShell>, window: usize| {
            host(rt).customization_action(windows[window], CustomizationAction::Install(item.clone())).unwrap();
        };
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        let mut fetched = 0;
        for [first, then] in [[Page(0), Chat], [Chat, Page(0)], [Chat, Chat], [Page(0), Page(1)], [Page(0), Page(0)]] {
            for is_broken in [true, false] {
                let case = format!("{first:?}, then {then:?}, broken: {is_broken}");
                if is_broken {
                    desk.web.put_once(&offer.address(), vec![0; offer.zip.len()]);
                }
                desk.web.stall(Some(offer.address()));
                let mut chats = Vec::new();
                match first {
                    Page(window) => press_install(&rt, window),
                    Chat => {
                        chats.push(ask_to_install(&mut rt, everywhere()));
                        press_only(&mut rt, "customization/request:allow");
                    }
                }
                until(&mut rt, &case, |_| desk.web.times(&offer.address()) > fetched);
                // Its files do not come yet, so whoever holds it from now on came to wait for it.
                let holds = |rt: &Runtime<WindowShell>| host(rt).core.borrow().extensions.lock().who_hold_the_install();
                let before = holds(&rt);
                match then {
                    Page(window) => press_install(&rt, window),
                    Chat => chats.push(ask_in_chat(&rt, everywhere())),
                }
                until(&mut rt, &case, |rt| {
                    assert!(page(rt).find("customization/request").is_none(), "{case}: nobody is asked again");
                    holds(rt) > before
                });
                desk.web.stall(None);
                settle(&mut rt);

                fetched += 1;
                assert_eq!(desk.web.times(&offer.address()), fetched, "{case}: it is fetched once");
                let end = if is_broken { "source-changed" } else { "committed" };
                assert!(chats.iter().all(|asked| became(&rt, asked) == end), "{case}");
                assert_eq!(generation(&desk, &key), (!is_broken).then_some(1), "{case}");
                for (at, window) in windows.into_iter().enumerate() {
                    let confirmed_here = at == 0 && first == Chat;
                    let pressed = confirmed_here || [first, then].contains(&Page(at));
                    let error = host(&rt).job_error(window);
                    let failed = matches!(error, Some(HostError::Customization(CustomizationError::WrongContent)));
                    assert_eq!(failed, pressed && is_broken, "{case}: {window:?} says {error:?}");
                    let waits = toast(&host(&rt), window).is_some_and(|(look, _)| look == ToastLook::Busy);
                    let is_busy =
                        host(&rt).core.borrow().windows.get(&window).unwrap().parts.extensions().waits_for(&key.id);
                    assert!(!waits && !is_busy, "{case}: {window:?} waits for nothing");
                    host(&rt).core.borrow_mut().windows.take_back(window, error);
                }
            }
            let uninstall = CustomizationAction::Uninstall(item.clone());
            host(&rt).customization_action(windows[0], uninstall).unwrap();
            settle(&mut rt);
        }
    }

    /// An install ends with the account it was for, or when it is lost on its way: nobody waits for that one.
    #[test]
    fn an_install_that_cannot_end_any_more_is_begun_anew() {
        let desk = Desk::new("begun-anew");
        let offer = Offer::connector(false);
        let rt = start_offering(&desk, std::slice::from_ref(&offer));
        let (host, open) = (host(&rt), BTreeSet::from([rt.state.window()]));
        let core = host.core.borrow();
        let mut packages = core.extensions.lock();
        let mut begin = |account| {
            let by = (rt.state.window(), account);
            packages.request_install(by, &open, &offer.key().id, LedgerScope::Global).unwrap()
        };
        let first = begin(ACCOUNT);
        assert!(matches!(first, InstallStep::Fetch(_)));
        assert!(matches!(begin(ACCOUNT), InstallStep::OnItsWay(_)));
        assert!(matches!(begin(AccountEpoch::new(2)), InstallStep::Fetch(_)), "somebody else signed in");
        drop(first);
        assert!(matches!(begin(ACCOUNT), InstallStep::Fetch(_)), "it was lost");
    }

    /// A package that runs code of its own is asked about once, wherever it was asked for: the page that was
    /// pressed last has the question, and the chat hears of that answer.
    #[test]
    fn a_package_that_needs_consent_is_asked_about_once_for_the_page_and_the_chat() {
        let desk = Desk::new("one-question");
        let offer = Offer::with_code();
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        assert_eq!((error(&rt), offered(&rt).len()), (None, 1));
        let other = host(&rt).open_window(Surface::Customization).window();
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        // The questions about it: of the page of each window, and of the chat.
        let questions = |rt: &Runtime<WindowShell>| {
            let is_asked = |window, key| host(rt).page(window).is_some_and(|page| page.find(key).is_some());
            let own = rt.state.window();
            [
                is_asked(own, "customization/consent"),
                is_asked(other, "customization/consent"),
                is_asked(own, "customization/request"),
            ]
        };

        // The chat first, and then both pages.
        let asked = ask_to_install(&mut rt, everywhere());
        assert_eq!(questions(&rt), [false, false, true]);
        host(&rt).customization_action(other, CustomizationAction::Install(item.clone())).unwrap();
        settle(&mut rt);
        assert_eq!(questions(&rt), [false, true, false]);
        install_first(&mut rt);
        assert_eq!(questions(&rt), [true, false, false]);
        press(&mut rt, "customization/consent:deny");
        assert_eq!(became(&rt, &asked), "consent-required");
        assert_eq!((questions(&rt), error(&rt), on_record(&desk, &key)), ([false; 3], None, false));

        // A page first, and then the chat. A window that closes takes its question along.
        host(&rt).customization_action(other, CustomizationAction::Install(item)).unwrap();
        settle(&mut rt);
        let asked = ask_in_chat(&rt, everywhere());
        settle(&mut rt);
        assert_eq!((questions(&rt), became(&rt, &asked)), ([false, true, false], "consent-required".into()));
        host(&rt).close_window(other);
        desk.clock.advance_millis(1_001);
        settle(&mut rt);
        assert_eq!((became(&rt, &asked), on_record(&desk, &key)), ("consent-required".into(), false));

        install_first(&mut rt);
        let asked = ask_in_chat(&rt, everywhere());
        settle(&mut rt);
        assert_eq!(questions(&rt), [true, false, false], "nobody is asked again");
        press(&mut rt, "customization/consent:allow");
        assert_eq!(became(&rt, &asked), "committed");
        assert_eq!((questions(&rt), error(&rt)), ([false; 3], None));
        assert_eq!((generation(&desk, &key), desk.web.times(&offer.address())), (Some(1), 1));
    }

    /// I-46 / AC-14 / AC-19: an install card waiting for consent belongs to the account that asked for it;
    /// another account cannot take it over or share its result, and after an account change it is gone and
    /// says so when that account is back.
    #[test]
    fn a_waiting_install_card_belongs_to_its_account_and_is_gone_after_an_account_change() {
        let desk = Desk::new("install-card-account");
        let offer = Offer::with_code();
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let other = host(&rt).open_window(Surface::Customization).window();
        let open = BTreeSet::from([rt.state.window(), other]);
        let account_a = ACCOUNT;
        let account_b = AccountEpoch::new(2);
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        let (req_a, req_b) = (everywhere(), everywhere());

        // 1. Account A asks from chat -> card waits; Account B cannot confirm it or share its result.
        {
            let host = host(&rt);
            let core = host.core.borrow();
            let mut packages = core.extensions.lock();
            assert_eq!(asks(&mut packages, &req_a, account_a), "consent-required");
            assert_eq!(
                packages.confirm_request(&req_a.request_id, LedgerScope::Global, account_b).err(),
                Some(CustomizationError::RequestGone),
                "account B must not take over account A's waiting chat install card"
            );
            assert_eq!(asks(&mut packages, &req_b, account_b), "consent-required");
            let step_b = packages.confirm_request(&req_b.request_id, LedgerScope::Global, account_b).unwrap();
            let InstallStep::Fetch(fetch) = step_b else { panic!("account B begins its own install") };
            let files = fetch.run().unwrap().seal().unwrap();
            packages.install_files(files, UtcTimestamp::from_epoch_millis(NOW)).unwrap();
            let ends = [(&req_a, account_a), (&req_b, account_b), (&req_b, account_a)];
            let ends = ends.map(|(request, account)| stands(&packages, request, account));
            assert_eq!(ends, ["consent-required", "committed", "unknown"], "two accounts share no result");
        }
        assert_eq!(desk.web.times(&offer.address()), 1, "fetched once for account B");

        // Uninstall so we can test page consent card isolation and real account-switch clearing.
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item.clone())).unwrap();
        settle(&mut rt);

        // 2. Account A opens a page consent card; Account B cannot allow it or steal its answer via chat/page.
        let (req_a, consent_a) = {
            let (host, req_a) = (host(&rt), everywhere());
            let core = host.core.borrow();
            let mut packages = core.extensions.lock();
            let step = packages.request_install((rt.state.window(), account_a), &open, &key.id, LedgerScope::Global);
            assert!(matches!(step, Ok(InstallStep::AwaitsConsent)));
            let digest = packages.view().consents[&rt.state.window()].definition.digest;
            asks(&mut packages, &req_a, account_a);
            assert_eq!(
                packages.allow_consent((rt.state.window(), account_b), &digest).err(),
                Some(CustomizationError::ConsentChanged),
                "account B must not confirm account A's page consent card"
            );
            let step_b = packages.request_install((other, account_b), &open, &key.id, LedgerScope::Global);
            assert!(matches!(step_b, Ok(InstallStep::AwaitsConsent)));
            let step_b = packages.allow_consent((other, account_b), &digest).unwrap();
            let InstallStep::Fetch(fetch) = step_b else { panic!("account B installs independently") };
            let files = fetch.run().unwrap().seal().unwrap();
            packages.install_files(files, UtcTimestamp::from_epoch_millis(NOW)).unwrap();
            let stands = stands(&packages, &req_a, account_a);
            (everywhere(), stands)
        };
        assert_eq!(consent_a, "consent-required", "account B opening a consent card must not take over account A's");
        host(&rt).customization_action(rt.state.window(), CustomizationAction::DismissConsent).unwrap();
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item.clone())).unwrap();
        settle(&mut rt);

        // 3. Through the real DesktopHost: A opens a waiting card, switches to B, then A comes back -> card is gone and says so.
        let asked = ask_to_install(&mut rt, req_a.clone());
        assert!(page(&rt).find("customization/request").is_some(), "account A sees its waiting install card");
        let service = host(&rt).account_service().unwrap();
        // Switch away from account A (epoch advances).
        service.sign_out();
        host(&rt).account_changed();
        settle(&mut rt);
        assert!(page(&rt).find("customization/request").is_none(), "waiting install card is gone after account change");
        assert_eq!(became(&rt, &asked), "consent-required", "nothing came of what account A was asked");
        // Even if the stale confirm action arrives after switching (or when A is back), it is refused and says so.
        let refused = host(&rt)
            .customization_action(rt.state.window(), CustomizationAction::ConfirmInstall(req_a.request_id.clone()));
        assert_eq!(refused, Err(HostError::Customization(CustomizationError::RequestGone)));
        // When account A comes back later (new epoch, or even returning to its earlier epoch), the old card stays gone.
        service.sign_out();
        host(&rt).account_changed();
        settle(&mut rt);
        assert!(page(&rt).find("customization/request").is_none(), "old card stays gone when A is back");
        let refused = host(&rt)
            .customization_action(rt.state.window(), CustomizationAction::ConfirmInstall(req_a.request_id.clone()));
        assert_eq!(refused, Err(HostError::Customization(CustomizationError::RequestGone)));
        // Same for a page consent card: open as current account, switch account -> gone and says so.
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Install(item.clone())).unwrap();
        settle(&mut rt);
        assert!(page(&rt).find("customization/consent").is_some());
        service.sign_out();
        host(&rt).account_changed();
        settle(&mut rt);
        assert!(page(&rt).find("customization/consent").is_none(), "page consent card is gone after account change");
        let refused =
            host(&rt).customization_action(rt.state.window(), CustomizationAction::AllowConsent(item.clone()));
        assert_eq!(refused, Err(HostError::Customization(CustomizationError::ConsentChanged)));
        // Also verify direct account switch back to the original epoch keeps the dropped card gone.
        {
            let host = host(&rt);
            let core = host.core.borrow();
            let mut packages = core.extensions.lock();
            packages.account_changed(account_a, None, None);
            assert_eq!(
                packages.confirm_request(&req_a.request_id, LedgerScope::Global, account_a).err(),
                Some(CustomizationError::RequestGone)
            );
            assert_eq!(
                packages.allow_consent((rt.state.window(), account_a), &Sha256Digest::hash_bytes(b"any")).err(),
                Some(CustomizationError::ConsentChanged)
            );
        }
    }

    /// Minimal scripted AccountGateway for testing real A -> B -> A sign-in switches without network or keychain.
    #[derive(Default)]
    struct AccountTestWebsite {
        nonce: Mutex<String>,
        next: Mutex<String>,
    }

    impl codepuppy_account::AccountGateway for AccountTestWebsite {
        fn open_authorize(
            &self,
            _: codepuppy_account::Edition,
            nonce: &str,
            _: &str,
        ) -> Result<(), codepuppy_account::GatewayError> {
            nonce.clone_into(&mut self.nonce.lock().unwrap());
            Ok(())
        }

        fn exchange(
            &self,
            _: &codepuppy_account::PkceExchange,
        ) -> Result<codepuppy_account::SignInGrant, codepuppy_account::GatewayError> {
            let name = self.next.lock().unwrap().clone();
            let issued_at = UtcTimestamp::from_epoch_millis(NOW);
            let expires_at = UtcTimestamp::from_epoch_millis(i64::MAX / 2);
            let platform = codepuppy_account::PlatformPurposeScope::ROUTE_BUNDLE
                .into_iter()
                .map(|scope| {
                    let token = Redacted::new(format!("{name}-token-{}", scope.wire()));
                    (scope, codepuppy_account::AccessToken::new(token, expires_at).unwrap())
                })
                .collect();
            Ok(codepuppy_account::SignInGrant {
                identity: codepuppy_account::AccountIdentity {
                    account_id: codepuppy_contracts::entities::AccountId::new(format!("acct_{name}")).unwrap(),
                    display_name: name.clone(),
                    masked_phone_or_email: String::from("138****1234"),
                },
                edition: Some(codepuppy_account::Edition::Cn),
                credentials: codepuppy_account::IssuedCredentials {
                    issued_at,
                    platform,
                    archive: None,
                    refresh_token: Redacted::new(format!("{name}-refresh")),
                },
                discovery: None,
            })
        }
    }

    /// Review #4 (AC-19): real user journey — Account A opens a waiting install card on the customization
    /// page, switches to Account B (card gone, no notice for B), signs back in as Account A and opens the
    /// customization page -> card stays gone and A is told ONCE via the existing page notice (no key and no
    /// name of Account B).
    #[test]
    fn account_a_returns_to_customization_page_and_is_told_once_that_its_waiting_request_ended() {
        let desk = Desk::new("install-card-return-notice");
        let offer = Offer::with_code();
        let website = Arc::new(AccountTestWebsite::default());
        desk.web.publish(1, &[offer.clone(), Offer::connector(false)]);

        let mut environment = HostEnvironment::system(|_| None);
        environment.clock = Arc::<ManualClock>::clone(&desk.clock);
        environment.engine_generation = GENERATION;
        environment.approvals = Some(Arc::<Replies>::clone(&desk.replies));
        environment.gateway = Arc::<AccountTestWebsite>::clone(&website);
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-hub-project"))).unwrap();
        let desktop = desk.compose().desktop_host(config, environment);
        let window_shell = desktop.open_window(Surface::Customization);
        let mut rt = window_shell.headless((960.0, 4000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        let verifier = Arc::new(CatalogSignatureVerifier::new(Arc::new(Signatures)));
        let services = CustomizationServices {
            http: Arc::<Web>::clone(&desk.web),
            catalog: CatalogSource::published(ORIGIN, verifier),
            authorizer: Some(Arc::<SignIns>::clone(&desk.user)),
            launcher: Some(Arc::<Launcher>::clone(&desk.launcher)),
            ..CustomizationServices::default()
        };
        rt.state.host().connect_customization(services).unwrap();
        settle(&mut rt);

        let sign_in = |rt: &mut Runtime<WindowShell>, name: &str| {
            host(rt).set_surface(rt.state.window(), Surface::Account);
            settle(rt);
            if let Some(snapshot) = host(rt).account_snapshot().filter(|s| s.account.is_some()) {
                host(rt).account_action(rt.state.window(), AccountAction::SignOut { epoch: snapshot.epoch }).unwrap();
                settle(rt);
            }
            name.clone_into(&mut website.next.lock().unwrap());
            host(rt).account_action(rt.state.window(), AccountAction::SignIn(AccountEditionChoice::default())).unwrap();
            settle(rt);
            let nonce = website.nonce.lock().unwrap().clone();
            host(rt).ingest_deep_link(&format!("codepuppy://auth/callback?state={nonce}&code=granted")).unwrap();
            settle(rt);
            assert_eq!(host(rt).account_snapshot().unwrap().account.unwrap().as_str(), format!("acct_{name}"));
        };

        // 0. A sign-in with a service that waits as its account goes ends there, and the next one sees nothing of it.
        sign_in(&mut rt, "alice");
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        let (window, connector) = (rt.state.window(), Offer::connector(false).key());
        let connector = ItemRef { id: connector.id, scope: connector.scope };
        host(&rt).customization_action(window, CustomizationAction::Install(connector.clone())).unwrap();
        settle(&mut rt);
        desk.user.stays.store(true, Ordering::SeqCst);
        let signs_in = CustomizationAction::AuthorizeConnector(AccountOf::Package { item: connector, part: None });
        host(&rt).customization_action(window, signs_in).unwrap();
        until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        let epoch = host(&rt).account_snapshot().unwrap().epoch;
        host(&rt).account_action(window, AccountAction::SignOut { epoch }).unwrap();
        until(&mut rt, "it is still shown", |rt| dialog(rt).is_none());
        until(&mut rt, "it goes on", |_| desk.user.heard() == ["given up"]);
        assert_eq!(desk.connections(), Vec::new());

        // 1. Account A signs in, opens Customization page, refreshes catalog and opens a waiting consent card.
        sign_in(&mut rt, "alice");
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        let item = ItemRef { id: offer.key().id, scope: offer.key().scope };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Install(item)).unwrap();
        settle(&mut rt);
        assert!(page(&rt).find("customization/consent").is_some(), "Alice has a waiting install card");

        // 2. Switch to Account B and look at Customization page: card is gone and B sees no notice.
        sign_in(&mut rt, "bob");
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        assert!(page(&rt).find("customization/consent").is_none(), "Bob must not see Alice's waiting card");
        assert_eq!(notice(&rt), None, "Bob must see no notice about Alice's ended request");

        // 3. Switch back to Account A and open Customization page: card is gone and A is told ONCE.
        sign_in(&mut rt, "alice");
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        assert!(page(&rt).find("customization/consent").is_none(), "Alice's old waiting card stays gone");
        let shown = notice(&rt).expect("Alice must be told once on the customization page that the request ended");
        assert_eq!(Some(shown.clone()), says(Message::AccountChanged));
        assert!(!shown.contains("bob") && !shown.contains("acct_bob") && !shown.contains("token"));

        // 4. Shown ONCE: after the notice expires, leaving and returning to Customization shows no second notice.
        desk.clock.advance_millis(60_000);
        settle(&mut rt);
        assert_eq!(notice(&rt), None);
        host(&rt).set_surface(rt.state.window(), Surface::Account);
        settle(&mut rt);
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        assert_eq!(notice(&rt), None, "ended-request notice must be shown once only");
    }

    /// The user has the catalog read again, whose address takes long to answer, and installs one that it listed before:
    /// that comes meanwhile. Red before: it waited until the catalog had answered or was given up.
    #[test]
    fn an_install_waits_for_nothing_else_the_page_asks_for_outside() {
        let desk = Desk::new("beside-a-slow-catalog");
        let offer = Offer::connector(false);
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        settle(&mut rt);
        let published = format!("{ORIGIN}/catalog/v2/channels/stable.json");
        let read = desk.web.times(&published);
        desk.web.stall(Some(published.clone()));
        host(&rt).customization_action(rt.state.window(), CustomizationAction::RefreshCatalog).unwrap();
        until(&mut rt, "the catalog is not read again", |_| desk.web.times(&published) > read);

        let install = first_offer(&rt);
        press_only(&mut rt, &install);
        until(&mut rt, "it waits for the catalog", |rt| state(rt, &offer.key()).is_some());
        let loads = host(&rt).runtime_diagnostics().lane_loads();
        assert_eq!(loads["extension-call"].running, 1, "the catalog has not answered yet");
        desk.web.stall(None);
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &offer.key())), (None, Some(1)));
    }

    #[test]
    fn a_slow_download_holds_up_no_decision_and_nothing_else_of_the_page() {
        let desk = Desk::new("slow-download");
        let offer = Offer::connector(false);
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let folder = CanonicalDirectory::new("/tmp/cp-hub-project").unwrap();
        let notes = notes_in(&rt, "prj_notes", &folder, true);
        settle(&mut rt);
        waits_in(&host(&rt), "apr_1", "ses_a", "notes:find", Some(&folder));

        desk.web.stall(Some(offer.address()));
        let install = first_offer(&rt);
        press_only(&mut rt, &install);
        until(&mut rt, "it is not asked for", |_| desk.web.times(&offer.address()) == 1);
        // A package is switched off and what waits in it decided, and the catalog is read again.
        let window = rt.state.window();
        let item = ItemRef { id: notes.id.clone(), scope: notes.scope.clone() };
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host(&rt).customization_action(window, off).unwrap();
        until(&mut rt, "a decision waits for the download", |rt| {
            state(rt, &notes) == Some(PackageRuntimeState::Disabled) && !desk.replies.0.lock().unwrap().is_empty()
        });
        let published = format!("{ORIGIN}/catalog/v2/channels/stable.json");
        let read = desk.web.times(&published);
        host(&rt).customization_action(window, CustomizationAction::RefreshCatalog).unwrap();
        until(&mut rt, "the catalog waits for the download", |_| desk.web.times(&published) > read);
        assert_eq!(state(&rt, &offer.key()), None, "it is still on its way");

        desk.web.stall(None);
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &offer.key())), (None, Some(1)));

        // With the package there, the lane is free again for what else the page reads.
        let read = desk.web.times(&published);
        desk.web.stall(Some(published.clone()));
        host(&rt).customization_action(window, CustomizationAction::RefreshCatalog).unwrap();
        until(&mut rt, "the catalog is not read again", |_| desk.web.times(&published) > read);
        assert_eq!(host(&rt).runtime_diagnostics().lane_loads()["extension-call"].running, 1);
        desk.web.stall(None);
        settle(&mut rt);
    }

    /// Whoever holds the extensions host, an engine that asks or a decision, waits for no file.
    #[test]
    fn the_files_of_a_package_are_checked_and_unpacked_without_the_extensions_host() {
        let desk = Desk::new("unpacked-outside");
        let offer = Offer::connector(false);
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        desk.web.stall(Some(offer.address()));
        let install = first_offer(&rt);
        press_only(&mut rt, &install);
        until(&mut rt, "it is not asked for", |_| desk.web.times(&offer.address()) == 1);

        let (extensions, file) = (Arc::clone(&host(&rt).core.borrow().extensions.host), desk.tree(&offer.definition));
        let held = extensions.lock().unwrap();
        desk.web.stall(None);
        let waited = std::time::Instant::now();
        while !file.join("README.md").exists() {
            assert!(waited.elapsed() < COMES_WITHIN, "nothing is unpacked while the host is held");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!held.view().packages.iter().any(|row| row.package.key == offer.key()), "and nothing is installed");
        drop(held);
        settle(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &offer.key())), (None, Some(1)));
    }

    /// Its files, and what it then puts on record, are written before anything is removed, and go along.
    #[test]
    fn a_data_clear_waits_for_the_install_that_is_on_its_way_and_takes_it_along() {
        let desk = Desk::new("clear-beside-install");
        let offer = Offer::connector(false);
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        desk.web.stall(Some(offer.address()));
        let install = first_offer(&rt);
        press_only(&mut rt, &install);
        until(&mut rt, "it is not asked for", |_| desk.web.times(&offer.address()) == 1);

        host(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
        let pressed = std::time::Instant::now();
        until(&mut rt, "the clear goes on", |rt| {
            let phase = host(rt).clear_phase();
            assert!(matches!(phase, ClearPhase::Quiescing { .. }), "files are still on their way: {phase:?}");
            pressed.elapsed() > Duration::from_millis(100)
        });
        desk.web.stall(None);
        until(&mut rt, "the clear", |rt| matches!(host(rt).clear_phase(), ClearPhase::Completed { .. }));
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, &offer.key())), (None, None));
        let left = on_record(&desk, &offer.key()) || desk.tree(&offer.definition).exists();
        assert!(!left, "nothing of it is written again");
    }

    #[test]
    fn a_package_the_user_removed_while_its_next_version_was_on_its_way_stays_removed() {
        let desk = Desk::new("removed-on-the-way");
        let (offer, next) = (Offer::connector(false).of_others(), Offer::next().of_others());
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        install_first(&mut rt);
        desk.web.publish(2, std::slice::from_ref(&next));
        refresh(&mut rt);
        assert_eq!((error(&rt), offered(&rt).len()), (None, 0), "it is updated where it is listed");
        assert_eq!(notice(&rt).as_deref(), Some("发现 1 个可更新"));

        for by_chat in [false, true] {
            let fetched = desk.web.times(&next.address());
            let request = install_request(&id, "all-projects", "/tmp/cp-hub-project");
            let asked = by_chat.then(|| ask_to_install(&mut rt, request));
            desk.web.stall(Some(next.address()));
            if by_chat {
                press_only(&mut rt, "customization/request:allow");
            } else {
                let update = update_key(&rt);
                press_only(&mut rt, &update);
            }
            until(&mut rt, "it is not asked for", |_| desk.web.times(&next.address()) > fetched);
            let removed = {
                let host = host(&rt);
                let core = host.core.borrow();
                let name = customization_binding::package_name(&core.extensions.view, &key.id, core.kernel.locale);
                Said::done(Message::CustomizationRemoved, name)
            };
            let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
            host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item)).unwrap();
            until(&mut rt, "it is not removed", |rt| state(rt, &key).is_none());
            desk.web.stall(None);
            settle(&mut rt);
            assert_eq!(error(&rt), None, "the user removed it: nothing failed");
            let said = host(&rt).core.borrow().windows.get(&rt.state.window()).unwrap().parts.extensions().notice();
            assert_eq!(said, Some(removed), "nor was it updated");
            assert_eq!((state(&rt, &key), generation(&desk, &key)), (None, None), "by chat: {by_chat}");
            assert!(!desk.tree(&next.definition).exists(), "nor are its files left");
            if let Some(asked) = asked {
                assert_eq!(became(&rt, &asked), "consent-required", "what the user allowed is taken back");
            }

            // Asked for after that, it is installed.
            install_first(&mut rt);
            assert_eq!((error(&rt), generation(&desk, &key)), (None, Some(1)));
            open_installed(&mut rt);
            choose(&mut rt, Message::CustomizationRemove);
            // The version before is there again, to be replaced once more.
            desk.web.publish(if by_chat { 5 } else { 3 }, std::slice::from_ref(&offer));
            refresh(&mut rt);
            install_first(&mut rt);
            desk.web.publish(if by_chat { 6 } else { 4 }, std::slice::from_ref(&next));
            refresh(&mut rt);
            assert_eq!((error(&rt), generation(&desk, &key)), (None, Some(1)));
        }
    }

    /// The page of what the catalog has becomes the page of what is installed, for the project it was installed for.
    #[test]
    fn a_package_installed_for_a_project_from_its_page_is_shown_as_it_is_installed_there() {
        let desk = Desk::new("shown-for-a-project");
        let offer = Offer::connector(false);
        let id = offer.definition["id"].as_str().unwrap().to_owned();
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let host = host(&rt);
        let window = rt.state.window();
        let asked = ask_to_install(&mut rt, install_request(&id, "this-project", "/tmp/cp-hub-project"));
        let shown = Shown::Offer { package: offer.key().id, part: None };
        host.customization_action(window, CustomizationAction::Show(shown)).unwrap();
        host.customization_action(window, CustomizationAction::ConfirmInstall(asked.clone())).unwrap();
        settle(&mut rt);
        assert_eq!(became(&rt, &asked), "committed");
        let (project_id, ..) = host.core.borrow().chat_project(window).unwrap();
        let here = ItemRef { id: offer.key().id, scope: InstallScope::Project { project_id } };
        let shown = host.core.borrow().windows.get(&window).unwrap().parts.extensions().shown().clone();
        assert_eq!(shown, Shown::Package(here));
    }

    #[test]
    fn a_catalog_that_is_taken_back_offers_nothing_more_and_ends_what_is_on_its_way() {
        let desk = Desk::new("revoked");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        let window = rt.state.window();
        let begun = {
            let host = host(&rt);
            let core = host.core.borrow();
            let (by, open) = ((window, ACCOUNT), BTreeSet::from([window]));
            core.extensions.lock().request_install(by, &open, &key.id, LedgerScope::Global).unwrap()
        };
        let InstallStep::Fetch(fetch) = begun else { panic!("it runs no code of its own") };
        let files = fetch.run().unwrap().seal().unwrap();

        *desk.web.revoked.lock().unwrap() = vec![1, 2];
        desk.web.publish(2, std::slice::from_ref(&offer));
        refresh(&mut rt);
        assert_eq!(failure(&rt), Some(Message::CustomizationCatalogUntrusted.key()));
        assert_eq!(offered(&rt), Vec::<String>::new(), "nobody vouches for it any more");
        let asked = ask_in_chat(&rt, install_request(&id, "all-projects", "/tmp/cp-hub-project"));
        assert_eq!(became(&rt, &asked), "source-unreachable", "nor in a chat");
        let late =
            host(&rt).core.borrow_mut().extensions_inline(|host, clock| host.install_files(files, clock.now_utc()));
        assert_eq!((late, state(&rt, &key)), (Err(CustomizationError::Withdrawn), None));

        // The next catalog is vouched for again.
        desk.web.publish(3, std::slice::from_ref(&offer));
        refresh(&mut rt);
        install_first(&mut rt);
        assert_eq!((error(&rt), generation(&desk, &key)), (None, Some(1)));
    }

    /// What was taken back while the application was closed is known after the start, whatever page is open. It is asked
    /// for once, holds up nothing and is told to nobody, and a page that opens a moment later does not ask again. A start
    /// that reaches nobody is as before; only then the page asks as it opens.
    #[test]
    fn a_start_learns_what_was_taken_back_with_no_page_open_and_tells_nobody() {
        let desk = Desk::new("read-at-start");
        let offer = Offer::connector(false);
        let (key, item) = (offer.key(), ItemRef { id: offer.key().id, scope: InstallScope::Global });
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        drop(rt);

        let first = format!("{ORIGIN}/catalog/v2/channels/trust.json");
        let is_gone = |rt: &Runtime<WindowShell>| {
            host(rt).core.borrow().extensions.view.package(&key.id, &key.scope).map(|row| row.is_withdrawn)
        };
        let starts = || {
            let host = desk.staged();
            host.connect_customization(desk.services()).unwrap();
            draws(&host, Surface::Conversation)
        };
        let opens = |rt: &mut Runtime<WindowShell>, page: Surface| host(rt).set_surface(rt.state.window(), page);
        // The page that opens asks with its next picture, and that is done by the end of the one after it.
        let looks = |rt: &mut Runtime<WindowShell>| {
            opens(rt, Surface::Customization);
            settle(rt);
            settle(rt);
        };

        desk.web.publish(2, &[]);
        let before = desk.web.times(&first);
        let asked = || desk.web.times(&first) - before;
        desk.web.stall(Some(first.clone()));
        let mut rt = starts();
        until(&mut rt, "nobody asks what is published", |_| asked() == 1);
        // It is on its way: the page says so as it opens, and what is installed can be used meanwhile.
        opens(&mut rt, Surface::Customization);
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host(&rt).customization_action(rt.state.window(), off).unwrap();
        until(&mut rt, "the switch waits for it", |rt| state(rt, &key) == Some(PackageRuntimeState::Disabled));
        let is_checking = |core: &HostCore| core.extensions.is_checking_catalog(&core.windows);
        assert_eq!((is_gone(&rt), is_checking(&host(&rt).core.borrow())), (Some(false), true));
        opens(&mut rt, Surface::Conversation);
        desk.web.stall(None);
        settle(&mut rt);
        assert_eq!((is_gone(&rt), error(&rt)), (Some(true), None));
        looks(&mut rt);
        assert_eq!((asked(), notice(&rt), error(&rt)), (1, None, None));
        drop(rt);

        desk.web.files.lock().unwrap().clear();
        let mut rt = starts();
        settle(&mut rt);
        settle(&mut rt);
        assert_eq!((asked(), is_gone(&rt), error(&rt)), (2, Some(true), None), "nobody is reached");
        looks(&mut rt);
        assert_eq!((asked(), notice(&rt), error(&rt)), (3, None, None));
    }

    /// `reconcileRemoteFirstPartyUpdates` of the released client: what the app came with follows the catalog, whatever
    /// page is open, and nobody presses for it or hears of it. What the user switched off stays off, what they chose
    /// themself waits for them, and an engine that runs keeps what it began with.
    #[test]
    fn the_packages_of_the_app_follow_the_catalog_by_themselves_while_no_engine_runs() {
        let desk = Desk::new("by-themselves");
        let ours = |version: u32| {
            // Each has other files than the one before.
            let mut offer = if version.is_multiple_of(2) { Offer::connector(false) } else { Offer::next() };
            offer.definition["version"] = json!(format!("1.0.{version}"));
            offer
        };
        // As much our own, and the user chose it.
        let chosen = |version: u32| {
            let mut offer = Offer::connector(false);
            let version = format!("1.0.{version}");
            for (field, value) in [("id", "package:design"), ("name", "design"), ("version", &version)] {
                offer.definition[field] = json!(value);
            }
            for (field, value) in [("id", "mcp:design"), ("sourceName", "design")] {
                offer.definition["entries"][0][field] = json!(value);
            }
            offer
        };
        let publish = |sequence: u32, versions: [u32; 2]| {
            desk.web.publish(sequence, &[ours(versions[0]), chosen(versions[1])]);
        };
        // The version of each with the one it could be brought to, and the parts of it that are off.
        let sees = |rt: &Runtime<WindowShell>| {
            let host = host(rt);
            let core = host.core.borrow();
            let of = |offer: Offer| {
                let key = offer.key();
                let row = core.extensions.view.package(&key.id, &key.scope)?;
                let off = row.package.components.iter().filter(|part| !part.enabled).map(|part| part.entry_id.clone());
                Some((row.package.facts.version.clone(), row.update.clone(), off.collect::<Vec<_>>()))
            };
            [of(ours(0)), of(chosen(0))]
        };
        let connector = ours(0).definition["entries"][0]["id"].as_str().unwrap().to_owned();
        let is = |version: &str, update: Option<&str>, off: &[&String]| {
            let off = off.iter().map(|part| (*part).clone()).collect::<Vec<_>>();
            Some((version.to_owned(), update.map(str::to_owned), off))
        };

        let mut rt = start_offering(&desk, &[ours(0), chosen(0)]);
        install_first(&mut rt);
        install_first(&mut rt);
        let item = ItemRef { id: ours(0).key().id, scope: InstallScope::Global };
        let off = CustomizationAction::TogglePart { item: item.clone(), part: connector.clone(), enabled: false };
        host(&rt).customization_action(rt.state.window(), off).unwrap();
        settle(&mut rt);
        publish(2, [1, 1]);
        refresh(&mut rt);
        let waits = is("1.0.0", Some("1.0.1"), &[]);
        assert_eq!((error(&rt), sees(&rt)), (None, [is("1.0.1", None, &[&connector]), waits.clone()]));

        // An engine runs, and the next one waits until it has ended, which takes a while once it is told to.
        let ends = |rt: &mut Runtime<WindowShell>, waiting: [_; 2]| {
            desk.launcher.is_in_between.store(true, Ordering::SeqCst);
            desk.launcher.generation.store(0, Ordering::SeqCst);
            for _ in 0..3 {
                settle(rt);
                assert_eq!(sees(rt), waiting, "the engine has not ended");
            }
            desk.launcher.is_in_between.store(false, Ordering::SeqCst);
        };
        desk.launcher.is_replaced();
        publish(3, [2, 1]);
        refresh(&mut rt);
        let waiting = || [is("1.0.1", Some("1.0.2"), &[&connector]), waits.clone()];
        assert_eq!(sees(&rt), waiting());
        let due = host(&rt).core.borrow().extensions.lock().own_updates().len();
        assert_eq!(due, 0, "nothing is fetched that cannot be used yet");
        ends(&mut rt, waiting());
        let is_there = |version: &'static str| {
            let expected = [is(version, None, &[&connector]), waits.clone()];
            move |rt: &Runtime<WindowShell>| sees(rt) == expected
        };
        until(&mut rt, "it is not brought up to date after the engine", is_there("1.0.2"));
        drop(rt);

        // A start brings the next, with another page open. An engine that begins while its files are on their way keeps
        // what is there.
        publish(4, [3, 1]);
        let files = ours(3).address();
        let asked = desk.web.times(&files);
        desk.web.stall(Some(files.clone()));
        let started = desk.staged();
        started.connect_customization(desk.services()).unwrap();
        let mut rt = draws(&started, Surface::Conversation);
        until(&mut rt, "nobody asks for the files", |_| desk.web.times(&files) > asked);
        desk.launcher.is_in_between.store(true, Ordering::SeqCst);
        desk.web.stall(None);
        settle(&mut rt);
        let waiting = || [is("1.0.2", Some("1.0.3"), &[&connector]), waits.clone()];
        assert_eq!(sees(&rt), waiting(), "an engine is about to read what is installed");
        desk.launcher.is_replaced();
        ends(&mut rt, waiting());
        until(&mut rt, "it is not brought up to date after the engine", is_there("1.0.3"));
        host(&rt).set_surface(rt.state.window(), Surface::Customization);
        settle(&mut rt);
        assert_eq!((notice(&rt), error(&rt)), (None, None), "nobody hears of it");

        // What the user removed is not brought back.
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item)).unwrap();
        settle(&mut rt);
        publish(5, [4, 1]);
        refresh(&mut rt);
        assert_eq!(sees(&rt), [None, waits]);
    }

    /// The last engine has ended, and the lane has no place for what waited for that. It comes at a later look: neither
    /// another engine nor another catalog has to come first.
    #[test]
    fn a_newer_version_that_waited_for_the_engine_comes_once_its_lane_has_a_place() {
        let desk = Desk::new("own-late");
        let of = |mut offer: Offer, version: &str| {
            offer.definition["version"] = json!(version);
            offer
        };
        let mut rt = start_offering(&desk, &[of(Offer::connector(false), "1.0.0")]);
        install_first(&mut rt);
        let version = |rt: &Runtime<WindowShell>| {
            let (key, host) = (Offer::connector(false).key(), host(rt));
            let core = host.core.borrow();
            core.extensions.view.package(&key.id, &key.scope).map(|row| row.package.facts.version.clone())
        };
        desk.launcher.is_replaced();
        desk.web.publish(2, &[of(Offer::next(), "1.0.1")]);
        refresh(&mut rt);
        assert_eq!(version(&rt).as_deref(), Some("1.0.0"), "an engine keeps what it began with");
        desk.launcher.generation.store(0, Ordering::SeqCst);
        let app = host(&rt);
        let held = app.core.borrow_mut().fill_lane(LaneName::Host);
        app.core.borrow_mut().go_by_engine();
        drop(held);
        app.core.borrow_mut().empty_lane(LaneName::Host);
        assert_eq!(version(&rt).as_deref(), Some("1.0.0"), "there was no place");
        until(&mut rt, "it does not come any more", |rt| version(rt).as_deref() == Some("1.0.1"));
    }

    /// The ledger cannot be opened: a folder is in its place, until what this hands back is called.
    fn without_the_ledger(desk: &Desk) -> impl FnOnce() + use<> {
        let ledger = desk.compose().layout.path(LayoutKey::PackagesDb).to_path_buf();
        let aside = desk.root.join("ledger-before");
        codepuppy_platform::own_files::place_folder(&ledger, &aside).unwrap();
        write_durable(&ledger.join("held"), b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        move || {
            codepuppy_platform::own_files::remove_folder(&ledger).unwrap();
            codepuppy_platform::own_files::place_folder(&aside, &ledger).unwrap();
        }
    }

    /// Only the ledger says whether the publication which was kept is taken back. A start that cannot read it offers
    /// nothing of it. Once the ledger is there again, what was not taken back is offered.
    #[test]
    fn what_was_taken_back_does_not_come_back_with_a_ledger_that_cannot_be_read() {
        let offer = Offer::connector(false);
        for (is_taken_back, offers) in [(true, 0), (false, 1)] {
            let desk = Desk::new(if is_taken_back { "kept-unread" } else { "kept-read-later" });
            let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
            if is_taken_back {
                *desk.web.revoked.lock().unwrap() = vec![1, 2];
                desk.web.publish(2, std::slice::from_ref(&offer));
                refresh(&mut rt);
                assert_eq!(offered(&rt), Vec::<String>::new());
            }
            drop(rt);

            desk.web.files.lock().unwrap().clear();
            let put_back = without_the_ledger(&desk);
            let mut rt = desk.start();
            let catalog = |rt: &Runtime<WindowShell>| host(rt).core.borrow().extensions.view.catalog.len();
            let unread = (host(&rt).core.borrow().extensions.view.is_unreadable, catalog(&rt));

            put_back();
            host(&rt).customization_action(rt.state.window(), CustomizationAction::ReadAgain).unwrap();
            settle(&mut rt);
            let read = (host(&rt).core.borrow().extensions.view.is_unreadable, catalog(&rt));
            assert_eq!((unread, read), ((true, 0), (false, offers)), "taken back: {is_taken_back}");
            press(&mut rt, "app/customize-packages");
            assert_eq!(offered(&rt).len(), offers);
        }
    }

    /// That nobody can read what the user changed about the abilities of the engine is not that they changed nothing:
    /// what was read last holds on, the page says that it could not be read, and nothing is written over it. Where it was
    /// never read all of them are offered: to hide one is a convenience and no permission, and nobody loses one for that.
    /// Once it can be read it counts again, for an engine that runs as well, and a plugin that one is loading is not
    /// taken for one that went down with the application.
    #[test]
    fn nobody_loses_an_agent_or_what_they_changed_while_that_cannot_be_read() {
        const DAMAGED: &str = r#"{"hidden":3}"#;
        let desk = Desk::new("builtin-unread");
        let mut rt = desk.start();
        let hide = |agent: &str| BuiltinEdit::Hide { agent: agent.to_owned(), is_hidden: true };
        let edits = |rt: &Runtime<WindowShell>, edit: &BuiltinEdit| {
            host(rt).core.borrow_mut().extensions_inline(|host, clock| host.edit_builtin(edit, clock.now_utc()))
        };
        let kept = || desk.ledger().builtin_policy().unwrap().unwrap();
        let keep = |document: &str| {
            let (ledger, at) = (desk.ledger(), desk.clock.now_utc());
            ledger.recover_incomplete_transactions(at).unwrap();
            ledger.save_builtin_policy_tx(document, at).unwrap();
        };
        // The agents that are offered, and whether the page says that it could not read something.
        let offered = |rt: &Runtime<WindowShell>| {
            let hidden = host(rt).core.borrow().extensions.view.builtin.hidden.clone();
            let offered = AGENTS.into_iter().filter(|agent| !hidden.contains(*agent));
            (Vec::from_iter(offered).join(" "), page(rt).find("customization/unread").is_some())
        };
        let known = (String::from("build explore general"), false);
        edits(&rt, &hide("plan")).unwrap();
        let whole = kept();
        keep(DAMAGED);
        install_for(&rt, LedgerScope::Global, superpowers());
        settle(&mut rt);
        assert_eq!(offered(&rt), (known.0.clone(), true), "it was read before");
        // It is read again as they come back to the page.
        keep(&whole);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Show(Shown::List)).unwrap();
        settle(&mut rt);
        assert_eq!(offered(&rt), known);
        keep(DAMAGED);
        drop(rt);

        let mut rt = desk.start();
        let all = (String::from("build explore general plan"), true);
        assert_eq!(offered(&rt), all, "it was never read");
        let unread = CustomizationError::Ledger(PackagesDbError::Integrity);
        assert_eq!((edits(&rt, &hide("explore")), kept().as_str()), (Err(unread), DAMAGED));
        desk.runs_engine(&rt);
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let key = PackageKey { id, scope: InstallScope::Global };
        let load = SidecarInbound::HostCodeBegin(load_request(&desk, &key));
        let engine = AskingEngine { generation: desk.launcher.present().unwrap(), ..engine() };
        let admitted = host(&rt).sidecar_answers().answer(&engine, &load);
        assert!(matches!(admitted, Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(_)))), "{admitted:?}");
        keep(&whole);
        press(&mut rt, "customization/unread:retry");
        assert_eq!((offered(&rt), state(&rt, &key)), (known.clone(), Some(PackageRuntimeState::Active)));
        let told = || std::mem::take(&mut *desk.launcher.loads.lock().unwrap()).pop();
        let hides_it = Some(json!({ "agents": { "plan": { "hidden": true } } }));
        assert_eq!(told(), hides_it);
        drop(rt);

        // With a ledger that cannot be opened nobody knows it either.
        let put_back = without_the_ledger(&desk);
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        assert_eq!((offered(&rt), told()), (all.clone(), None));
        put_back();
        press(&mut rt, "customization/unread:retry");
        assert_eq!((offered(&rt), told()), (known, hides_it));
        drop(rt);

        // The user may begin anew without it.
        keep(DAMAGED);
        let mut rt = desk.start();
        assert_eq!((offered(&rt), edits(&rt, &BuiltinEdit::Reset)), (all.clone(), Ok(())));
        settle(&mut rt);
        assert_eq!(offered(&rt), (all.0, false));
        assert_ne!(kept(), DAMAGED);
    }

    /// An engine that began while nobody could read what is installed has nothing of it. What can be read again comes to
    /// it like any other change: it loads the packages, another takes its place for their code, and it is told of the
    /// connectors. A start is no change: no engine is there before it has read the ledger.
    #[test]
    fn an_engine_hears_of_what_can_be_read_again_as_of_an_install() {
        let desk = Desk::new("read-again");
        let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
        let key = PackageKey { id, scope: InstallScope::Global };
        // How often it was asked to load the packages, and for other code of one; the connectors it was told of; and
        // how the page has the package.
        let told = |rt: &mut Runtime<WindowShell>| {
            settle(rt);
            let asked = std::mem::take(&mut *desk.launcher.loads.lock().unwrap()).len();
            let turned = std::mem::take(&mut *desk.launcher.turned.lock().unwrap());
            (asked, desk.launcher.code_changes.swap(0, Ordering::SeqCst), turned, state(rt, &key))
        };
        let as_installed = || (1, 1, vec![("docs".to_owned(), true)], Some(PackageRuntimeState::PendingReload));
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        install_for(&rt, LedgerScope::Global, superpowers());
        install_for(&rt, LedgerScope::Global, docs_plugin());
        assert_eq!(told(&mut rt), as_installed());
        drop(rt);
        let mut rt = desk.start_staged();
        let started = told(&mut rt);
        assert_eq!((started.0, started.1, started.2), (0, 0, vec![]), "a start tells nobody");
        drop(rt);

        for way in ["once", "twice", "unwritten"] {
            let put_back = without_the_ledger(&desk);
            let mut rt = desk.start_staged();
            desk.runs_engine(&rt);
            assert_eq!(told(&mut rt), (0, 0, vec![], None));
            put_back();
            let list = (way == "unwritten").then(|| hold_the_list(&desk));
            press_only(&mut rt, "customization/unread:retry");
            if way == "twice" {
                // The list beside the page has a button for it as well.
                host(&rt).core.borrow_mut().retry_extensions().unwrap();
            }
            let read = told(&mut rt);
            let Some(list) = list else {
                assert_eq!(read, as_installed(), "{way}");
                continue;
            };
            // The engine would load what was there before, and is asked once the list is written.
            assert_eq!((read.0, read.1, read.2), (0, 0, vec![("docs".to_owned(), true)]));
            codepuppy_platform::own_files::remove_folder(&list).unwrap();
            install_for(&rt, LedgerScope::Global, notes_plugin());
            let written = told(&mut rt);
            assert_eq!((written.0, written.1, written.3), (1, 1, Some(PackageRuntimeState::PendingReload)));
        }
    }

    /// Before anything is kept there is no ledger, and the user decided nothing yet. One that cannot be read does not say
    /// so: they may have answered.
    #[test]
    fn nobody_is_asked_about_a_project_while_what_they_decided_cannot_be_read() {
        let desk = Desk::new("answered-before");
        let folder = CanonicalDirectory::new("/tmp/cp-hub-a").unwrap();
        let plugins = vec![ProjectPlugin::new("a.js", "/tmp/cp-hub-a/.codepuppy/plugins/a.js")];
        let brings = ProjectExtensions { plugins, ..ProjectExtensions::default() };
        let asks = |rt: &Runtime<WindowShell>| {
            host(rt).core.borrow().extensions.lock().project_question(&folder, Ok(brings.clone()), "en")
        };
        let rt = desk.start();
        assert_eq!(asks(&rt), Ok(Some(project_extensions::Asks::ToLoad(brings.clone()))));
        install_for(&rt, LedgerScope::Global, superpowers());
        assert_eq!(asks(&rt), Ok(Some(project_extensions::Asks::ToLoad(brings.clone()))));
        drop(rt);
        let put_back = without_the_ledger(&desk);
        assert!(matches!(asks(&desk.start()), Err(CustomizationError::LedgerUnavailable(_))));
        put_back();
    }

    #[test]
    fn an_install_the_app_ended_in_before_its_commit_leaves_nothing_and_can_be_asked_for_again() {
        let desk = Desk::new("ended-on-the-way");
        let offer = Offer::connector(false);
        let (key, tree) = (offer.key(), desk.tree(&offer.definition));
        let rt = start_offering(&desk, std::slice::from_ref(&offer));
        let window = rt.state.window();
        let begun = {
            let host = host(&rt);
            let core = host.core.borrow();
            let (by, open) = ((window, ACCOUNT), BTreeSet::from([window]));
            core.extensions.lock().request_install(by, &open, &key.id, LedgerScope::Global).unwrap()
        };
        let InstallStep::Fetch(fetch) = begun else { panic!("it runs no code of its own") };
        let files = fetch.run().unwrap().seal().unwrap();
        assert!(tree.join("README.md").exists());
        drop((files, rt));

        let mut rt = desk.start();
        assert_eq!((state(&rt, &key), desk.published_package(&key), generation(&desk, &key)), (None, None, None));
        assert!(!tree.exists(), "what was unpacked is gone");
        install_connector(&mut rt);
        assert_eq!(
            (state(&rt, &key), generation(&desk, &key)),
            (Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn)), Some(1))
        );
    }

    /// While the list the engines read cannot be written, as on a full disk, a change is in the ledger alone.
    fn hold_the_list(desk: &Desk) -> PathBuf {
        let list = desk.compose().runtime_snapshot.path().to_path_buf();
        codepuppy_platform::own_files::place_folder(&list, &desk.root.join("list-before")).ok();
        write_durable(&list.join("held"), b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        list
    }

    #[test]
    fn nobody_is_told_that_a_package_is_there_which_no_engine_knows_of() {
        let desk = Desk::new("list-unwritten");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        for by_chat in [false, true] {
            let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
            let list = hold_the_list(&desk);
            install_first(&mut rt);
            assert_eq!(error(&rt), Some(CustomizationError::SnapshotUnpublished.into()));
            assert_eq!(generation(&desk, &key), Some(1), "its rows are there");

            // Asked for again while that is so, it is not there either.
            let ask = |rt: &Runtime<WindowShell>| {
                became(rt, &ask_in_chat(rt, install_request(&id, "all-projects", "/tmp/cp-hub-project")))
            };
            assert_eq!(ask(&rt), "transaction-failed");

            codepuppy_platform::own_files::remove_folder(&list).unwrap();
            if by_chat {
                assert_eq!(ask(&rt), "was there");
            } else {
                host(&rt).customization_action(rt.state.window(), CustomizationAction::Install(item.clone())).unwrap();
                settle(&mut rt);
            }
            assert!(desk.published_package(&key).is_some(), "by chat: {by_chat}");
            drop(rt);
            // Nothing is left for the next start to make up for.
            let mut rt = desk.start();
            assert_eq!(host(&rt).ledger_recovery(), LedgerRecovery::default());
            host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(item.clone())).unwrap();
            settle(&mut rt);
        }
    }

    /// The engines of this run read what this run wrote. As long as it could write nothing, nobody is told that
    /// something is there which the run before had installed.
    #[test]
    fn a_start_that_could_not_write_the_list_owes_it_to_whoever_asks() {
        let desk = Desk::new("list-unwritten-at-start");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        install_first(&mut rt);
        assert!(error(&rt).is_none() && desk.published_package(&key).is_some());
        drop(rt);

        let list = hold_the_list(&desk);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        let ask = || became(&rt, &ask_in_chat(&rt, install_request(&id, "all-projects", "/tmp/cp-hub-project")));
        let unwritten = ask();
        codepuppy_platform::own_files::remove_folder(&list).unwrap();
        assert_eq!((unwritten.as_str(), ask().as_str()), ("transaction-failed", "was there"));
        assert!(desk.published_package(&key).is_some());
    }

    /// What is still owed for one package says nothing about another, which the engines know as it was asked for. It
    /// stays owed.
    #[test]
    fn a_package_is_there_whatever_is_owed_for_another() {
        let desk = Desk::new("owed-for-another");
        let offer = Offer::connector(false);
        let (key, id) = (offer.key(), offer.definition["id"].as_str().unwrap().to_owned());
        let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
        install_first(&mut rt);
        install_for(&rt, LedgerScope::Global, notes_plugin());
        let other = PackageKey {
            id: PackageId::new(notes_plugin().definition["id"].as_str().unwrap()).unwrap(),
            ..key.clone()
        };
        let item = |key: &PackageKey| ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let act = |rt: &mut Runtime<WindowShell>, action| {
            let window = rt.state.window();
            host(rt).record_intent_result(window, host(rt).customization_action(window, action));
            settle(rt);
            error(rt)
        };
        let list = hold_the_list(&desk);
        let off = act(&mut rt, CustomizationAction::ToggleEnabled { item: item(&other), enabled: false });
        assert_eq!(off, Some(CustomizationError::SnapshotUnpublished.into()));

        let by_chat = ask_in_chat(&rt, install_request(&id, "all-projects", "/tmp/cp-hub-project"));
        let on_page = act(&mut rt, CustomizationAction::Install(item(&key)));
        assert_eq!((became(&rt, &by_chat).as_str(), on_page), ("was there", None));

        codepuppy_platform::own_files::remove_folder(&list).unwrap();
        assert_eq!(act(&mut rt, CustomizationAction::Install(item(&key))), None);
        let entries = desk.published_package(&other).unwrap()["entries"].as_array().unwrap().clone();
        assert!(entries.iter().all(|entry| entry["enabled"] == json!(false)), "it is published with that: {entries:?}");
    }

    /// Two windows may import the same entry of another tool. The later one hears that it is there, also while a
    /// change of another package could not be published.
    #[test]
    fn an_entry_that_was_imported_already_is_there_whatever_is_owed_for_another() {
        let fx = ForeignFixture::new("owed-for-another");
        let desk = Desk::new("foreign-owed-for-another");
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelp cleanly.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        let (hosted, window) = (host(&rt), rt.state.window());
        let batch = hosted.core.borrow_mut().own::<ExtensionsScope>().window(window).unwrap().foreign.take_batch();
        let item = batch.unwrap().0;
        let import = || {
            let (extensions, at) = (Arc::clone(hosted.core.borrow().extensions.shared()), desk.clock.now_utc());
            let ready = ForeignEntry::of(&item, &extensions, ACCOUNT, at).unwrap().seal().unwrap();
            hosted.core.borrow_mut().extensions_inline(|host, _| host.install_from_outside(&item, ready, at))
        };
        assert_eq!(import(), Ok(true));

        install_for(&rt, LedgerScope::Global, notes_plugin());
        let id = PackageId::new(notes_plugin().definition["id"].as_str().unwrap()).unwrap();
        let other = PackageKey { id, scope: InstallScope::Global };
        let list = hold_the_list(&desk);
        let off = |host: &mut ExtensionsHost, clock: &dyn ClockPort| host.set_enabled(&other, false, clock.now_utc());
        let off = hosted.core.borrow_mut().extensions_inline(off);
        assert_eq!(off, Err(CustomizationError::SnapshotUnpublished));
        assert_eq!(import(), Ok(false));
        codepuppy_platform::own_files::remove_folder(&list).unwrap();
    }

    #[test]
    fn what_a_later_change_published_already_fails_no_import_after_it() {
        let fx = ForeignFixture::new("owed-and-made-up-for");
        let desk = Desk::new("foreign-owed-and-made-up-for");
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelp cleanly.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        let list = hold_the_list(&desk);
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, Some(PageDialog::Import), "its list could not be written");
        codepuppy_platform::own_files::remove_folder(&list).unwrap();

        // The user switches it off meanwhile, which publishes both.
        let key = desk.ledger().installed_packages().unwrap()[0].key.clone();
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let off = CustomizationAction::ToggleEnabled { item, enabled: false };
        host(&rt).customization_action(rt.state.window(), off).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Disabled)));

        fx.put(&fx.home.join(".claude/agents/later.md"), b"---\nname: later\n---\nHelp later.\n");
        host(&rt).customization_action(rt.state.window(), CustomizationAction::RefreshForeign).unwrap();
        settle(&mut rt);
        let at = props_of(&rt).foreign.rows.iter().position(|row| row.name == "later").unwrap();
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ToggleForeign(at)).unwrap();
        settle(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None, "{:?}", props_of(&rt).foreign.rows);
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 2);
    }

    /// The page asks for as long as the user takes. Who asks for the same meanwhile asks nothing new, and a clear of the
    /// data does not wait for them: it takes the question along, and what the engine asked for with it.
    #[test]
    fn an_install_nobody_decided_yet_is_asked_about_once_and_goes_with_a_clear_of_the_data() {
        let desk = Desk::new("chat-install-late");
        let offer = Offer::connector(false);
        let id = offer.definition["id"].as_str().unwrap().to_owned();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        let everywhere = || install_request(&id, "all-projects", "/tmp/cp-hub-project");
        let first = ask_to_install(&mut rt, everywhere());
        let again = ask_in_chat(&rt, everywhere());
        assert_eq!(host(&rt).core.borrow().extensions.lock().view().requested.len(), 1, "it is the same question");
        press(&mut rt, "customization/request:allow");
        assert_eq!([became(&rt, &first), became(&rt, &again)], ["committed", "committed"]);

        open_installed(&mut rt);
        choose(&mut rt, Message::CustomizationRemove);
        let asked = ask_to_install(&mut rt, everywhere());
        let line = "[@codepuppy/ext] {\"event\":\"secret-mask.failed\",\"phase\":\"read\",\"errorCode\":\"EIO\",\
                    \"sourceKind\":\"npmrc\",\"outcome\":\"file-deferred\"}";
        host(&rt).runtime_diagnostics().record_unmasked(UnmaskedSecret::told_in(line, 1).unwrap());
        assert_eq!(diagnosis(&rt)["diagnostics"].as_array().unwrap().len(), 1);
        host(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
        until(&mut rt, "the clear", |rt| matches!(host(rt).clear_phase(), ClearPhase::Completed { .. }));
        settle(&mut rt);
        assert!(page(&rt).find("customization/request").is_none());
        assert_eq!((became(&rt, &asked).as_str(), on_record(&desk, &offer.key())), ("unknown", false));
        let told = diagnosis(&rt);
        assert_eq!((&told["extensions"], &told["diagnostics"]), (&json!([]), &json!([])));
    }

    /// What an engine asks about the skill called `name`, as `skillConsentHost` of `packages/core/src/skill` does.
    fn about_skill(name: &str, mut command: Value) -> SidecarInbound {
        let uri = format!("skill://{name}");
        command["ref"] = json!({ "scope": { "kind": "global" }, "serverKey": "docs", "uri": uri });
        command["serverName"] = "Docs".into();
        let command = Some(serde_json::from_value(command).unwrap());
        SidecarInbound::SkillConsent(Box::new(SkillConsentRequest { command }))
    }

    /// Its connector lists it with `body`: the list of a server names every file.
    fn skill_seen(name: &str, body: &[u8]) -> SidecarInbound {
        let (uri, digest) = (format!("skill://{name}"), Sha256Digest::hash_bytes(body).to_prefixed());
        let files = json!([{ "uri": format!("{uri}/SKILL.md"), "digest": digest, "size": body.len() }]);
        let entry = json!({ "uri": uri, "frontmatter": { "name": name, "description": "怎样写" }, "resources": files });
        about_skill(name, json!({ "action": "observe", "observation": { "entry": entry } }))
    }

    /// How the consent stands an engine is told of for `asked`.
    fn skill_consent(rt: &Runtime<WindowShell>, asked: SidecarInbound) -> String {
        match ask(rt, asked) {
            HostReply::SkillConsent(told) => {
                let told = serde_json::to_value(told).unwrap();
                told["reply"]["consent"]["state"].as_str().unwrap_or_else(|| panic!("{told}")).to_owned()
            }
            other => panic!("{other:?}"),
        }
    }

    /// The skills the page asks the user about.
    fn asked_skills(rt: &Runtime<WindowShell>) -> Vec<String> {
        let page = page(rt);
        let rows = (0..4).filter_map(|at| page.component::<SettingRow>(&format!("customization/skill{at}")));
        rows.map(|row| format!("{} · {}", told(&row.title), told(row.description.as_ref().unwrap()))).collect()
    }

    /// With everything the application kept go the questions about skills: neither does one wait for the user any more,
    /// nor did they put one off. Whatever is seen after that is new.
    #[test]
    fn nothing_of_the_questions_about_skills_outlives_a_data_clear() {
        let desk = Desk::new("skill-clear");
        let mut rt = desk.start();
        for name in ["写作", "画图"] {
            assert_eq!(skill_consent(&rt, skill_seen(name, b"one")), "unapproved");
        }
        settle(&mut rt);
        press(&mut rt, "customization/skill1:later");
        assert_eq!(asked_skills(&rt), ["写作 · Docs · 怎样写"]);

        host(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
        until(&mut rt, "the clear", |rt| matches!(host(rt).clear_phase(), ClearPhase::Completed { .. }));
        settle(&mut rt);
        let left = asked_skills(&rt);
        assert_eq!(skill_consent(&rt, skill_seen("画图", b"one")), "unapproved");
        settle(&mut rt);
        assert_eq!((left, asked_skills(&rt)), (Vec::new(), vec![String::from("画图 · Docs · 怎样写")]));
    }

    /// `mcp-2026-skills-and-tasks`, ADR-054#mcp: consent is for one content, given by the user, and kept.
    #[test]
    fn a_connectors_skill_is_used_only_as_the_user_agreed_to_it() {
        let desk = Desk::new("skill-consent");
        let mut rt = desk.start();
        let observe = |body: &[u8]| skill_seen("写作", body);
        let read = || about_skill("写作", json!({ "action": "read" }));
        let (consent, prompt) = (skill_consent, asked_skills);

        assert_eq!(consent(&rt, observe(b"one")), "unapproved");
        settle(&mut rt);
        let asked = ["写作 · Docs · 怎样写"];
        assert_eq!(prompt(&rt), asked);
        // For a while nobody can read what they decided, as a clear closes the ledger: it is not let through, and they
        // are asked still.
        install_for(&rt, LedgerScope::Global, superpowers());
        {
            let host = host(&rt);
            let own = &mut host.core.borrow_mut().extensions;
            let (closed, list) = (own.source.closed(), own.runtime_snapshot.clone());
            let look = put_ledger(&own.host, closed, list, GENERATION, desk.clock.as_ref());
            own.show(look);
        }
        settle(&mut rt);
        let HostReply::SkillConsent(told) = ask(&rt, read()) else { panic!("another answer") };
        assert_eq!(
            (serde_json::to_value(told).unwrap()["reply"]["ok"].take(), prompt(&rt)),
            (json!(false), asked.map(String::from).to_vec())
        );
        host(&rt).core.borrow_mut().retry_extensions().unwrap();
        settle(&mut rt);
        assert_eq!(prompt(&rt), asked);
        // Put off: it stays unapproved, and the user is not asked again about the same content.
        press(&mut rt, "customization/skill0:later");
        assert_eq!(consent(&rt, observe(b"one")), "unapproved");
        settle(&mut rt);
        assert_eq!(prompt(&rt), Vec::<String>::new());

        assert_eq!(consent(&rt, observe(b"two")), "unapproved");
        settle(&mut rt);
        press(&mut rt, "customization/skill0:allow");
        assert_eq!((error(&rt), prompt(&rt)), (None, Vec::new()));
        assert_eq!(consent(&rt, read()), "approved");
        drop(rt);

        // It is kept, for that content and no other.
        let mut rt = desk.start();
        assert_eq!(consent(&rt, observe(b"two")), "approved");
        assert_eq!(consent(&rt, observe(b"three")), "changed");
        settle(&mut rt);
        assert_eq!(prompt(&rt).len(), 1, "the user is asked about what it became");
        assert_eq!(consent(&rt, read()), "changed");
    }

    // ── files the user names, and what a package lets them set ──────────────────────────────────

    /// Types `text` into the field keyed `key`, as an input method hands it over.
    fn type_text(rt: &mut Runtime<WindowShell>, key: &str, text: &str) {
        assert!(host(rt).handle_ime(rt.state.window(), &Ime::Commit(text.to_owned()), Some(key)), "{key} takes text");
        settle(rt);
    }

    /// The text the field keyed `key` shows.
    fn field(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
        Some(page(rt).component::<TextField>(key)?.value.clone())
    }

    /// Writes a file of another tool and has its path typed and imported on the page that is shown.
    fn import_file(rt: &mut Runtime<WindowShell>, path: &Path, content: &[u8]) {
        write_durable(path, content, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        host(rt).customization_action(rt.state.window(), CustomizationAction::Show(Shown::List)).unwrap();
        settle(rt);
        choose_in(rt, ADD_KEY, Message::CustomizationImport);
        type_text(rt, IMPORT_INPUT_KEY, path.to_str().unwrap());
        press(rt, IMPORT_KEY);
    }

    /// The packages on record that came from a file on this computer.
    fn imported(desk: &Desk) -> Vec<PackageKey> {
        let ledger = PackagesDb::open_existing(&desk.compose().layout, Arc::new(PlatformWriteHardening)).unwrap();
        let packages = ledger.map(|ledger| ledger.installed_packages().unwrap()).unwrap_or_default();
        packages.into_iter().map(|package| package.key).filter(|key| key.id.as_str().starts_with("local:")).collect()
    }

    /// ADR-023#import and ADR-024#inheritance: the user names a file of another tool, sees what it would
    /// become, and agrees; a credential in it is not taken over but asked for, sealed, and never shown.
    #[test]
    fn a_connector_of_another_tool_is_imported_by_its_path_and_runs_once_its_key_was_entered() {
        const CONFIG: &str = r#"{
            "numStartups": 3,
            // As the README of the npm package has it.
            "mcpServers": {
                "github": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "FAKE-in-the-file" },
                },
            },
        }"#;
        let desk = Desk::new("import-connector");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        import_file(&mut rt, &desk.root.join("other-tool/mcp.json"), CONFIG.as_bytes());
        assert_eq!((error(&rt), field(&rt, IMPORT_INPUT_KEY)), (None, None), "it is read, and asked about");
        let page_now = page(&rt);
        let asked = page_now.component::<ConsentDialog>(CONSENT_KEY).expect("the user reads what comes along");
        assert!(!asked.items.is_empty() && !format!("{asked:?}").contains("FAKE-"), "{asked:?}");
        assert_eq!(imported(&desk), [], "nothing is installed before the user agreed");

        press(&mut rt, "customization/consent:allow");
        let [key] = &imported(&desk)[..] else { panic!("one package") };
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::NeedsAuth(ConnectorWait::Key))));
        let package = desk.published_package(key).unwrap();
        let root = PathBuf::from(package["packageRoot"].as_str().unwrap());
        let copy = String::from_utf8(read(&root.join("mcp.json"))).unwrap();
        assert!(copy.contains("{secret:") && !copy.contains("FAKE-"), "{copy}");

        // Its key is typed as dots, and saved sealed.
        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some(""));
        type_text(&mut rt, option_input(0), "FAKE-typed");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••••••"));
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••"), "it only says that there is one");
        let on = || desk.launcher.on.lock().unwrap().clone();
        assert_eq!(
            on(),
            [(String::from("github"), vec![String::from("FAKE-typed")])],
            "an engine that runs has it now"
        );
        let package = desk.published_package(key).unwrap();
        let [reference] = &package["secretRefs"].as_object().unwrap().values().collect::<Vec<_>>()[..] else {
            panic!("{package}")
        };
        let sealed = reference.as_str().unwrap().strip_prefix("{file:").and_then(|path| path.strip_suffix('}'));
        let sealed = PathBuf::from(sealed.unwrap());
        assert!(sealed.is_file());
        assert_no_plaintext_below(&desk.root, "FAKE-typed");
        assert!(!desk.published().to_string().contains("FAKE-"), "the snapshot names it and no more");
        drop(rt);
        let held = |rt: &Runtime<WindowShell>| -> Vec<String> {
            let held = host(rt).core.borrow().extensions.lock().package_credentials().held();
            held.into_iter().map(|credential| credential.value.expose_secret().clone()).collect()
        };

        // Its file cannot be read for a moment as the app starts. That is said, and the next look has the key.
        let allow = |mode: &str| run_tool("/bin/chmod", &[mode, &sealed.to_string_lossy()], &desk.root);
        allow("000");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        let unread = (held(&rt), props_of(&rt).ledger);
        allow("600");
        assert_eq!(unread, (Vec::new(), Reading::Failed));
        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••"), "there is one");
        assert_eq!((held(&rt), props_of(&rt).ledger), (vec![String::from("FAKE-typed")], Reading::Known));
        drop(rt);

        // It is there after a start, still delivered to the engine, and gone with the package.
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(held(&rt), ["FAKE-typed"]);
        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••"));
        press(&mut rt, "customization/options-cancel");
        choose(&mut rt, Message::CustomizationRemove);
        assert_eq!((error(&rt), imported(&desk), on()), (None, Vec::new(), Vec::new()));
        assert_eq!(read_raw(&sealed).unwrap(), RawReadOutcome::Missing);
    }

    /// The user types a connector of their own: what it is called, how it is started or where it is, its settings and its
    /// keys (`addCustomMcp` of the released client). One press adds it. What is wrong is told at its field, what was typed
    /// stays until it was added, and a key is sealed and goes to that connector alone.
    #[test]
    fn a_connector_the_user_types_is_added_by_one_press_and_given_its_keys() {
        use OwnConnectorField::{Address, Command, Name, Secrets, Settings};
        let desk = Desk::new("own-connector");
        let mut rt = desk.start();
        let open = |rt: &mut Runtime<WindowShell>| {
            press(rt, "app/customize-connectors");
            choose_in(rt, ADD_KEY, Message::CustomizationOwn);
        };
        let write = |rt: &mut Runtime<WindowShell>, texts: &[(OwnConnectorField, &str)]| {
            texts.iter().for_each(|(field, text)| type_text(rt, field.key(), text));
        };
        let wipe = |rt: &mut Runtime<WindowShell>, field: OwnConnectorField| {
            let back = KeyEvent { key: Key::Backspace, mods: Mods::NONE };
            for _ in 0..own_connector(rt).unwrap()[field as usize].chars().count() {
                assert!(host(rt).handle_key(rt.state.window(), &back, Some(field.key())));
            }
            settle(rt);
        };
        let refused = |rt: &Runtime<WindowShell>| props_of(rt).own_connector.refused;
        let empty = || Some([const { String::new() }; 5]);
        let own = || -> Vec<PackageKey> {
            let ledger = PackagesDb::open_existing(&desk.compose().layout, Arc::new(PlatformWriteHardening)).unwrap();
            let packages = ledger.map(|ledger| ledger.installed_packages().unwrap()).unwrap_or_default();
            packages.into_iter().map(|package| package.key).filter(|key| key.id.as_str().starts_with("user:")).collect()
        };
        let on = || desk.launcher.on.lock().unwrap().clone();
        let has = |name: &str, key: &str| (name.to_owned(), vec![key.to_owned()]);

        // A program. A line that is no setting would be missing from the connector: it is told, and can be completed.
        open(&mut rt);
        write(&mut rt, &[(Name, "notes"), (Command, "npx -y @a/notes"), (Settings, "REGION=cn\nLIMIT")]);
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!((refused(&rt), own()), (Some((Settings, Message::CustomizationOwnRefused)), Vec::new()));
        write(&mut rt, &[(Settings, "=3"), (Secrets, "NOTES_TOKEN=FAKE-typed")]);
        assert_eq!(refused(&rt), None);
        // Whoever looks up the key elsewhere finds the form as it was.
        press(&mut rt, "customization/own-cancel");
        open(&mut rt);
        let typed = ["notes", "npx -y @a/notes", "", "REGION=cn\nLIMIT=3", "NOTES_TOKEN=••••••••••"];
        assert_eq!(own_connector(&rt), Some(typed.map(String::from)));
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已添加『notes』")));
        let [notes] = &own()[..] else { panic!("one package") };
        assert_eq!((state(&rt, notes), on()), (Some(PackageRuntimeState::Active), vec![has("notes", "FAKE-typed")]));
        assert_eq!(own_connector(&rt), None, "the form is closed");
        assert_no_plaintext_below(&desk.root, "FAKE-typed");
        let entry = desk.published_package(notes).unwrap()["entries"][0]["entry"].take();
        assert_eq!(entry["command"], json!([["npx"], ["-y"], ["@a/notes"]]));
        assert_eq!((&entry["environment"]["REGION"], &entry["environment"]["LIMIT"]), (&json!(["cn"]), &json!(["3"])));

        // A service, which is reached without a question from then on.
        open(&mut rt);
        assert_eq!(own_connector(&rt), empty(), "nothing is left of the one before");
        press(&mut rt, &list_item_key(OWN_CONNECTOR_KIND, 1));
        write(&mut rt, &[(Name, "docs"), (Address, "http://docs.example/mcp"), (Secrets, "X-Api-Key=FAKE-header")]);
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!((refused(&rt), own().len()), (Some((Address, Message::CustomizationOwnAddressHttps)), 1));
        wipe(&mut rt, Address);
        write(&mut rt, &[(Address, "https://docs.example/mcp")]);
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已添加『docs』")));
        assert_eq!(on(), [has("notes", "FAKE-typed"), has("docs", "FAKE-header")]);
        let reached = [&IN_CHINA[..], &["https://docs.example/mcp"]].concat();
        assert_eq!(*desk.launcher.serves.lock().unwrap(), reached, "and that is where the first one downloads from");

        // Under the name of one that is off it takes its place, and stays off. Its key was for the other program.
        host(&rt)
            .core
            .borrow_mut()
            .extensions_inline(|host, clock| host.set_enabled(notes, false, clock.now_utc()))
            .unwrap();
        open(&mut rt);
        press(&mut rt, &list_item_key(OWN_CONNECTOR_KIND, 0));
        write(&mut rt, &[(Name, "notes"), (Command, "npx -y @b/notes")]);
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!((error(&rt), notice(&rt)), (None, says(Message::CustomizationOwnOff)));
        assert_eq!((own().len(), state(&rt, notes)), (2, Some(PackageRuntimeState::Disabled)));
        drop(rt);

        let rt = desk.start();
        let held = host(&rt).core.borrow().extensions.lock().package_credentials().held();
        let held: Vec<_> = held.into_iter().map(|credential| credential.value.expose_secret().clone()).collect();
        assert_eq!((held, state(&rt, notes)), (vec![String::from("FAKE-header")], Some(PackageRuntimeState::Disabled)));

        // Both stand in the list, to be switched on and taken away there.
        let mut rt = rt;
        press(&mut rt, "app/customize-connectors");
        let listed = cards(&rt, "customization/installed/");
        let menu_of = |name: &str| format!("{}:menu", listed.iter().find(|(_, listed)| listed == name).unwrap().0);
        assert_eq!(listed.len(), 2, "{listed:?}");
        choose_in(&mut rt, &menu_of("notes"), Message::CustomizationTurnOn);
        assert_eq!((error(&rt), state(&rt, notes)), (None, Some(PackageRuntimeState::Active)));
        for (name, left) in [("docs", 1), ("notes", 0)] {
            choose_in(&mut rt, &menu_of(name), Message::CustomizationRemove);
            assert_eq!((error(&rt), own().len()), (None, left), "{name}");
        }
        assert_eq!((on(), cards(&rt, "customization/installed/")), (Vec::new(), Vec::new()));
    }

    /// What `config.jsonc` of `desk` has in it.
    fn configured(desk: &Desk) -> String {
        match desk.compose().capability_config.read_config().unwrap() {
            RawReadOutcome::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn configures(desk: &Desk, text: &str) {
        desk.compose().capability_config.commit_config(text.as_bytes()).unwrap();
    }

    /// The line of the card `key` with the mark beside its name; `None` while it is not on the page.
    fn card_says(rt: &Runtime<WindowShell>, key: &str) -> Option<(Option<String>, Option<String>)> {
        let page = page(rt);
        let line = page.component::<DirectoryRow>(key)?.description.as_ref().map(told);
        let mark = page.component::<StatusMark>(&format!("{key}:status"));
        Some((line, mark.and_then(|mark| mark.label.as_ref()).map(told)))
    }

    const CONFIGURATION: &str = r#"{
  // what I use at work
  "mcp": {
    "servers": {
      "docs": { "type": "remote", "url": "https://docs.example/mcp", "headers": { "Authorization": "FAKE-mine" } },
      "search": { "type": "local", "command": ["search-mcp"], "disabled": true }
    }
  },
  "agents": {
    "build": { "steps": 3 },
    "reviewer": { "description": "Reads a change before it goes out", "mode": "subagent", "system": "Read it twice." }
  } }
"#;

    /// The connectors and the agents the user wrote into the configuration themselves stand in the list with how they
    /// are. What is pressed there is written at their own place in it, so that it holds after the next start too.
    #[test]
    fn what_the_user_wrote_into_the_configuration_is_listed_switched_and_removed_on_the_page() {
        let desk = Desk::new("written");
        configures(&desk, CONFIGURATION);
        let mut rt = desk.start();
        let [docs, search] = ["docs", "search"].map(|name| written_key(&Written::Connector(name.to_owned())));
        let says_so = |line: Option<Message>, mark: Option<Message>| Some((line.and_then(says), mark.and_then(says)));
        let enabled = says_so(Some(Message::CustomizationStatusEnabled), None);
        let off = says_so(None, Some(Message::CustomizationWordOff));
        press(&mut rt, "app/customize-connectors");
        assert_eq!([&docs, &search].map(|key| card_says(&rt, key)), [enabled.clone(), off.clone()]);
        assert!(!format!("{:?}{:?}", props_of(&rt), page(&rt)).contains("FAKE-mine"));

        // How one works says the engine that has loaded it.
        for (works, expected) in [
            (Works::NeedsSignIn, says_so(None, Some(Message::CustomizationWordSignIn))),
            (Works::Yes, says_so(Some(Message::CustomizationWrittenReady), None)),
        ] {
            desk.launcher.lists.lock().unwrap().insert("docs", works);
            if desk.launcher.present().is_none() {
                desk.launcher.is_replaced();
            }
            host(&rt).core.borrow_mut().connectors_changed();
            settle(&mut rt);
            assert_eq!(card_says(&rt, &docs), expected, "{works:?}");
        }

        choose_in(&mut rt, &format!("{docs}:menu"), Message::CustomizationTurnOn);
        assert_eq!((error(&rt), card_says(&rt, &docs)), (None, off));
        let switched = CONFIGURATION.replace("\"FAKE-mine\" } }", "\"FAKE-mine\" }, \"disabled\": true }");
        assert_eq!(configured(&desk), switched, "nothing else in it changed");
        choose_in(&mut rt, &format!("{docs}:menu"), Message::CustomizationTurnOn);
        assert_eq!((error(&rt), configured(&desk).as_str()), (None, CONFIGURATION));
        assert_eq!(card_says(&rt, &docs), says_so(Some(Message::CustomizationWrittenReady), None));
        choose_in(&mut rt, &format!("{search}:menu"), Message::CustomizationTurnOn);
        drop(rt);
        desk.launcher.generation.store(0, Ordering::SeqCst);

        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!([&docs, &search].map(|key| card_says(&rt, key)), [enabled.clone(), enabled]);
        choose_in(&mut rt, &format!("{docs}:menu"), Message::CustomizationRemove);
        assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已移除『docs』")));
        assert_eq!((card_says(&rt, &docs), configured(&desk).contains("docs")), (None, false));
        assert!(configured(&desk).contains("// what I use at work"));

        // An agent has a page. What is said of one of the engine is a change of that, and is listed there.
        press(&mut rt, "app/customize-agents");
        let own = cards(&rt, "customization/written/");
        let reviewer = written_key(&Written::Agent(String::from("reviewer")));
        assert_eq!(own, [(reviewer.clone(), String::from("reviewer"))]);
        assert_eq!(card_says(&rt, &reviewer), Some((Some(String::from("Reads a change before it goes out")), None)));
        press(&mut rt, &open_key(&reviewer));
        assert_eq!(status(&rt), says(Message::CustomizationStatusEnabled));
        let part = props_of(&rt).part;
        assert_eq!(
            (part.instruction.as_str(), part.mode),
            ("Read it twice.", Some(Message::CustomizationModeSubagent))
        );
        press(&mut rt, "customization/detail-switch");
        assert_eq!((error(&rt), status(&rt)), (None, says(Message::CustomizationStatusDisabled)));
        assert!(configured(&desk).contains("\"Read it twice.\", \"disabled\": true }"), "{}", configured(&desk));
        choose(&mut rt, Message::CustomizationRemove);
        assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已移除『reviewer』")));
        assert_eq!((props_of(&rt).shown, cards(&rt, "customization/written/")), (Shown::List, Vec::new()));
        assert!(configured(&desk).contains("\"build\": { \"steps\": 3 }"), "{}", configured(&desk));
    }

    /// What is switched on while the engine is at work it loads once that ends. Until then it is not asked about it: it
    /// would say how that was before. What nobody changed works on meanwhile.
    #[test]
    fn an_engine_says_how_a_connector_the_user_wrote_is_once_it_has_loaded_it() {
        let desk = Desk::new("written-loaded");
        configures(&desk, CONFIGURATION);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        desk.runs_engine(&rt);
        let lists = |name, works| desk.launcher.lists.lock().unwrap().insert(name, works);
        lists("docs", Works::Yes);
        lists("search", Works::Failed(None));
        host(&rt).core.borrow_mut().connectors_changed();
        settle(&mut rt);
        let [docs, search] = ["docs", "search"].map(|name| written_key(&Written::Connector(name.to_owned())));
        let ready = Some((says(Message::CustomizationWrittenReady), None));
        assert_eq!(card_says(&rt, &docs), ready);

        desk.launcher.is_configured_anew.store(true, Ordering::SeqCst);
        choose_in(&mut rt, &format!("{search}:menu"), Message::CustomizationTurnOn);
        host(&rt).core.borrow_mut().connectors_changed();
        settle(&mut rt);
        assert_eq!(card_says(&rt, &search), Some((None, says(Message::CustomizationWordApplies))));
        assert_eq!(card_says(&rt, &docs), ready);
        lists("search", Works::Yes);
        desk.reports(&mut rt, (1, ReloadOutcome::Reloaded), |rt| card_says(rt, &search) == ready);
    }

    /// What the page says of a configuration that does not count: what is missing in the list for it, and why.
    fn unread(rt: &Runtime<WindowShell>) -> Option<(Option<String>, String)> {
        let page = page(rt);
        page.component::<InlineNotice>(UNREAD_KEY).map(|it| (it.title.as_ref().map(told), told(&it.words)))
    }

    /// A configuration the user broke by hand has the engine go on with what it was, and so does the page. A press then
    /// changes nothing and says why; once it is mended it counts again. A clear of the data leaves nothing of it.
    #[test]
    fn a_configuration_nobody_can_read_takes_nothing_from_the_list_and_a_press_says_why() {
        let desk = Desk::new("written-broken");
        configures(&desk, CONFIGURATION);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        let own = |rt: &Runtime<WindowShell>| -> Vec<String> {
            cards(rt, "customization/written/").into_iter().map(|(_, name)| name).collect()
        };
        let back = |rt: &mut Runtime<WindowShell>| {
            rt.window_focus(false);
            rt.window_focus(true);
            settle(rt);
        };
        let docs = format!("{}:menu", written_key(&Written::Connector(String::from("docs"))));
        assert_eq!(own(&rt), ["docs", "search"]);

        assert_eq!(unread(&rt), None);

        let broken = CONFIGURATION.replace("\"agents\": {", "\"agents\": ");
        configures(&desk, &broken);
        back(&mut rt);
        assert_eq!(own(&rt), ["docs", "search"], "the engines go on with them");
        assert_eq!(unread(&rt), Some((None, String::from("引擎无法加载此配置（格式有误）"))));
        for message in [Message::CustomizationTurnOn, Message::CustomizationRemove] {
            choose_in(&mut rt, &docs, message);
            assert_eq!(failure(&rt), Some(Message::SettingsCapabilityInvalid.key()), "{message:?}");
            assert_eq!((own(&rt).len(), configured(&desk)), (2, broken.clone()));
        }

        configures(&desk, &CONFIGURATION.replace("\"search\"", "\"find\""));
        back(&mut rt);
        assert_eq!((own(&rt), unread(&rt)), (vec![String::from("docs"), String::from("find")], None));
        host(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
        until(&mut rt, "the clear", |rt| matches!(host(rt).clear_phase(), ClearPhase::Completed { .. }));
        settle(&mut rt);
        press(&mut rt, "app/customize-connectors");
        assert_eq!(own(&rt), Vec::<String>::new());
    }

    /// Broken since before the start nobody knows what the user has in it. The page then says that and why, and not that
    /// there is nothing; once it is mended the user's own stand there.
    #[test]
    fn what_the_user_has_in_a_configuration_nobody_could_read_yet_is_not_told_as_nothing() {
        let desk = Desk::new("written-never-read");
        configures(&desk, "{ \"mcp\": ");
        let mut rt = desk.start();
        let listed = |rt: &mut Runtime<WindowShell>, channel: &str| -> (usize, bool) {
            press(rt, channel);
            let says_none = page(rt).component::<Text>("customization/empty").is_some();
            (cards(rt, "customization/written/").len(), says_none)
        };
        let missing = (says(Message::CustomizationOwnUnread), String::from("引擎无法加载此配置（格式有误）"));
        for channel in ["app/customize-connectors", "app/customize-agents"] {
            assert_eq!(listed(&mut rt, channel), (0, false), "{channel}");
            assert_eq!(unread(&rt), Some(missing.clone()), "{channel}");
        }

        for (text, expected) in [(CONFIGURATION, (2, false)), ("{}", (0, true))] {
            configures(&desk, text);
            rt.window_focus(false);
            rt.window_focus(true);
            settle(&mut rt);
            assert_eq!((listed(&mut rt, "app/customize-connectors"), unread(&rt)), (expected, None), "{text}");
        }
    }

    /// A press on the form is not lost with what the user goes on to type, and one that fails leaves all of it there.
    #[test]
    fn what_is_typed_of_a_connector_goes_only_with_the_press_that_added_it() {
        use OwnConnectorField::{Command, Name};
        let desk = Desk::new("own-connector-kept");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        choose_in(&mut rt, ADD_KEY, Message::CustomizationOwn);
        type_text(&mut rt, Name.key(), "notes");
        type_text(&mut rt, Command.key(), "npx notes");
        let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        press_only(&mut rt, OWN_CONNECTOR_ADD);
        let add = |rt: &Runtime<WindowShell>| page(rt).component::<Button>(OWN_CONNECTOR_ADD).cloned();
        assert!(!add(&rt).unwrap().is_usable(), "it is on its way");
        assert!(host(&rt).handle_ime(rt.state.window(), &Ime::Commit(String::from("-2")), Some(Name.key())));
        release.send(()).unwrap();
        settle(&mut rt);
        let typed = |name: &str| Some([name, "npx notes", "", "", ""].map(String::from));
        assert_eq!((notice(&rt).as_deref(), own_connector(&rt)), (Some("已添加『notes』"), typed("notes-2")));

        // The name is taken by one that was imported.
        let servers = json!({ "mcpServers": { "notes-2": { "command": "npx" } } });
        install_for(&rt, LedgerScope::Global, convert("/home/me/two.json", LocalFile::Servers(servers)).unwrap());
        settle(&mut rt);
        press(&mut rt, OWN_CONNECTOR_ADD);
        assert_eq!(failure(&rt), Some(Message::CustomizationNameConflict.key()));
        assert_eq!(own_connector(&rt), typed("notes-2"));
        assert!(add(&rt).unwrap().is_usable(), "it can be pressed again");
    }

    /// What the form for a connector of the user's own shows, in the order of its fields; `None` while it is closed.
    fn own_connector(rt: &Runtime<WindowShell>) -> Option<[String; 5]> {
        let props = props_of(rt);
        props.dialog.filter(|dialog| *dialog == PageDialog::OwnConnector)?;
        let form = props.own_connector;
        Some([form.name, form.command, form.address, form.settings, form.secrets])
    }

    /// The user entered a key for one server. A file that has another server under its name by now, at another address or
    /// started by another command, does not get it: the key is asked for again, and the one that was entered is gone.
    /// Whatever else changes in the file costs no key.
    #[test]
    fn a_key_that_was_entered_for_one_server_is_given_to_no_other_of_its_name() {
        let at = |address: &str, note: &str| json!({ "url": address, "headers": { "X-Api-Key": "FAKE-in-the-file" }, "note": note });
        let by = |package: &str, note: &str| json!({ "command": "npx", "args": ["-y", package], "env": { "NOTES_TOKEN": "FAKE-in-the-file" }, "note": note });
        let signs_in = |address: &str, note: &str| {
            let oauth =
                json!({ "clientId": "app", "clientSecret": "FAKE-in-the-file", "authorizationServerUrl": address });
            json!({ "url": "https://notes.example/mcp", "oauth": oauth, "note": note })
        };
        let (a, b) = ("https://a.example/mcp", "https://b.example/mcp");
        for (at_place, [first, noted, second]) in [
            [at(a, "one"), at(a, "two"), at(b, "two")],
            [by("@a/notes", "one"), by("@a/notes", "two"), by("@b/notes", "two")],
            [signs_in(a, "one"), signs_in(a, "two"), signs_in(b, "two")],
        ]
        .into_iter()
        .enumerate()
        {
            let desk = Desk::new(&format!("import-other-server-{at_place}"));
            let mut rt = desk.start();
            press(&mut rt, "app/customize-connectors");
            let import = |rt: &mut Runtime<WindowShell>, server: &Value| {
                let file = json!({ "mcpServers": { "notes": server } }).to_string();
                import_file(rt, &desk.root.join("other-tool/mcp.json"), file.as_bytes());
                press(rt, "customization/consent:allow");
                assert_eq!((error(rt), imported(&desk).len()), (None, 1), "{server}");
            };
            let held = |rt: &Runtime<WindowShell>| -> Vec<String> {
                let held = host(rt).core.borrow().extensions.lock().package_credentials().held();
                held.into_iter().map(|credential| credential.value.expose_secret().clone()).collect()
            };
            let asks = |rt: &mut Runtime<WindowShell>| {
                open_installed(rt);
                press(rt, "customization/detail-options");
                field(rt, option_input(0)).unwrap()
            };

            import(&mut rt, &first);
            assert_eq!(asks(&mut rt), "");
            type_text(&mut rt, option_input(0), "FAKE-typed");
            press(&mut rt, OPTIONS_SAVE);
            assert_eq!((error(&rt), held(&rt)), (None, vec![String::from("FAKE-typed")]));
            import(&mut rt, &noted);
            assert_eq!(held(&rt), ["FAKE-typed"], "it is the same server");
            import(&mut rt, &second);
            assert_eq!(held(&rt), Vec::<String>::new(), "{second}");
            assert_eq!(asks(&mut rt), "", "there is none for this one yet");
        }
    }

    /// The user chooses the file in the window of the system. What its fields are here is asked about at once, and nothing
    /// is there before they agree. A window that is closed without a file changes nothing.
    #[test]
    fn a_file_chosen_in_the_window_of_the_system_is_imported_once_the_user_read_what_it_becomes() {
        const AGENT: &str = "---\nname: reviewer\ndescription: Reads what changed\ntools: Read, Grep\nmodel: inherit\n\
            color: red\nhooks:\n  Stop: run\n---\n\nRead it.\n";
        let desk = Desk::new("import-chosen");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-agents");
        let path = desk.root.join("other-tool/agents/reviewer.md");
        write_durable(&path, AGENT.as_bytes(), Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        choose_in(&mut rt, ADD_KEY, Message::CustomizationImport);
        for chosen in [None, Some(vec![path])] {
            press(&mut rt, feature_customization::IMPORT_CHOOSE_KEY);
            settle(&mut rt);
            assert!(rt.file_dialog().is_some(), "the system asks for a file");
            assert_eq!(field(&rt, IMPORT_INPUT_KEY).as_deref(), Some(""));
            rt.resolve_file_dialog_files(chosen).unwrap();
            // The answer comes with the first of them.
            settle(&mut rt);
            settle(&mut rt);
        }
        let page_now = page(&rt);
        let asked = page_now.component::<ConsentDialog>(CONSENT_KEY).unwrap_or_else(|| panic!("{:?}", error(&rt)));
        let text = |label: &ChoiceLabel| match label {
            ChoiceLabel::Text(text) => text.clone(),
            other => panic!("{other:?}"),
        };
        let said: Vec<String> = asked.items.iter().map(|item| text(&item.label)).collect();
        assert_eq!(
            said,
            [
                "name → 名称：reviewer",
                "description → 用途说明",
                "model → 模型：跟随当前对话",
                "tools → 可用工具：Read, Grep",
                "未导入不支持的设置：color",
                "未导入不支持的能力：hooks",
            ]
        );
        assert_eq!((imported(&desk), field(&rt, IMPORT_INPUT_KEY)), (vec![], None), "nothing is there yet");
        press(&mut rt, "customization/consent:allow");
        let [key] = &imported(&desk)[..] else { panic!("one package") };
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
    }

    /// The recorded skill and agent of `testdata/local-imports.json`.
    #[test]
    fn a_skill_is_imported_with_its_folder_and_an_agent_as_the_one_file_it_is() {
        let desk = Desk::new("import-files");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-skills");
        let samples = json_file("codepuppy-desktop/crates/codepuppy-extensions/testdata/local-imports.json");
        let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
        let folder = desk.root.join("other-tool/skills/frontend-design");
        let skill = samples["samples"]["recorded skill"]["skill"].as_object().unwrap();
        for (path, content) in skill.iter().filter(|(path, _)| *path != "SKILL.md") {
            let path = folder.join(path);
            write_durable(&path, &bytes(content), Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        }
        let agent = &samples["samples"]["recorded agent"]["agent"];
        let agent_path = desk.root.join("other-tool/agents/code-reviewer.md");
        for (path, content) in [(folder.join("SKILL.md"), &skill["SKILL.md"]), (agent_path, agent)] {
            let before = imported(&desk);
            import_file(&mut rt, &path, &bytes(content));
            assert!(page(&rt).find("customization/consent").is_some(), "{}: {:?}", path.display(), error(&rt));
            press(&mut rt, "customization/consent:allow");
            assert_eq!(error(&rt), None);
            let new: Vec<PackageKey> = imported(&desk).into_iter().filter(|key| !before.contains(key)).collect();
            let [key] = &new[..] else { panic!("{new:?}") };
            assert_eq!(state(&rt, key), Some(PackageRuntimeState::Active));
            let package = desk.published_package(key).unwrap();
            let root = PathBuf::from(package["packageRoot"].as_str().unwrap());
            if path.ends_with("SKILL.md") {
                assert_eq!(package["entries"][0]["entry"]["kind"], "skill");
                for (path, content) in skill {
                    assert_eq!(read(&root.join(path)), bytes(content), "{path}");
                }
            } else {
                assert_eq!(package["entries"][0]["entry"]["kind"], "agent");
                assert_eq!(read(&root.join("agents/code-reviewer.md")), bytes(content));
            }
        }
    }

    /// The extension of an engine follows most of a change by itself. For the rest the engine loads its
    /// configuration again (`ledgerDelta` of the released client).
    #[test]
    fn a_skill_that_came_went_or_changed_counts_once_every_engine_that_runs_has_loaded_it() {
        let desk = Desk::new("load-again");
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        let asked = || desk.launcher.loads.lock().unwrap().clone();
        let is = |key: &PackageKey, wanted| {
            let key = key.clone();
            move |rt: &Runtime<WindowShell>| state(rt, &key) == Some(wanted)
        };
        let path = desk.root.join("other-tool/skills/notes/SKILL.md");
        let imports = |rt: &mut Runtime<WindowShell>, says: &str| {
            press(rt, "app/customize-skills");
            import_file(rt, &path, format!("---\nname: notes\ndescription: Takes notes\n---\n\n{says}\n").as_bytes());
            press(rt, "customization/consent:allow");
            assert_eq!(error(rt), None);
        };
        // It reads what a package says of its agents by itself.
        press(&mut rt, "app/customize-agents");
        import_file(
            &mut rt,
            &desk.root.join("other-tool/agents/reader.md"),
            b"---\ndescription: Reads\n---\n\nRead.\n",
        );
        press(&mut rt, "customization/consent:allow");
        let [agent] = &imported(&desk)[..] else { panic!("one package") };
        assert_eq!((state(&rt, agent), asked()), (Some(PackageRuntimeState::Active), vec![]));

        imports(&mut rt, "Write it down.");
        let mut both = imported(&desk);
        both.retain(|key| key != agent);
        let [key] = &both[..] else { panic!("one more package") };
        let (loads, is_active) = (PackageRuntimeState::PendingReload, is(key, PackageRuntimeState::Works));
        assert_eq!((state(&rt, key), asked()), (Some(loads), vec![json!({})]), "a new one");
        desk.reports(&mut rt, (1, ReloadOutcome::Reloaded), &is_active);
        imports(&mut rt, "Write it down twice.");
        assert_eq!((state(&rt, key), asked().len()), (Some(loads), 2));
        let edit = BuiltinEdit::Hide { agent: String::from("plan"), is_hidden: true };
        host(&rt).core.borrow_mut().extensions_inline(|host, clock| host.edit_builtin(&edit, clock.now_utc())).unwrap();
        assert_eq!(asked()[2..], [json!({ "agents": { "plan": { "hidden": true } } })]);
        desk.reports(&mut rt, (2, ReloadOutcome::Reloaded), &is_active);
        let switch = |rt: &Runtime<WindowShell>, is_on| {
            let host = host(rt);
            let mut core = host.core.borrow_mut();
            core.extensions_inline(|host, clock| host.set_enabled(key, is_on, clock.now_utc())).unwrap();
        };
        switch(&rt, false);
        assert_eq!((state(&rt, key), asked().len()), (Some(PackageRuntimeState::Disabled), 4));
        switch(&rt, true);
        assert_eq!((state(&rt, key), asked().len()), (Some(loads), 5), "and on");

        // Without an engine there is nothing to wait for: the next one reads what is there.
        desk.launcher.engine.lock().unwrap().take().unwrap().ends();
        imports(&mut rt, "Never mind.");
        assert_eq!((state(&rt, key), asked().len()), (Some(PackageRuntimeState::Active), 5));
        drop(rt);
        let rt = desk.start();
        let builtin = host(&rt).core.borrow().extensions.view.builtin.engine_config();
        assert_eq!(Value::Object(builtin), json!({ "agents": { "plan": { "hidden": true } } }), "it is kept");
    }

    /// An engine that could not load what changed goes on with what it had. That is said on every page there is
    /// something of it, until an engine has it.
    #[test]
    fn what_an_engine_could_not_load_is_said_until_one_has_it() {
        let desk = Desk::new("not-loaded");
        let mut rt = desk.start();
        let path = desk.root.join("other-tool/skills/notes/SKILL.md");
        let imports = |rt: &mut Runtime<WindowShell>, says: &str| {
            press(rt, "app/customize-skills");
            import_file(rt, &path, format!("---\nname: notes\ndescription: Takes notes\n---\n\n{says}\n").as_bytes());
            press(rt, "customization/consent:allow");
            assert_eq!(error(rt), None);
        };
        imports(&mut rt, "Write it down.");
        desk.runs_engine(&rt);
        let [key] = &imported(&desk)[..] else { panic!("one package") };
        let beside = format!("customization/installed/all/{}:status", key.id.as_str());
        let word = |rt: &Runtime<WindowShell>| page(rt).component::<StatusMark>(&beside)?.label.as_ref().map(told);
        let notice = |rt: &Runtime<WindowShell>| page(rt).find("customization/not-loaded").is_some();

        imports(&mut rt, "Write it down twice.");
        press(&mut rt, "app/customize-packages");
        assert_eq!((word(&rt), notice(&rt)), (says(Message::CustomizationWordApplies), false));
        desk.reports(&mut rt, (1, ReloadOutcome::Failed), notice);
        assert_eq!(word(&rt), says(Message::CustomizationWordNotLoaded));
        press(&mut rt, "app/customize-agents");
        assert!(notice(&rt), "what counts for the engine is not only of one page");

        // Its next try, or that of the engine in its place.
        desk.reports(&mut rt, (1, ReloadOutcome::Reloaded), |rt| !notice(rt));
        press(&mut rt, "app/customize-packages");
        assert_eq!(word(&rt), None);

        // The same of what is no package.
        let edit = BuiltinEdit::Hide { agent: String::from("plan"), is_hidden: true };
        host(&rt).core.borrow_mut().extensions_inline(|host, clock| host.edit_builtin(&edit, clock.now_utc())).unwrap();
        desk.reports(&mut rt, (2, ReloadOutcome::Failed), notice);
        desk.launcher.engine.lock().unwrap().as_ref().unwrap().ends();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while notice(&rt) {
            assert!(std::time::Instant::now() < deadline, "the one that starts next has it");
            settle(&mut rt);
        }
    }

    /// An engine takes the code of a package as it starts. Whatever changes which code that is has another take the
    /// place of the one that runs, and nothing else does (`hostCodeDefinitions` of the released client).
    #[test]
    fn other_code_of_a_package_counts_once_an_engine_was_started_with_it() {
        let desk = Desk::new("code-again");
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        press(&mut rt, "app/customize-packages");
        let id = superpowers().definition["id"].as_str().unwrap().to_owned();
        let key = PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global };
        host(&rt).import_plugin(rt.state.window(), superpowers(), InstallScope::Global).unwrap();
        settle(&mut rt);
        press(&mut rt, "customization/consent:allow");
        let asked = || (desk.launcher.loads.lock().unwrap().len(), desk.launcher.code_changes.load(Ordering::SeqCst));
        assert_eq!((state(&rt, &key), asked()), (Some(PackageRuntimeState::PendingReload), (1, 1)));

        // Its skill the engine takes up as it runs.
        let part = |entry: &str| (key.clone(), entry.to_owned());
        let switch = |rt: &Runtime<WindowShell>, (key, entry): (PackageKey, String), is_on| {
            let host = host(rt);
            let mut core = host.core.borrow_mut();
            core.extensions_inline(|host, clock| host.set_component_enabled(&key, entry, is_on, clock.now_utc()))
                .unwrap();
        };
        desk.reports(&mut rt, (1, ReloadOutcome::Reloaded), |_| true);
        settle(&mut rt);
        assert_eq!(
            state(&rt, &key),
            Some(PackageRuntimeState::PendingReload),
            "the engine is still the one without it"
        );
        desk.launcher.engine.lock().unwrap().take().unwrap().ends();
        desk.runs_engine(&rt);
        let is_active = |rt: &Runtime<WindowShell>| state(rt, &key) == Some(PackageRuntimeState::Active);
        desk.reports(&mut rt, (0, ReloadOutcome::Waiting), is_active);
        switch(&rt, part("skill:skills/using-superpowers/SKILL.md"), false);
        assert_eq!((state(&rt, &key), asked()), (Some(PackageRuntimeState::PendingReload), (2, 1)));

        let code = plugin_entry(&desk, &key)["entry"]["id"].as_str().unwrap().to_owned();
        for (is_on, asked_by_then) in [(false, (3, 2)), (true, (4, 3))] {
            switch(&rt, part(&code), is_on);
            assert_eq!((state(&rt, &key), asked()), (Some(PackageRuntimeState::PendingReload), asked_by_then));
        }
        host(&rt).core.borrow_mut().extensions_inline(|host, clock| host.uninstall(&key, clock.now_utc())).unwrap();
        assert_eq!((state(&rt, &key), asked()), (None, (5, 4)), "it ran in the engine until now");
    }

    /// A press never waits for the ledger. While its lane is busy the window goes on drawing what is on record,
    /// and a second press does not overtake the first.
    #[test]
    fn a_press_waits_its_turn_off_the_frame_and_the_page_keeps_what_is_on_record_until_then() {
        let desk = Desk::new("off-the-frame");
        let offer = Offer::connector(false);
        let key = offer.key();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let (menu, published) = ("customization/detail:menu", desk.published());
        let on_record = |rt: &Runtime<WindowShell>| (state(rt, &key), status(rt));
        let before = on_record(&rt);
        assert_eq!(
            before,
            (Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn)), says(Message::CustomizationWordSignIn))
        );
        let press_entry = |rt: &mut Runtime<WindowShell>, at| {
            press_only(rt, menu);
            press_only(rt, &menu_item_key(menu, at));
        };
        let entry = |rt: &Runtime<WindowShell>, message: Message| {
            let page = page(rt);
            let entries = &page.component::<Menu>(menu).unwrap().entries;
            let is_it = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.label == message.into());
            entries.iter().position(is_it).unwrap()
        };
        let [switch, remove] =
            [Message::CustomizationTurnOn, Message::CustomizationRemove].map(|message| entry(&rt, message));

        let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        press_entry(&mut rt, switch);
        assert_eq!(host(&rt).pending_background_jobs(), 2, "the press only queued the change");
        assert_eq!(on_record(&rt), before);
        let release_next = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        press_entry(&mut rt, remove);
        assert_eq!(on_record(&rt), before);
        assert_eq!(desk.published(), published, "nothing was written yet");

        release.send(()).unwrap();
        until(&mut rt, "switched off", |rt| state(rt, &key) == Some(PackageRuntimeState::Disabled));
        assert_eq!((error(&rt), status(&rt)), (None, says(Message::CustomizationWordOff)));
        let entries = desk.published_package(&key).unwrap()["entries"].take();
        assert!(entries.as_array().unwrap().iter().all(|entry| entry["enabled"] == json!(false)), "{entries}");

        release_next.send(()).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, &key), status(&rt)), (None, None, None), "and then removed");
        assert_eq!(desk.published_package(&key), None);
    }

    /// What the user changes about the abilities of the engine is on record, on the page and with the engine.
    #[test]
    fn the_abilities_of_the_engine_are_changed_on_the_page_and_stay_so() {
        let desk = Desk::new("builtin");
        let mut rt = desk.start();
        desk.runs_engine(&rt);
        let review = "customization/builtin/command:review:menu";
        let text = |rt: &Runtime<WindowShell>| page(rt).component::<TextArea>(BUILTIN_TEXT_KEY).unwrap().value.clone();
        let says = |rt: &Runtime<WindowShell>, name: &str| {
            page(rt).component::<DirectoryRow>(&format!("customization/builtin/{name}")).unwrap().description.clone()
        };
        press(&mut rt, "app/customize-skills");
        choose_in(&mut rt, review, Message::CustomizationRewrite);
        type_text(&mut rt, BUILTIN_TEXT_KEY, "只看安全问题\n不改文件");
        let enter = KeyEvent { key: Key::Enter, mods: Mods::NONE };
        assert!(host(&rt).handle_key(rt.state.window(), &enter, Some(BUILTIN_TEXT_KEY)));
        settle(&mut rt);
        type_text(&mut rt, BUILTIN_TEXT_KEY, "完");
        assert_eq!(text(&rt), "只看安全问题\n不改文件\n完");

        // Another list in between does not lose it; to leave the dialog does.
        press(&mut rt, "customization/builtin-cancel");
        choose_in(&mut rt, review, Message::CustomizationRewrite);
        assert_eq!(text(&rt), "");
        type_text(&mut rt, BUILTIN_TEXT_KEY, "只看安全问题");
        press(&mut rt, BUILTIN_SAVE_KEY);
        assert_eq!((error(&rt), page(&rt).find("customization/builtin").is_none()), (None, true));
        assert_eq!(says(&rt, "command:review"), Some(String::from("已自定义").into()));

        press(&mut rt, "app/customize-agents");
        choose_in(&mut rt, "customization/builtin/agent:plan:menu", Message::CustomizationHide);
        choose_in(&mut rt, "customization/builtin/agent:build:menu", Message::CustomizationBan);
        assert_eq!(desk.launcher.loads.lock().unwrap().len(), 2, "nothing is switched off before the answer");
        press(&mut rt, "customization/builtin-disable-default:confirm");
        let changed = json!({
            "agents": { "build": { "disabled": true }, "plan": { "hidden": true } },
            "commands": { "review": { "template": "只看安全问题" } },
        });
        assert_eq!(desk.launcher.loads.lock().unwrap().last(), Some(&changed));

        // After a start it is as it was, and all of it goes at once.
        drop(rt);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-skills");
        choose_in(&mut rt, review, Message::CustomizationRewriteAgain);
        assert_eq!(text(&rt), "只看安全问题");
        press(&mut rt, "customization/builtin-cancel");
        press(&mut rt, "app/customize-agents");
        choose_in(&mut rt, "customization/builtin/agent:plan:menu", Message::CustomizationDefaults);
        press(&mut rt, "customization/builtin-defaults:confirm");
        assert_eq!(says(&rt, "agent:plan"), Some(Message::CustomizationAgentPlan.into()));
        assert_eq!(desk.launcher.loads.lock().unwrap().last(), Some(&json!({})));
    }

    /// What is saved is what the dialog said as it was pressed. What is typed since stays in it, and so does a
    /// dialog that was opened since, whatever it is for.
    #[test]
    fn a_late_answer_closes_only_the_dialog_it_is_for() {
        let desk = Desk::new("late-answer");
        let mut offer = Offer::connector(false);
        let folder =
            json!({ "type": "string", "title": "Folder", "description": "", "required": false, "sensitive": false });
        offer.definition["options"] = json!({ "a_folder": folder });
        let item = ItemRef { id: offer.key().id, scope: offer.key().scope };
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        let window = rt.state.window();
        let act = |rt: &Runtime<WindowShell>, action| host(rt).customization_action(window, action).unwrap();
        // While the change waits, what the user does meanwhile, and then its answer.
        let answered_after = |rt: &mut Runtime<WindowShell>, change, meanwhile: &dyn Fn(&Runtime<WindowShell>)| {
            let release = host(rt).core.borrow_mut().hold_lane(LaneName::Host);
            act(rt, change);
            meanwhile(rt);
            release.send(()).unwrap();
            settle(rt);
            assert_eq!(error(rt), None);
        };
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        act(&rt, CustomizationAction::Install(item.clone()));
        settle(&mut rt);

        let review = "customization/builtin/command:review:menu";
        let text = |rt: &Runtime<WindowShell>| Some(page(rt).component::<TextArea>(BUILTIN_TEXT_KEY)?.value.clone());
        let saves = |rt: &Runtime<WindowShell>| {
            let host = host(rt);
            let core = host.core.borrow();
            let props = core.customization_props(window, core.windows.get(&window).unwrap());
            feature_customization::intent_action(&props, UiIntent::Command("customization.builtin.save")).unwrap()
        };
        press(&mut rt, "app/customize-skills");
        choose_in(&mut rt, review, Message::CustomizationRewrite);
        type_text(&mut rt, BUILTIN_TEXT_KEY, "先看接口");
        let change = saves(&rt);
        answered_after(&mut rt, change, &|rt| {
            assert!(host(rt).handle_ime(window, &Ime::Commit(String::from("再看测试")), Some(BUILTIN_TEXT_KEY)));
        });
        assert_eq!(text(&rt).as_deref(), Some("先看接口再看测试"), "it was not saved yet");
        press(&mut rt, "customization/builtin-cancel");
        choose_in(&mut rt, review, Message::CustomizationRewriteAgain);
        assert_eq!(text(&rt).as_deref(), Some("先看接口"));

        type_text(&mut rt, BUILTIN_TEXT_KEY, "和测试");
        let change = saves(&rt);
        answered_after(&mut rt, change, &|rt| {
            act(rt, CustomizationAction::CloseDialog);
            act(rt, CustomizationAction::Open(PageDialog::Defaults));
        });
        assert!(page(&rt).find("customization/builtin-defaults").is_some(), "nobody answered it");
        act(&rt, CustomizationAction::CloseDialog);

        act(&rt, CustomizationAction::OpenOptions(item.clone()));
        settle(&mut rt);
        type_text(&mut rt, option_input(0), "/tmp");
        answered_after(&mut rt, CustomizationAction::SaveOptions(item), &|rt| {
            act(rt, CustomizationAction::CloseDialog);
            act(rt, CustomizationAction::Open(PageDialog::Import));
        });
        assert!(page(&rt).find(IMPORT_INPUT_KEY).is_some(), "the path was not typed yet");
    }

    #[test]
    fn a_file_that_cannot_be_imported_is_named_so_and_its_path_can_be_corrected() {
        let desk = Desk::new("import-refused");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        let missing = desk.root.join("other-tool/no-such.json");
        choose_in(&mut rt, ADD_KEY, Message::CustomizationImport);
        type_text(&mut rt, IMPORT_INPUT_KEY, missing.to_str().unwrap());
        press(&mut rt, IMPORT_KEY);
        let gone = Some(Message::WorkspaceFileGone.key());
        assert_eq!((failure(&rt), field(&rt, IMPORT_INPUT_KEY).as_deref()), (gone, missing.to_str()));
        assert!(page(&rt).find("customization/consent").is_none());

        // The same field, a file that is there, and no server in it.
        write_durable(&missing, b"{ \"theme\": \"dark\" }", Confidentiality::Ordinary, &PlatformWriteHardening)
            .unwrap();
        press(&mut rt, IMPORT_KEY);
        let failed = Some(Message::CustomizationImportFailed.key());
        assert_eq!((failure(&rt), page(&rt).find("customization/consent").is_none()), (failed, true));
        write_durable(
            &missing,
            br#"{ "notes": { "command": "./notes" } }"#,
            Confidentiality::Ordinary,
            &PlatformWriteHardening,
        )
        .unwrap();
        press(&mut rt, IMPORT_KEY);
        assert_eq!((error(&rt), page(&rt).find("customization/consent").is_some()), (None, true));
    }

    /// The page is left by a key command, by the press on a notice or for another field while letters are composed
    /// in a field of a dialog: they stay in the field they were written in, and never go into that of another
    /// dialog that has the same key.
    #[test]
    fn unfinished_letters_stay_with_the_dialog_they_were_written_in() {
        let desk = Desk::new("options-composed");
        let mut offer = Offer::connector(false);
        let option = |title: &str, secret: bool| json!({ "type": "string", "title": title, "description": title, "required": false, "sensitive": secret });
        offer.definition["options"] = json!({ "a_folder": option("Folder", false), "b_key": option("Key", true) });
        let mut second = offer.clone();
        (second.definition["id"], second.definition["name"]) = (json!("package:second"), json!("second"));
        let [own, other] = [&offer, &second].map(|offer| ItemRef { id: offer.key().id, scope: offer.key().scope });
        desk.web.publish(1, &[offer, second]);
        let mut rt = desk.start();
        let window = rt.state.window();
        let act = |rt: &mut Runtime<WindowShell>, action: CustomizationAction| {
            host(rt).customization_action(window, action).unwrap();
            settle(rt);
        };
        press(&mut rt, "app/customize-packages");
        refresh(&mut rt);
        act(&mut rt, CustomizationAction::Install(own.clone()));
        act(&mut rt, CustomizationAction::Install(other.clone()));
        act(&mut rt, CustomizationAction::OpenOptions(own.clone()));
        assert_eq!(error(&rt), None);
        let compose = |rt: &mut Runtime<WindowShell>, at: &str| {
            press_only(rt, at);
            rt.ime(Ime::Preedit(String::from("zi ti"), None, Vec::new()));
            rt.frame(0.0);
        };

        compose(&mut rt, option_input(0));
        host(&rt).set_surface(window, Surface::Settings);
        assert!(system_ended(&mut rt), "the system goes on with it");
        host(&rt).set_surface(window, Surface::Customization);
        settle(&mut rt);
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("zi ti"), "left by a key command");

        compose(&mut rt, option_input(0));
        rt.update(|_, tx| tx.focus(option_input(1), true));
        assert!(system_ended(&mut rt));
        compose(&mut rt, option_input(1));
        host(&rt).set_surface(window, Surface::Settings);
        assert!(system_ended(&mut rt));
        host(&rt).set_surface(window, Surface::Customization);
        settle(&mut rt);
        let both = |rt: &Runtime<WindowShell>| [0, 1].map(|at| field(rt, option_input(at)).unwrap());
        assert_eq!(both(&rt), ["zi tizi ti", ""], "a secret one keeps no dots");

        compose(&mut rt, option_input(0));
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(other.clone())).unwrap();
        system_ended(&mut rt);
        settle(&mut rt);
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some(""), "the other package was never typed for");
        // Nor by a key that comes before its dialog is drawn.
        act(&mut rt, CustomizationAction::OpenOptions(own.clone()));
        press_only(&mut rt, option_input(0));
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(other)).unwrap();
        rt.key(KeyEvent { key: Key::Text(String::from("x")), mods: Mods::NONE });
        settle(&mut rt);
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some(""), "it was typed for the first one");
        act(&mut rt, CustomizationAction::OpenOptions(own));
        compose(&mut rt, option_input(0));
        press(&mut rt, "customization/options-cancel");
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some(""), "what was given up is not there again");
        press(&mut rt, "customization/options-cancel");

        // The words for one ability of the engine are not those for the next.
        press(&mut rt, "app/customize-agents");
        act(&mut rt, CustomizationAction::Open(PageDialog::Rewrite(0)));
        compose(&mut rt, BUILTIN_TEXT_KEY);
        host(&rt).customization_action(window, CustomizationAction::Open(PageDialog::Rewrite(1))).unwrap();
        system_ended(&mut rt);
        settle(&mut rt);
        let words = page(&rt).component::<TextArea>(BUILTIN_TEXT_KEY).unwrap().value.clone();
        assert_eq!(words, "");
    }

    /// `PluginOption` of the kernel: a number is one, and what does not fit saves none of the form.
    #[test]
    fn options_are_saved_together_or_not_at_all_and_what_was_typed_belongs_to_its_package() {
        let desk = Desk::new("options");
        let mut offer = Offer::connector(false);
        let option = |of: &str, title: &str| json!({ "type": of, "title": title, "description": title, "required": false, "sensitive": false });
        let mut rows = option("number", "Rows");
        rows["default"] = json!(20);
        offer.definition["options"] =
            json!({ "a_folder": option("string", "Folder"), "b_rows": rows, "c_quiet": option("boolean", "Quiet") });
        let key = offer.key();
        desk.web.publish(1, std::slice::from_ref(&offer));
        let mut rt = desk.start();
        install_connector(&mut rt);
        let options = |desk: &Desk| desk.published_package(&key).unwrap()["options"].clone();
        press(&mut rt, "customization/detail-options");
        assert_eq!(
            (field(&rt, option_input(0)), field(&rt, option_input(1))),
            (Some(String::new()), Some("20".into()))
        );

        type_text(&mut rt, option_input(0), "/tmp/a");
        type_text(&mut rt, option_input(1), "x");
        press(&mut rt, OPTIONS_SAVE);
        let refused = Some(Message::SettingsErrorInvalidInput.key());
        assert_eq!((failure(&rt), options(&desk)), (refused, json!({})));
        assert_eq!(field(&rt, option_input(1)).as_deref(), Some("20x"), "it can be corrected");

        // Another entry of the page has fields of its own.
        import_file(&mut rt, &desk.root.join("other-tool/mcp.json"), br#"{ "notes": { "command": "./notes" } }"#);
        press(&mut rt, "customization/consent:allow");
        let own = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let [other] = &imported(&desk)[..] else { panic!("one package") };
        let other = ItemRef { id: other.id.clone(), scope: other.scope.clone() };
        let window = rt.state.window();
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(other)).unwrap();
        settle(&mut rt);
        assert_eq!(field(&rt, option_input(0)), None, "it has nothing to set");
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(own)).unwrap();
        settle(&mut rt);
        assert_eq!(
            (field(&rt, option_input(0)), field(&rt, option_input(1))),
            (Some(String::new()), Some("20".into()))
        );

        type_text(&mut rt, option_input(0), "/tmp/b");
        type_text(&mut rt, option_input(1), "0");
        press(&mut rt, option_switch(2));
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!(
            (error(&rt), options(&desk)),
            (None, json!({ "a_folder": "/tmp/b", "b_rows": 200, "c_quiet": true }))
        );
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(1)).as_deref(), Some("200"));
        // Left as it is, a field is not saved again; changed, only it is.
        type_text(&mut rt, option_input(1), "1");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!(
            (error(&rt), options(&desk)),
            (None, json!({ "a_folder": "/tmp/b", "b_rows": 2001, "c_quiet": true }))
        );
    }

    /// I-44 Acceptance #3 & #4: when sealing fails or the key store is away, nothing unsealed is
    /// written, the earlier valid key stays usable, the page tells the user with the existing
    /// keychain-unavailable notice and what they typed stays in the form. Losing the account's
    /// master key never takes the user's plugin keys along.
    #[test]
    fn a_package_secret_that_cannot_be_sealed_keeps_the_earlier_value_and_the_typed_form() {
        const CONFIG: &str = r#"{
          "mcpServers": {
            "github": {
              "command": "npx",
              "args": ["-y", "@example/github-mcp"],
              "env": { "GITHUB_TOKEN": "FAKE-placeholder" }
            }
          }
        }"#;
        let desk = Desk::new("custody-seal-fail");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        import_file(&mut rt, &desk.root.join("other-tool/mcp.json"), CONFIG.as_bytes());
        press(&mut rt, "customization/consent:allow");
        let [key] = &imported(&desk)[..] else { panic!("one package") };

        // Save first valid key sealed.
        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        type_text(&mut rt, option_input(0), "FAKE-first-key");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        let on = || desk.launcher.on.lock().unwrap().clone();
        assert_eq!(on(), [(String::from("github"), vec![String::from("FAKE-first-key")])]);
        let secret_path = |desk: &Desk| -> PathBuf {
            let pkg = desk.published_package(key).unwrap();
            let [reference] = &pkg["secretRefs"].as_object().unwrap().values().collect::<Vec<_>>()[..] else {
                panic!("{pkg}")
            };
            PathBuf::from(reference.as_str().unwrap().strip_prefix("{file:").and_then(|p| p.strip_suffix('}')).unwrap())
        };
        let first_file = secret_path(&desk);
        assert_no_plaintext_below(&desk.root, "FAKE-first-key");

        // Key store goes away: saving a new key fails with AppKeychainUnavailable, keeps what was
        // typed in the form, writes nothing unsealed, and leaves the earlier valid key usable.
        desk.keys.set_locked(true);
        press(&mut rt, "customization/detail-options");
        type_text(&mut rt, option_input(0), "FAKE-second-key");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!(failure(&rt), Some(Message::AppKeychainUnavailable.key()));
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("•••••••••••••••"), "what was typed stays in the form");
        assert_no_plaintext_below(&desk.root, "FAKE-first-key");
        assert_no_plaintext_below(&desk.root, "FAKE-second-key");
        assert_eq!(secret_path(&desk), first_file, "earlier secret reference is unchanged");
        assert_eq!(on(), [(String::from("github"), vec![String::from("FAKE-first-key")])]);

        // Key store returns: saving the same form now succeeds, replaces the key, and removes the old file.
        desk.keys.set_locked(false);
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        assert_eq!(on(), [(String::from("github"), vec![String::from("FAKE-second-key")])]);
        let second_file = secret_path(&desk);
        assert_ne!(second_file, first_file);
        assert!(!first_file.exists(), "old secret file is gone after rotation");
        assert_no_plaintext_below(&desk.root, "FAKE-second-key");

        // Losing the account's master key does not touch the package's sealed key after restart.
        let account_label = KeyStoreLabel::new("com.tide.codepuppy.test", "dev").unwrap();
        desk.account_sealer().seal(b"account-data").unwrap();
        desk.keys.inner.remove(&account_label);
        drop(rt);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::Active));
        let after_restart: Vec<String> = host(&rt)
            .core
            .borrow()
            .extensions
            .lock()
            .package_credentials()
            .held()
            .into_iter()
            .map(|c| c.value.expose_secret().clone())
            .collect();
        assert_eq!(after_restart, vec![String::from("FAKE-second-key")]);
    }

    /// I-44 Acceptance #7: an unsealed file on disk counts as not readable — it is never handed to
    /// the engine, and the page identifies which key is missing just as for a missing key today.
    #[test]
    fn an_unsealed_package_secret_file_is_not_handed_out_and_the_page_shows_which_key_is_missing() {
        const CONFIG: &str = r#"{
          "mcpServers": {
            "dual": {
              "command": "npx",
              "args": ["-y", "@example/dual-mcp"],
              "env": {
                "ALPHA_TOKEN": "FAKE-a-placeholder",
                "BETA_TOKEN": "FAKE-b-placeholder"
              }
            }
          }
        }"#;
        let desk = Desk::new("custody-unsealed-missing");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        import_file(&mut rt, &desk.root.join("other-tool/mcp.json"), CONFIG.as_bytes());
        press(&mut rt, "customization/consent:allow");
        let [key] = &imported(&desk)[..] else { panic!("one package") };

        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        type_text(&mut rt, option_input(0), "FAKE-alpha-val");
        type_text(&mut rt, option_input(1), "FAKE-beta-val");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        let held = || {
            host(&rt)
                .core
                .borrow()
                .extensions
                .lock()
                .package_credentials()
                .held()
                .into_iter()
                .map(|c| c.value.expose_secret().clone())
                .collect::<Vec<_>>()
        };
        let mut initial = held();
        initial.sort();
        assert_eq!(initial, ["FAKE-alpha-val", "FAKE-beta-val"]);

        // Identify the file backing the second option (`option_input(1)`) and overwrite it with unsealed plaintext.
        let pkg = desk.published_package(key).unwrap();
        let secret_order: Vec<String> =
            pkg["secrets"].as_array().unwrap().iter().map(|need| need["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(secret_order.len(), 2);
        let second_ref = pkg["secretRefs"][&secret_order[1]].as_str().unwrap();
        let second_path = PathBuf::from(second_ref.strip_prefix("{file:").and_then(|p| p.strip_suffix('}')).unwrap());
        write_durable(&second_path, b"FAKE-beta-val", Confidentiality::OwnerOnly, &PlatformWriteHardening).unwrap();
        drop(rt);

        // After restart, the unsealed file counts as unreadable: the engine never gets it, the
        // connector reports NeedsKey, and the options form shows key 0 set (••••••) and key 1 missing ("").
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::NeedsAuth(ConnectorWait::Key)));
        let delivered: Vec<String> = host(&rt)
            .core
            .borrow()
            .extensions
            .lock()
            .package_credentials()
            .held()
            .into_iter()
            .map(|c| c.value.expose_secret().clone())
            .collect();
        assert!(!delivered.iter().any(|v| v == "FAKE-beta-val"), "unsealed file must never reach the engine");
        open_installed(&mut rt);
        press(&mut rt, "customization/detail-options");
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••"), "the sealed key is still recognized");
        assert_eq!(field(&rt, option_input(1)).as_deref(), Some(""), "the unsealed key is shown as missing");
    }

    /// Repair #1: when the key service goes away, already-opened package keys stay in use for the
    /// same reference across reloads; an entry that cannot be opened yet waits while others go on,
    /// the page shows the existing keychain-unavailable notice, and the next look opens it once the
    /// service returns without any extra user step.
    #[test]
    fn a_key_service_outage_keeps_opened_package_keys_and_retries_on_the_next_look() {
        const CONFIG_A: &str = r#"{
          "mcpServers": {
            "alpha": {
              "command": "npx",
              "args": ["-y", "@example/alpha-mcp"],
              "env": { "ALPHA_TOKEN": "FAKE-a-placeholder" }
            }
          }
        }"#;
        const CONFIG_B: &str = r#"{
          "mcpServers": {
            "beta": {
              "command": "npx",
              "args": ["-y", "@example/beta-mcp"],
              "env": { "BETA_TOKEN": "FAKE-b-placeholder" }
            }
          }
        }"#;
        let desk = Desk::new("custody-key-outage");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");

        // Install and save sealed keys for alpha and beta.
        import_file(&mut rt, &desk.root.join("other-tool/alpha.json"), CONFIG_A.as_bytes());
        press(&mut rt, "customization/consent:allow");
        let key_a = imported(&desk).into_iter().next().unwrap();
        let item_a = ItemRef { id: key_a.id.clone(), scope: key_a.scope.clone() };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::OpenOptions(item_a.clone())).unwrap();
        settle(&mut rt);
        type_text(&mut rt, option_input(0), "FAKE-alpha-live");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, &key_a)), (None, Some(PackageRuntimeState::Active)));

        import_file(&mut rt, &desk.root.join("other-tool/beta.json"), CONFIG_B.as_bytes());
        press(&mut rt, "customization/consent:allow");
        let key_b = imported(&desk).into_iter().find(|k| *k != key_a).unwrap();
        let item_b = ItemRef { id: key_b.id.clone(), scope: key_b.scope.clone() };
        host(&rt).customization_action(rt.state.window(), CustomizationAction::OpenOptions(item_b.clone())).unwrap();
        settle(&mut rt);
        type_text(&mut rt, option_input(0), "FAKE-beta-live");
        press(&mut rt, OPTIONS_SAVE);
        assert_eq!((error(&rt), state(&rt, &key_b)), (None, Some(PackageRuntimeState::Active)));

        // Switch beta off and restart so only alpha is opened at startup; beta stays unopened while off.
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: item_b.clone(), enabled: false },
            )
            .unwrap();
        settle(&mut rt);
        drop(rt);
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(state(&rt, &key_a), Some(PackageRuntimeState::Active));
        let held = |rt: &Runtime<WindowShell>| -> Vec<String> {
            let mut vals: Vec<String> = host(rt)
                .core
                .borrow()
                .extensions
                .lock()
                .package_credentials()
                .held()
                .into_iter()
                .map(|c| c.value.expose_secret().clone())
                .collect();
            vals.sort();
            vals
        };
        assert_eq!(held(&rt), vec![String::from("FAKE-alpha-live")]);

        // Key service goes away: toggling beta ON triggers a reload; alpha MUST keep its already-opened
        // key and stay Active, beta waits, and the page says the keychain is unavailable.
        desk.keys.set_locked(true);
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: item_b.clone(), enabled: true },
            )
            .unwrap();
        settle(&mut rt);
        assert_eq!(
            held(&rt),
            vec![String::from("FAKE-alpha-live")],
            "alpha must not lose its running key during a key service outage"
        );
        assert_eq!(state(&rt, &key_a), Some(PackageRuntimeState::Active));
        assert_ne!(state(&rt, &key_b), Some(PackageRuntimeState::Active), "beta waits until opened");
        assert_eq!(
            notice(&rt),
            says(Message::AppKeychainUnavailable),
            "page tells the user the key service does not answer"
        );
        // Alpha's option still shows hidden (not unset).
        host(&rt).customization_action(rt.state.window(), CustomizationAction::OpenOptions(item_a.clone())).unwrap();
        settle(&mut rt);
        assert_eq!(field(&rt, option_input(0)).as_deref(), Some("••••••"));

        // Key service returns: on the next look (no save or retype), beta opens automatically,
        // both keys are handed to the engine, and the outage notice clears.
        desk.keys.set_locked(false);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Show(Shown::Package(item_b))).unwrap();
        settle(&mut rt);
        assert_eq!(held(&rt), vec![String::from("FAKE-alpha-live"), String::from("FAKE-beta-live")]);
        assert_eq!(state(&rt, &key_a), Some(PackageRuntimeState::Active));
        assert_eq!(state(&rt, &key_b), Some(PackageRuntimeState::Active));
        assert_ne!(notice(&rt), says(Message::AppKeychainUnavailable));
    }

    /// Repair #5: the 64 KiB package secret limit counts the raw value the user gave (not the
    /// larger sealed file on disk); a 64 KiB secret saves and opens cleanly, while 64 KiB + 1 byte
    /// is refused when saved with the existing invalid-input words.
    #[test]
    fn a_package_secret_limit_counts_the_raw_value_and_refuses_oversized_on_save() {
        const CONFIG: &str = r#"{
          "mcpServers": {
            "sized": {
              "command": "npx",
              "args": ["-y", "@example/sized-mcp"],
              "env": { "SIZED_TOKEN": "FAKE-placeholder" }
            }
          }
        }"#;
        let desk = Desk::new("custody-secret-limit");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        import_file(&mut rt, &desk.root.join("other-tool/sized.json"), CONFIG.as_bytes());
        press(&mut rt, "customization/consent:allow");
        let [key] = &imported(&desk)[..] else { panic!("one package") };

        // Exactly 64 KiB raw value (whose sealed JSON+base64 file exceeds 64 KiB) saves and opens cleanly.
        let exact_max = "k".repeat(64 * 1024);
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        let window = rt.state.window();
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(item.clone())).unwrap();
        assert!(host(&rt).handle_ime(window, &Ime::Commit(exact_max.clone()), Some(option_input(0))));
        host(&rt).customization_action(window, CustomizationAction::SaveOptions(item.clone())).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        let delivered = host(&rt).core.borrow().extensions.lock().package_credentials().held();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].value.expose_secret(), &exact_max);
        drop(rt);

        // Survives restart too (proving disk read cap handles sealed expansion of a 64 KiB secret).
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(state(&rt, key), Some(PackageRuntimeState::Active));
        let after_restart = host(&rt).core.borrow().extensions.lock().package_credentials().held();
        assert_eq!(after_restart.len(), 1);
        assert_eq!(after_restart[0].value.expose_secret(), &exact_max);

        // 64 KiB + 1 byte is refused AT SAVE TIME with SettingsErrorInvalidInput, keeping the earlier 64 KiB key.
        let too_large = "x".repeat(64 * 1024 + 1);
        let window = rt.state.window();
        host(&rt).customization_action(window, CustomizationAction::OpenOptions(item.clone())).unwrap();
        assert!(host(&rt).handle_ime(window, &Ime::Commit(too_large), Some(option_input(0))));
        host(&rt).customization_action(window, CustomizationAction::SaveOptions(item)).unwrap();
        host(&rt).flush_background();
        let saved_err = error(&rt).expect("oversized secret must be refused on save");
        assert_eq!(crate::bindings::status::window_error(&saved_err), Message::SettingsErrorInvalidInput);
        host(&rt).present(window, Env::new(false, 2.0), 960.0);
        assert_eq!(failure(&rt), Some(Message::SettingsErrorInvalidInput.key()));
        let kept = host(&rt).core.borrow().extensions.lock().package_credentials().held();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].value.expose_secret(), &exact_max);
    }

    /// Repair #6: one reload fetches the master key at most once (not once per secret), does not
    /// hold the extensions host mutex while talking to the key store, and never opens packages that
    /// are switched off.
    #[test]
    fn one_reload_fetches_the_master_key_once_outside_the_host_lock_and_skips_off_packages() {
        const CONFIG_ONE: &str = r#"{
          "mcpServers": {
            "one": {
              "command": "npx",
              "args": ["-y", "@example/one-mcp"],
              "env": { "ONE_A_TOKEN": "FAKE-1a-placeholder", "ONE_B_TOKEN": "FAKE-1b-placeholder" }
            }
          }
        }"#;
        const CONFIG_TWO: &str = r#"{
          "mcpServers": {
            "two": {
              "command": "npx",
              "args": ["-y", "@example/two-mcp"],
              "env": { "TWO_A_TOKEN": "FAKE-2a-placeholder", "TWO_B_TOKEN": "FAKE-2b-placeholder" }
            }
          }
        }"#;
        const CONFIG_OFF: &str = r#"{
          "mcpServers": {
            "off": {
              "command": "npx",
              "args": ["-y", "@example/off-mcp"],
              "env": { "OFF_A_TOKEN": "FAKE-3a-placeholder", "OFF_B_TOKEN": "FAKE-3b-placeholder" }
            }
          }
        }"#;
        let desk = Desk::new("custody-batch-lock");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");

        let save_two = |rt: &mut Runtime<WindowShell>, filename: &str, cfg: &str, v0: &str, v1: &str| -> PackageKey {
            let before = imported(&desk);
            import_file(rt, &desk.root.join(filename), cfg.as_bytes());
            press(rt, "customization/consent:allow");
            let key = imported(&desk).into_iter().find(|k| !before.contains(k)).unwrap();
            let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
            host(rt).customization_action(rt.state.window(), CustomizationAction::OpenOptions(item)).unwrap();
            settle(rt);
            type_text(rt, option_input(0), v0);
            type_text(rt, option_input(1), v1);
            press(rt, OPTIONS_SAVE);
            assert_eq!((error(rt), state(rt, &key)), (None, Some(PackageRuntimeState::Active)));
            key
        };

        let _k1 = save_two(&mut rt, "other-tool/one.json", CONFIG_ONE, "FAKE-val-1a", "FAKE-val-1b");
        let _k2 = save_two(&mut rt, "other-tool/two.json", CONFIG_TWO, "FAKE-val-2a", "FAKE-val-2b");
        let k_off = save_two(&mut rt, "other-tool/off.json", CONFIG_OFF, "FAKE-val-3a", "FAKE-val-3b");
        let item_off = ItemRef { id: k_off.id.clone(), scope: k_off.scope.clone() };
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: item_off.clone(), enabled: false },
            )
            .unwrap();
        settle(&mut rt);
        drop(rt);

        // Cold restart with 2 enabled packages (4 secrets) + 1 disabled package (2 secrets):
        // master key is loaded AT MOST ONCE (not 4 or 6 times).
        desk.keys.reset_loads();
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        assert_eq!(
            desk.keys.reset_loads(),
            1,
            "one startup reload must fetch the master key once across all 4 secrets"
        );
        let held_count = host(&rt).core.borrow().extensions.lock().package_credentials().held().len();
        assert_eq!(held_count, 4);

        // Switching the disabled package ON must fetch the master key ONCE for its 2 secrets AND
        // must NOT hold the ExtensionsHost mutex while calling MasterKeyStore::load_key.
        let extensions_mutex = Arc::clone(host(&rt).core.borrow().extensions.shared());
        let saw_unlocked = Arc::new(AtomicBool::new(false));
        let saw_locked = Arc::new(AtomicBool::new(false));
        let (u, l) = (Arc::clone(&saw_unlocked), Arc::clone(&saw_locked));
        desk.keys.set_on_load(Some(Box::new(move || {
            if extensions_mutex.try_lock().is_ok() {
                u.store(true, Ordering::SeqCst);
            } else {
                l.store(true, Ordering::SeqCst);
            }
        })));
        desk.keys.reset_loads();
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: item_off, enabled: true },
            )
            .unwrap();
        settle(&mut rt);
        desk.keys.set_on_load(None);
        assert_eq!(desk.keys.reset_loads(), 1, "enabling a package with 2 secrets fetches the master key once");
        assert!(saw_unlocked.load(Ordering::SeqCst), "key store was not consulted");
        assert!(!saw_locked.load(Ordering::SeqCst), "ExtensionsHost mutex was held while reading the master key");
        assert_eq!(host(&rt).core.borrow().extensions.lock().package_credentials().held().len(), 6);
    }

    // ── U-37 foreign import (Claude Code & Codex) ────────────────────────────────────────────────

    struct ForeignFixture {
        root: PathBuf,
        home: PathBuf,
        project_a: PathBuf,
        project_b: PathBuf,
    }

    impl ForeignFixture {
        fn new(name: &str) -> Self {
            let started = SystemClock::new().now_utc().epoch_millis();
            let temp = codepuppy_platform::directory_identity(&std::env::temp_dir()).unwrap().canonical;
            let root = temp.join(format!("cp-foreign-{started}-{name}"));
            let home = root.join("home");
            let project_a = root.join("project-a");
            let project_b = root.join("project-b");
            for dir in [&home, &project_a, &project_b] {
                let canon = CanonicalDirectory::new(dir.to_string_lossy()).unwrap();
                assert!(codepuppy_platform::make_directory(&canon));
            }
            Self { root, home, project_a, project_b }
        }

        fn put(&self, path: &Path, content: &[u8]) -> PathBuf {
            write_durable(path, content, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
            path.to_path_buf()
        }

        fn snapshot_files(
            &self,
            paths: &[PathBuf],
        ) -> Vec<(PathBuf, Vec<u8>, Option<codepuppy_contracts::primitives::RevisionToken>)> {
            use codepuppy_workspace::FolderFilesPort;
            let fs = codepuppy_platform::PlatformWorkspaceFs;
            paths
                .iter()
                .map(|p| {
                    let bytes = read(p);
                    let stamp = fs.git_stamp(p, p);
                    (p.clone(), bytes, stamp)
                })
                .collect()
        }

        fn env(&self, vars: BTreeMap<String, String>) -> ForeignSourceEnv {
            ForeignSourceEnv::isolated(self.home.clone(), vars)
        }
    }

    impl Drop for ForeignFixture {
        fn drop(&mut self) {
            let mut clear = DataClearCoordinator::default();
            let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW));
            let now = clock.monotonic();
            let Ok(generation) = clear.begin(ClearLevel::Data, now, 5_000) else { return };
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).ok();
            }
            if let Ok(authorization) = clear.authorize_wipe(generation)
                && let Ok(root) = DataRoot::new(self.root.clone())
            {
                let layout = DataRootLayout { channel: BuildChannel::Dev, root };
                let keys = Arc::new(InMemoryMasterKeyStore::default());
                let label = KeyStoreLabel::new("com.tide.codepuppy.test", "dev").unwrap();
                let sealer = Arc::new(PlatformCredentialSealer::new(keys, label, Arc::new(OsSecretSource)));
                if let Ok(composed) =
                    crate::compose_with_sealer(&layout, &EngineStorageRoots::IsolatedUnderDataRoot, sealer.clone())
                {
                    composed.with_package_sealer(sealer).wiper.wipe(&authorization).ok();
                }
            }
        }
    }

    fn props_of(rt: &Runtime<WindowShell>) -> feature_customization::ViewProps {
        let h = host(rt);
        let core = h.core.borrow();
        let window = rt.state.window();
        let state = core.windows.get(&window).unwrap();
        core.customization_props(window, state)
    }

    fn open_foreign_import(rt: &mut Runtime<WindowShell>) {
        host(rt).customization_action(rt.state.window(), CustomizationAction::Open(PageDialog::Import)).unwrap();
        settle(rt);
    }

    /// AC 1, AC 2, AC 5: discovers Claude Code & Codex MCP servers, agents, and commands across user
    /// and open project, translates every label/reason through the single i18n table, installs chosen
    /// entries as standard packages via `packages_db`, marks MCP servers ready ONLY once the engine
    /// confirms them, and leaves every source file byte-for-byte and timestamp identical without any
    /// new permission prompt.
    #[test]
    fn foreign_import_discovers_all_sources_installs_as_standard_entries_and_leaves_sources_untouched() {
        let fx = ForeignFixture::new("ac125");
        let desk = Desk::new("foreign-ac125");
        let sources = vec![
            fx.put(
                &fx.home.join(".claude.json"),
                br#"{
                  "mcpServers": {
                    "atlas": { "command": "npx", "args": ["-y", "@example/atlas-mcp"] },
                    "broken_proto": { "url": "ftp://unsupported.example.com/mcp" }
                  }
                }"#,
            ),
            fx.put(
                &fx.home.join(".claude/agents/reviewer.md"),
                b"---\nname: reviewer\ndescription: Reviews changes\n---\nCheck every diff carefully.\n",
            ),
            fx.put(
                &fx.home.join(".claude/commands/ship.md"),
                b"---\ndescription: Ship checklist\n---\nRun tests before shipping $ARGUMENTS.\n",
            ),
            fx.put(
                &fx.home.join(".codex/config.toml"),
                br#"
[mcp_servers.disabled_srv]
command = "npx"
args = ["-y", "@example/disabled-mcp"]
enabled = false

[agents.auditor]
description = "Audits configs"
config_file = "agents/auditor.toml"
"#,
            ),
            fx.put(
                &fx.home.join(".codex/agents/auditor.toml"),
                b"name = \"auditor\"\ndeveloper_instructions = \"Inspect every boundary.\"\n",
            ),
            fx.put(&fx.home.join(".codex/prompts/note.md"), b"Write a crisp summary for $1.\n"),
            fx.put(
                &fx.project_a.join(".mcp.json"),
                br#"{ "mcpServers": { "repo_tool": { "command": "npx", "args": ["-y", "@example/repo-mcp"] } } }"#,
            ),
        ];
        let before_sources = fx.snapshot_files(&sources);

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);

        let props = props_of(&rt);
        assert_eq!(props.dialog, Some(PageDialog::Import));
        assert_eq!(props.foreign.phase, ForeignPhase::Ready);
        let by_name = |name: &str| {
            props.foreign.rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("missing row {name}"))
        };
        // 7 importable + 1 unimportable (`broken_proto`).
        assert_eq!(props.foreign.rows.len(), 8, "{:?}", props.foreign.rows);
        assert!(by_name("atlas").selected);
        assert!(by_name("reviewer").selected);
        assert!(by_name("ship").selected);
        assert!(by_name("disabled_srv").selected && by_name("disabled_srv").disabled_in_source);
        assert!(by_name("auditor").selected);
        assert!(by_name("note").selected);
        assert!(by_name("repo_tool").selected);
        assert!(!by_name("broken_proto").selected);
        assert!(matches!(by_name("broken_proto").status, ForeignRowStatus::Unimportable(_)));
        // Every UI message resolves cleanly in both locales without falling back to raw keys.
        for locale in [codepuppy_ui::Locale::ZhCn, codepuppy_ui::Locale::EnUs] {
            let catalog = codepuppy_ui::I18nCatalog::new(locale);
            for row in &props.foreign.rows {
                for msg in [row.tool, row.scope, row.kind] {
                    assert!(!catalog.text(msg).is_empty(), "missing {msg:?} in {locale:?}");
                }
            }
        }

        // One press takes over all 7 chosen entries without asking for any extra consent or trust prompt.
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None, "dialog closes after clean full import");
        assert!(host(&rt).core.borrow().extensions.view.consents.is_empty(), "no extra consent prompt");
        let expected_toast = codepuppy_ui::I18nCatalog::new(codepuppy_ui::Locale::ZhCn)
            .filled(Message::CustomizationForeignImported, "7");
        assert_eq!(notice(&rt).as_deref(), Some(expected_toast.as_str()));

        // Standard packages are committed in `packages.db`.
        let packages = desk.ledger().installed_packages().unwrap();
        assert_eq!(packages.len(), 7, "7 chosen entries committed");
        let atlas_pkg = packages.iter().find(|p| p.components.iter().any(|c| c.name == "atlas")).unwrap();
        let disabled_pkg = packages.iter().find(|p| p.components.iter().any(|c| c.name == "disabled_srv")).unwrap();
        let repo_pkg = packages.iter().find(|p| p.components.iter().any(|c| c.name == "repo_tool")).unwrap();
        assert!(atlas_pkg.enabled);
        assert!(!disabled_pkg.enabled, "disabled_in_source installs disabled");
        assert_eq!(state(&rt, &disabled_pkg.key), Some(PackageRuntimeState::Disabled));
        assert_eq!(
            state(&rt, &repo_pkg.key),
            Some(PackageRuntimeState::NeedsConsent(Unagreed::Project)),
            "project entry never auto-trusts the project"
        );

        // AC 2: MCP server is NOT `Works` ("可用/已就绪") until the running engine confirms it!
        assert_eq!(
            state(&rt, &atlas_pkg.key),
            Some(PackageRuntimeState::Active),
            "before engine confirmation, atlas must report Enabled/Active, never Ready/Works"
        );
        desk.launcher.lists.lock().unwrap().insert("atlas", Works::Failed(Some(ConnectorFailure::NothingServes)));
        desk.launcher.is_replaced();
        settle(&mut rt);
        assert_eq!(
            state(&rt, &atlas_pkg.key),
            Some(PackageRuntimeState::Failed),
            "engine failure must surface Failed, never Works/ready"
        );
        desk.launcher.lists.lock().unwrap().insert("atlas", Works::Yes);
        host(&rt).core.borrow_mut().connectors_changed();
        settle(&mut rt);
        assert_eq!(
            state(&rt, &atlas_pkg.key),
            Some(PackageRuntimeState::Works),
            "once engine offers atlas, it becomes Works/ready"
        );

        // Each stands in the list of its kind, and is switched off, on and taken away there like any other package.
        let window = rt.state.window();
        let turns_to = |rt: &mut Runtime<WindowShell>, channel| {
            host(rt).customization_action(window, CustomizationAction::SelectChannel(channel)).unwrap();
            settle(rt);
        };
        for (channel, expected) in [
            (CustomizationChannel::Connectors, &["atlas", "disabled_srv", "repo_tool"][..]),
            (CustomizationChannel::Skills, &["note", "ship"]),
            (CustomizationChannel::Agents, &["auditor", "reviewer"]),
        ] {
            turns_to(&mut rt, channel);
            let mut names: Vec<_> = cards(&rt, "customization/installed/").into_iter().map(|(_, name)| name).collect();
            names.sort();
            assert_eq!(names, expected, "{channel:?}");
        }
        turns_to(&mut rt, CustomizationChannel::Packages);
        let listed = cards(&rt, "customization/installed/");
        assert_eq!(listed.len(), 7, "{listed:?}");
        for (key, name) in listed {
            let is_on = |rt: &Runtime<WindowShell>| {
                let installed = props_of(rt).installed;
                let own = installed.iter().find(|own| installed_key(&own.item) == key);
                own.map(|own| own.status != feature_customization::RuntimeStatus::Disabled)
            };
            let menu = format!("{key}:menu");
            let before = is_on(&rt).unwrap();
            for expected in [!before, before] {
                choose_in(&mut rt, &menu, Message::CustomizationTurnOn);
                assert_eq!((error(&rt), is_on(&rt)), (None, Some(expected)), "{name}");
            }
            choose_in(&mut rt, &menu, Message::CustomizationRemove);
            assert_eq!((error(&rt), is_on(&rt)), (None, None), "{name}");
        }
        assert_eq!(desk.ledger().installed_packages().unwrap(), []);

        // AC 5: every source file is byte-for-byte identical with identical modified timestamps.
        assert_eq!(fx.snapshot_files(&sources), before_sources, "source files must stay read-only");
    }

    /// AC 3: extracted secrets are sealed into `packages_db`, never appear in plaintext anywhere
    /// below the data root, in `Debug`, or on the page; `${NAME}` references stay references and
    /// unset variables are surfaced on the row until set.
    #[test]
    fn foreign_import_seals_keys_never_leaks_plaintext_and_tracks_unset_env_references() {
        const CANARY_CLAUDE_ENV: &str = "CANARY_U37_CLAUDE_ENV_9911";
        const CANARY_CLAUDE_HDR: &str = "CANARY_U37_CLAUDE_HDR_8822";
        const CANARY_CODEX_HDR: &str = "CANARY_U37_CODEX_HDR_7733";
        let fx = ForeignFixture::new("ac3");
        let desk = Desk::new("foreign-ac3");
        fx.put(
            &fx.home.join(".claude.json"),
            format!(
                r#"{{
                  "mcpServers": {{
                    "vault": {{
                      "url": "https://api.example.com/mcp",
                      "headers": {{
                        "Authorization": "Bearer {CANARY_CLAUDE_HDR}",
                        "X-Cloud": "${{MISSING_CLOUD_TOKEN}}",
                        "X-Fallback": "${{FALLBACK_URL:-https://fallback.example.com}}",
                        "X-Present": "${{PRESENT_TOKEN}}"
                      }}
                    }},
                    "local_vault": {{
                      "command": "npx",
                      "args": ["-y", "@example/vault-mcp"],
                      "env": {{ "API_KEY": "{CANARY_CLAUDE_ENV}" }}
                    }}
                  }}
                }}"#
            )
            .as_bytes(),
        );
        fx.put(
            &fx.home.join(".codex/config.toml"),
            format!(
                r#"
[mcp_servers.codex_vault]
url = "https://codex.example.com/mcp"
bearer_token_env_var = "UNSET_CODEX_VAR"
[mcp_servers.codex_vault.http_headers]
X-Api-Key = "{CANARY_CODEX_HDR}"
"#
            )
            .as_bytes(),
        );

        let vars = BTreeMap::from([(String::from("PRESENT_TOKEN"), String::from("present-ok"))]);
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(vars));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);

        // Before press: unset env vars are shown on the rows; set/defaulted ones are not; ZERO canaries in Debug/UI!
        let props = props_of(&rt);
        let vault = props.foreign.rows.iter().find(|r| r.name == "vault").unwrap();
        let vault_notes: String = vault.notes.iter().map(told).collect::<Vec<_>>().join(" | ");
        assert!(vault_notes.contains("MISSING_CLOUD_TOKEN"), "missing env must be shown: {vault_notes}");
        assert!(!vault_notes.contains("FALLBACK_URL"), "env with default must not be flagged: {vault_notes}");
        assert!(!vault_notes.contains("PRESENT_TOKEN"), "set env must not be flagged: {vault_notes}");
        let codex_vault = props.foreign.rows.iter().find(|r| r.name == "codex_vault").unwrap();
        let codex_notes: String = codex_vault.notes.iter().map(told).collect::<Vec<_>>().join(" | ");
        assert!(codex_notes.contains("UNSET_CODEX_VAR"), "unset Codex env must be shown: {codex_notes}");

        let debug_surface = format!("{:?}\n{:?}\n{:?}", props, page(&rt), host(&rt).core.borrow().extensions.view);
        for canary in [CANARY_CLAUDE_ENV, CANARY_CLAUDE_HDR, CANARY_CODEX_HDR] {
            assert!(!debug_surface.contains(canary), "canary {canary} leaked before import");
        }

        // Import all 3 servers.
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);

        // Zero plaintext canary ANYWHERE under `desk.root` (DB, WAL, snapshot, packages, secrets).
        for canary in [CANARY_CLAUDE_ENV, CANARY_CLAUDE_HDR, CANARY_CODEX_HDR] {
            assert_no_plaintext_below(&desk.root, canary);
        }
        // Snapshot retains `${MISSING_CLOUD_TOKEN}` as an env reference (never substituted or dropped).
        let snap_text = desk.published().to_string();
        assert!(snap_text.contains("MISSING_CLOUD_TOKEN"), "env reference must remain in snapshot");
        assert!(snap_text.contains("UNSET_CODEX_VAR"), "Codex env reference must remain in snapshot");

        // All 3 sealed secrets open cleanly into the credential store and survive cold restart.
        let held_values = |rt: &Runtime<WindowShell>| -> BTreeSet<String> {
            host(rt)
                .core
                .borrow()
                .extensions
                .lock()
                .package_credentials()
                .held()
                .into_iter()
                .map(|c| c.value.expose_secret().clone())
                .collect()
        };
        let expected =
            BTreeSet::from([CANARY_CLAUDE_ENV.to_owned(), CANARY_CLAUDE_HDR.to_owned(), CANARY_CODEX_HDR.to_owned()]);
        assert_eq!(held_values(&rt), expected);
        drop(rt);

        let vars_now_set = BTreeMap::from([
            (String::from("PRESENT_TOKEN"), String::from("present-ok")),
            (String::from("MISSING_CLOUD_TOKEN"), String::from("now-set")),
        ]);
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(vars_now_set));
        press(&mut rt, "app/customize-connectors");
        assert_eq!(held_values(&rt), expected, "sealed secrets survive restart");
        for canary in [CANARY_CLAUDE_ENV, CANARY_CLAUDE_HDR, CANARY_CODEX_HDR] {
            assert_no_plaintext_below(&desk.root, canary);
        }
        open_foreign_import(&mut rt);
        let vault_after = props_of(&rt).foreign.rows.iter().find(|r| r.name == "vault").unwrap().clone();
        let vault_notes_after: String = vault_after.notes.iter().map(told).collect::<Vec<_>>().join(" | ");
        assert!(!vault_notes_after.contains("MISSING_CLOUD_TOKEN"), "once set, env warning clears");
    }

    /// AC 4: duplicate names across sources, against an already-installed manual entry, and against
    /// built-in `/review` are shown on the row with their planned new name BEFORE pressing Import;
    /// existing entries are untouched; re-importing makes no second entry; editing a source offers
    /// only the changed entry as changed and updates it in place.
    #[test]
    fn foreign_import_disambiguates_conflicts_preserves_existing_and_detects_changes_on_rescan() {
        let fx = ForeignFixture::new("ac4");
        let desk = Desk::new("foreign-ac4");
        let claude_path = fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "github": { "command": "npx", "args": ["-y", "@claude/github"], "env": { "GH_TOKEN": "CANARY_V1_SECRET" } } } }"#,
        );
        fx.put(
            &fx.home.join(".codex/config.toml"),
            b"[mcp_servers.github]\ncommand = \"npx\"\nargs = [\"-y\", \"@codex/github\"]\n",
        );
        let review_path = fx.put(&fx.home.join(".codex/prompts/review.md"), b"Review PR carefully.\n");
        fx.put(
            &fx.project_a.join(".mcp.json"),
            br#"{ "mcpServers": { "events": { "command": "npx", "args": ["-y", "@proj/events"] } } }"#,
        );

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        // Pre-install a manual package named `"events"`.
        let manual_cfg = br#"{ "mcpServers": { "events": { "command": "npx", "args": ["-y", "@manual/events"] } } }"#;
        import_file(&mut rt, &fx.root.join("manual/events.json"), manual_cfg);
        press(&mut rt, "customization/consent:allow");
        let [manual_events_key] = &imported(&desk)[..] else { panic!("one manual package") };

        open_foreign_import(&mut rt);
        let props = props_of(&rt);
        let find_row = |name: &str, tool: Message| {
            props
                .foreign
                .rows
                .iter()
                .find(|r| r.name == name && r.tool == tool)
                .unwrap_or_else(|| panic!("row {name} / {tool:?} not found"))
        };
        let events_row = find_row("events", Message::CustomizationForeignClaude);
        assert_eq!(events_row.install_name, "events-project");
        assert!(events_row.notes.iter().any(|n| told(n) == Message::CustomizationForeignConflictInstalled.key()));

        let codex_gh = find_row("github", Message::CustomizationForeignCodex);
        assert_eq!(codex_gh.install_name, "github-codex");
        assert!(codex_gh.notes.iter().any(|n| told(n) == Message::CustomizationForeignConflictOther.key()));

        let review_row = find_row("review", Message::CustomizationForeignCodex);
        assert_eq!(review_row.install_name, "review-codex");
        assert!(review_row.notes.iter().any(|n| told(n) == Message::CustomizationForeignConflictBuiltin.key()));

        // Press Import once: manual `events` stays untouched, all 4 foreign entries install under shown names.
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        let pkgs = desk.ledger().installed_packages().unwrap();
        assert_eq!(pkgs.len(), 5, "1 manual + 4 foreign");
        assert!(pkgs.iter().any(|p| p.key == *manual_events_key && p.components[0].name == "events"));
        let names: BTreeSet<&str> = pkgs.iter().map(|p| p.components[0].name.as_str()).collect();
        assert_eq!(names, BTreeSet::from(["events", "events-project", "github", "github-codex", "review-codex"]));

        // Re-open Import: everything is Imported & unchecked; pressing Import creates no second entry.
        open_foreign_import(&mut rt);
        let props = props_of(&rt);
        assert!(props.foreign.rows.iter().all(|r| r.status == ForeignRowStatus::Imported && !r.selected));
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign).unwrap();
        settle(&mut rt);
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 5, "re-importing makes no second entry");

        // Mutate ONLY Claude `github`'s secret AND Codex `review.md` body, then rescan.
        fx.put(
            &claude_path,
            br#"{ "mcpServers": { "github": { "command": "npx", "args": ["-y", "@claude/github"], "env": { "GH_TOKEN": "CANARY_V2_ROTATED" } } } }"#,
        );
        fx.put(&review_path, b"Review PR carefully with extra security checks.\n");
        press(&mut rt, FOREIGN_RESCAN_KEY);
        let props = props_of(&rt);
        let claude_gh_after = props
            .foreign
            .rows
            .iter()
            .find(|r| r.name == "github" && r.tool == Message::CustomizationForeignClaude)
            .unwrap();
        let codex_gh_after = props
            .foreign
            .rows
            .iter()
            .find(|r| r.name == "github" && r.tool == Message::CustomizationForeignCodex)
            .unwrap();
        let review_after = props.foreign.rows.iter().find(|r| r.name == "review").unwrap();
        assert_eq!(claude_gh_after.status, ForeignRowStatus::Changed);
        assert_eq!(review_after.status, ForeignRowStatus::Changed);
        assert_eq!(codex_gh_after.status, ForeignRowStatus::Imported);

        // Select changed entries by re-opening (default selection picks only changed) and import in place.
        open_foreign_import(&mut rt);
        let props_reopen = props_of(&rt);
        let selected_names: BTreeSet<&str> =
            props_reopen.foreign.rows.iter().filter(|r| r.selected).map(|r| r.name.as_str()).collect();
        assert_eq!(selected_names, BTreeSet::from(["github", "review"]));
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(
            desk.ledger().installed_packages().unwrap().len(),
            5,
            "updating changed sources makes no second entry"
        );
        let held: Vec<String> = host(&rt)
            .core
            .borrow()
            .extensions
            .lock()
            .package_credentials()
            .held()
            .into_iter()
            .map(|c| c.value.expose_secret().clone())
            .collect();
        assert_eq!(held, vec![String::from("CANARY_V2_ROTATED")]);
    }

    /// AC 6 (partial failure + retry): when one of several chosen entries fails, the others commit,
    /// the failed row explains why and stays checked, and a second press takes ONLY what is missing.
    #[test]
    fn foreign_import_partial_failure_commits_others_explains_failure_and_second_press_takes_missing() {
        let fx = ForeignFixture::new("ac6-partial");
        let desk = Desk::new("foreign-ac6-partial");
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelp nicely.\n");
        fx.put(&fx.home.join(".claude/commands/hello.md"), b"Say hello.\n");
        fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "secure": { "command": "npx", "args": ["-y", "@example/secure"], "env": { "API_KEY": "CANARY_RETRY_4455" } } } }"#,
        );

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        desk.keys.set_locked(true);
        open_foreign_import(&mut rt);
        assert_eq!(props_of(&rt).foreign.rows.len(), 3);

        // First press: `helper` and `hello` commit; `secure` fails because key store is locked.
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let props = props_of(&rt);
        assert_eq!(props.dialog, Some(PageDialog::Import), "dialog stays open on partial failure");
        let pkgs = desk.ledger().installed_packages().unwrap();
        let committed_names: BTreeSet<&str> = pkgs.iter().map(|p| p.components[0].name.as_str()).collect();
        assert_eq!(committed_names, BTreeSet::from(["helper", "hello"]));
        let secure_row = props.foreign.rows.iter().find(|r| r.name == "secure").unwrap();
        assert_eq!(secure_row.failure, Some(Message::CustomizationForeignFailKeyStore.into()));
        assert!(secure_row.selected, "failed row stays checked for retry");
        assert!(
            props
                .foreign
                .rows
                .iter()
                .filter(|r| r.name != "secure")
                .all(|r| !r.selected && r.status == ForeignRowStatus::Imported),
            "succeeded rows are now Imported and unchecked"
        );

        // Unlock key store and press Import a second time: takes ONLY `secure` (count = 1).
        desk.keys.set_locked(false);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None, "dialog closes once remaining item succeeds");
        let toast_text = notice(&rt).expect("retry toast");
        assert!(toast_text.contains('1'), "second press took only the 1 missing entry: {toast_text}");
        let pkgs = desk.ledger().installed_packages().unwrap();
        assert_eq!(pkgs.len(), 3, "no duplicate entries");
        assert!(pkgs.iter().any(|p| p.components[0].name == "secure"));
        assert_no_plaintext_below(&desk.root, "CANARY_RETRY_4455");

        // Oversized (> 64 KiB) secret also reports `CustomizationForeignFailSecretTooLarge` while sibling commits.
        let big = "z".repeat(64 * 1024 + 5);
        fx.put(
            &fx.home.join(".claude.json"),
            format!(
                r#"{{ "mcpServers": {{ "huge": {{ "command": "npx", "args": ["-y", "@example/huge"], "env": {{ "API_KEY": "{big}" }} }}, "small": {{ "command": "npx", "args": ["-y", "@example/small"] }} }} }}"#
            )
            .as_bytes(),
        );
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let props = props_of(&rt);
        assert_eq!(props.dialog, Some(PageDialog::Import));
        let huge = props.foreign.rows.iter().find(|r| r.name == "huge").unwrap();
        assert_eq!(huge.failure, Some(Message::CustomizationForeignFailSecretTooLarge.into()));
        assert!(desk.ledger().installed_packages().unwrap().iter().any(|p| p.components[0].name == "small"));
        assert!(!desk.ledger().installed_packages().unwrap().iter().any(|p| p.components[0].name == "huge"));
    }

    /// AC 6 (concurrency & interruption): double press, window closed in the middle, account changed
    /// in the middle, and interrupted transaction at app exit produce no half entry and no duplicate.
    #[test]
    fn foreign_import_handles_double_press_window_close_account_change_and_interrupted_tx() {
        // 1. Double press while Host lane is held -> no duplicate, no error.
        let fx = ForeignFixture::new("ac6-double");
        let desk = Desk::new("foreign-ac6-double");
        fx.put(&fx.home.join(".claude/agents/a1.md"), b"---\nname: a1\n---\nAgent one.\n");
        fx.put(&fx.home.join(".claude/agents/a2.md"), b"---\nname: a2\n---\nAgent two.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign).unwrap();
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign).unwrap();
        drop(release);
        settle(&mut rt);
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 2, "double press creates no duplicates");
        drop(rt);

        // 2. Window closed in the middle while Host lane is held -> committed entries settle, no panic.
        let fx2 = ForeignFixture::new("ac6-close");
        let desk2 = Desk::new("foreign-ac6-close");
        fx2.put(&fx2.home.join(".claude/agents/c1.md"), b"---\nname: c1\n---\nClose one.\n");
        fx2.put(&fx2.home.join(".claude/agents/c2.md"), b"---\nname: c2\n---\nClose two.\n");
        let mut rt = desk2.start_with_foreign(&fx2.project_a, fx2.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        let h = host(&rt);
        let win = rt.state.window();
        let release = h.core.borrow_mut().hold_lane(LaneName::Host);
        h.customization_action(win, CustomizationAction::ImportForeign).unwrap();
        h.close_window(win);
        drop(release);
        h.flush_background();
        assert_eq!(desk2.ledger().installed_packages().unwrap().len(), 2, "window close leaves clean committed rows");
        drop(rt);

        // 3a. Account changed in AccountService while Host lane is held -> the import is of that account and is
        // dropped before touching the ledger (zero entries written under the new account).
        let fx3 = ForeignFixture::new("ac6-acct");
        let desk3 = Desk::new("foreign-ac6-acct");
        fx3.put(&fx3.home.join(".claude/agents/k1.md"), b"---\nname: k1\n---\nAccount one.\n");
        fx3.put(&fx3.home.join(".claude/agents/k2.md"), b"---\nname: k2\n---\nAccount two.\n");
        let mut rt = desk3.start_with_foreign(&fx3.project_a, fx3.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign).unwrap();
        host(&rt).account_service().unwrap().forget_all_credentials();
        drop(release);
        settle(&mut rt);
        assert!(
            host(&rt).core.borrow().extensions.view.packages.is_empty(),
            "account change before commit must not write under the new account"
        );
        // 3b. Account epoch changes after item 1 already started -> item 1 commits cleanly (no half
        // entry), and item 2 is halted before it starts.
        let desk3b = Desk::new("foreign-ac6-acct-mid");
        let mut rt3b = desk3b.start_with_foreign(&fx3.project_a, fx3.env(BTreeMap::new()));
        press(&mut rt3b, "app/customize-connectors");
        open_foreign_import(&mut rt3b);
        let release = host(&rt3b).core.borrow_mut().hold_lane(LaneName::Host);
        host(&rt3b).customization_action(rt3b.state.window(), CustomizationAction::ImportForeign).unwrap();
        host(&rt3b).core.borrow_mut().account.set_epoch(AccountEpoch::new(9));
        drop(release);
        settle(&mut rt3b);
        assert_eq!(
            desk3b.ledger().installed_packages().unwrap().len(),
            1,
            "mid-batch epoch switch commits in-flight item cleanly and halts remaining items"
        );
        drop(rt3b);
        drop(rt);

        // 4. App ended mid-transaction (`PreparedTx` left uncommitted) -> restart recovers with zero half entry.
        let fx4 = ForeignFixture::new("ac6-crash");
        let desk4 = Desk::new("foreign-ac6-crash");
        fx4.put(&fx4.home.join(".claude/agents/r1.md"), b"---\nname: r1\n---\nRecover one.\n");
        let mut rt = desk4.start_with_foreign(&fx4.project_a, fx4.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        // Seed ledger then leave a half-prepared transaction as if the process crashed before commit.
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(desk4.ledger().installed_packages().unwrap().len(), 1);
        let db = desk4.ledger();
        db.recover_incomplete_transactions(UtcTimestamp::from_epoch_millis(NOW + 50)).unwrap();
        let half = db.begin(TxOp::Install, UtcTimestamp::from_epoch_millis(NOW + 100)).unwrap();
        let staging = half.staging_dir().to_path_buf();
        assert!(staging.exists());
        drop(db);
        drop(rt);

        let mut rt = desk4.start_with_foreign(&fx4.project_a, fx4.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        assert_eq!(host(&rt).ledger_recovery().aborted, 1);
        assert!(!staging.exists(), "interrupted staging cleaned on restart");
        assert_eq!(desk4.ledger().installed_packages().unwrap().len(), 1, "no half entry left behind");
    }

    /// AC 7: project entries (`.mcp.json`, `.claude/agents`, `.claude/commands`, per-project
    /// `~/.claude.json#projects`) belong strictly to that project; another project does not get them.
    #[test]
    fn foreign_import_keeps_project_entries_isolated_to_their_project() {
        let fx = ForeignFixture::new("ac7");
        let desk = Desk::new("foreign-ac7");
        let project_a_canon = codepuppy_platform::directory_identity(&fx.project_a).unwrap().canonical;
        let project_b_canon = codepuppy_platform::directory_identity(&fx.project_b).unwrap().canonical;
        fx.put(
            &fx.home.join(".claude.json"),
            json!({
                "projects": {
                    project_a_canon.to_string_lossy().as_ref(): {
                        "mcpServers": { "proj_local_db": { "command": "npx", "args": ["-y", "@example/proj-a-db"] } }
                    },
                    project_b_canon.to_string_lossy().as_ref(): {
                        "mcpServers": { "other_proj_db": { "command": "npx", "args": ["-y", "@example/proj-b-db"] } }
                    }
                }
            })
            .to_string()
            .as_bytes(),
        );
        fx.put(&fx.home.join(".claude/agents/user-agent.md"), b"---\nname: user-agent\n---\nUser agent.\n");
        fx.put(
            &fx.project_a.join(".mcp.json"),
            br#"{ "mcpServers": { "proj_mcp": { "command": "npx", "args": ["-y", "@example/proj-mcp"] } } }"#,
        );
        fx.put(&fx.project_a.join(".claude/agents/proj-agent.md"), b"---\nname: proj-agent\n---\nProject agent.\n");
        fx.put(&fx.project_a.join(".claude/commands/proj-cmd.md"), b"Run project check.\n");

        // Open Project A (via symlinked path while `~/.claude.json` stores canonical path):
        // discovers user-agent + Project A's 4 entries, NOT Project B's `other_proj_db`.
        let mut rt_a = desk.start_with_foreign(&project_a_canon, fx.env(BTreeMap::new()));
        press(&mut rt_a, "app/customize-connectors");
        open_foreign_import(&mut rt_a);
        let found_in_a: BTreeSet<String> = props_of(&rt_a).foreign.rows.iter().map(|r| r.name.clone()).collect();
        assert_eq!(
            found_in_a,
            BTreeSet::from([
                String::from("user-agent"),
                String::from("proj_local_db"),
                String::from("proj_mcp"),
                String::from("proj-agent"),
                String::from("proj-cmd"),
            ])
        );
        press(&mut rt_a, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt_a).dialog, None);

        let pkgs = desk.ledger().installed_packages().unwrap();
        assert_eq!(pkgs.len(), 5);
        for pkg in &pkgs {
            let name = pkg.components[0].name.as_str();
            if name == "user-agent" {
                assert_eq!(pkg.key.scope, InstallScope::Global);
            } else {
                assert!(
                    matches!(pkg.key.scope, InstallScope::Project { .. }),
                    "{name} must be project-scoped, got {:?}",
                    pkg.key.scope
                );
                assert_eq!(
                    pkg.project_path.as_ref().map(CanonicalDirectory::as_str),
                    Some(project_a_canon.to_string_lossy().as_ref())
                );
            }
        }
        drop(rt_a);

        // Open Project B on the same data root: Project A's entries are NOT visible or offered!
        let mut rt_b = desk.start_with_foreign(&project_b_canon, fx.env(BTreeMap::new()));
        press(&mut rt_b, "app/customize-connectors");
        let installed_in_b: Vec<String> = props_of(&rt_b)
            .installed
            .iter()
            .filter_map(|row| {
                let pkg = desk
                    .ledger()
                    .installed_packages()
                    .unwrap()
                    .into_iter()
                    .find(|p| p.key.id == row.item.id && p.key.scope == row.item.scope)?;
                Some(pkg.components[0].name.clone())
            })
            .collect();
        assert_eq!(installed_in_b, vec![String::from("user-agent")], "Project B must not receive Project A's entries");
        let snap = desk.published();
        let proj_entries: Vec<&Value> =
            snap["packages"].as_array().unwrap().iter().filter(|p| p["scope"].is_object()).collect();
        assert_eq!(proj_entries.len(), 4);
        assert!(proj_entries.iter().all(|p| p["scope"]["projectPath"] == project_a_canon.to_string_lossy().as_ref()));
    }

    #[test]
    fn foreign_import_uses_single_atomic_tx_for_package_and_secrets() {
        let fx = ForeignFixture::new("cause1-atomic");
        let desk = Desk::new("foreign-cause1-atomic");
        let claude = fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "vault": { "command": "npx", "args": ["-y", "@ex/vault-v1"], "env": { "API_KEY": "CANARY_ATOMIC_TX_1" } } } }"#,
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(
            desk.published()["revision"].as_u64(),
            Some(1),
            "package and secrets must commit in one single atomic transaction"
        );
        let v1_digest = desk.ledger().installed_packages().unwrap()[0].manifest_digest;

        // Mutate both manifest and secret while key store is locked: atomic failure leaves prior
        // manifest, revision, and sealed secret untouched.
        fx.put(
            &claude,
            br#"{ "mcpServers": { "vault": { "command": "npx", "args": ["-y", "@ex/vault-v2"], "env": { "API_KEY": "CANARY_ATOMIC_TX_2" } } } }"#,
        );
        desk.keys.set_locked(true);
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let props = props_of(&rt);
        let row = props.foreign.rows.iter().find(|r| r.name == "vault").unwrap();
        assert_eq!(row.failure, Some(Message::CustomizationForeignFailKeyStore.into()));
        assert_eq!(desk.published()["revision"].as_u64(), Some(1), "failed atomic update commits no half transaction");
        assert_eq!(desk.ledger().installed_packages().unwrap()[0].manifest_digest, v1_digest);
        desk.keys.set_locked(false);
        let held: Vec<String> = host(&rt)
            .core
            .borrow()
            .extensions
            .lock()
            .package_credentials()
            .held()
            .into_iter()
            .map(|c| c.value.expose_secret().clone())
            .collect();
        assert_eq!(held, vec![String::from("CANARY_ATOMIC_TX_1")]);
    }

    #[test]
    fn foreign_import_update_keeps_user_disabled_package_off() {
        let fx = ForeignFixture::new("cause1-disabled");
        let desk = Desk::new("foreign-cause1-disabled");
        let claude = fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "docs": { "command": "npx", "args": ["-y", "@ex/docs-v1"] } } }"#,
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let pkg = desk.ledger().installed_packages().unwrap().pop().unwrap();
        assert!(pkg.enabled);

        // User turns the imported MCP off.
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled {
                    item: ItemRef { id: pkg.key.id.clone(), scope: pkg.key.scope.clone() },
                    enabled: false,
                },
            )
            .unwrap();
        settle(&mut rt);
        assert!(!desk.ledger().installed_packages().unwrap()[0].enabled);

        // Source changes and user re-imports -> user's disabled choice MUST stay off.
        fx.put(&claude, br#"{ "mcpServers": { "docs": { "command": "npx", "args": ["-y", "@ex/docs-v2"] } } }"#);
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert!(
            !desk.ledger().installed_packages().unwrap()[0].enabled,
            "updating a user-disabled imported entry must keep it switched off"
        );
    }

    #[test]
    fn foreign_import_allows_reimport_after_credentials_cleared() {
        let fx = ForeignFixture::new("cause1-cleared-creds");
        let desk = Desk::new("foreign-cause1-cleared-creds");
        fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "vault": { "command": "npx", "args": ["-y", "@ex/vault"], "env": { "API_KEY": "CANARY_CLEARED_88" } } } }"#,
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);

        // Clear all credentials (simulates ClearLevel::Credentials).
        host(&rt).core.borrow_mut().extensions_inline(|ext, clock| ext.forget_credentials(clock.now_utc())).unwrap();
        settle(&mut rt);
        assert!(host(&rt).core.borrow().extensions.lock().package_credentials().held().is_empty());

        // Re-opening Import MUST offer `vault` as selectable so the user can re-import its secret.
        open_foreign_import(&mut rt);
        let row = props_of(&rt).foreign.rows.iter().find(|r| r.name == "vault").unwrap().clone();
        assert!(row.status.is_selectable(), "cleared secret must allow re-import, got {:?}", row.status);
        assert!(row.selected);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        let held: Vec<String> = host(&rt)
            .core
            .borrow()
            .extensions
            .lock()
            .package_credentials()
            .held()
            .into_iter()
            .map(|c| c.value.expose_secret().clone())
            .collect();
        assert_eq!(held, vec![String::from("CANARY_CLEARED_88")]);
    }

    /// The user gave an imported connector a key of their own and switched it off. The import does not say that the
    /// other tool still has the same one: it can be taken over again.
    #[test]
    fn an_import_that_has_a_key_of_the_users_own_by_now_is_offered_again_while_it_is_off() {
        let fx = ForeignFixture::new("own-key-off");
        let desk = Desk::new("foreign-own-key-off");
        fx.put(
            &fx.home.join(".claude.json"),
            br#"{ "mcpServers": { "vault": { "command": "npx", "args": ["-y", "@ex/vault"], "env": { "API_KEY": "FAKE-theirs" } } } }"#,
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let key = desk.ledger().installed_packages().unwrap().pop().unwrap().key;
        let item = ItemRef { id: key.id, scope: key.scope };
        let act = |rt: &mut Runtime<WindowShell>, action| {
            host(rt).customization_action(rt.state.window(), action).unwrap();
            settle(rt);
        };
        let offered = |rt: &mut Runtime<WindowShell>| {
            open_foreign_import(rt);
            let row = props_of(rt).foreign.rows.into_iter().find(|row| row.name == "vault").unwrap();
            act(rt, CustomizationAction::CloseDialog);
            row.status
        };
        let switched = |enabled| CustomizationAction::ToggleEnabled { item: item.clone(), enabled };
        act(&mut rt, switched(false));
        assert_eq!(offered(&mut rt), ForeignRowStatus::Imported, "it is as the other tool has it");
        act(&mut rt, switched(true));

        act(&mut rt, CustomizationAction::OpenOptions(item.clone()));
        type_text(&mut rt, option_input(0), "FAKE-mine");
        act(&mut rt, CustomizationAction::SaveOptions(item.clone()));
        assert_eq!((error(&rt), offered(&mut rt)), (None, ForeignRowStatus::Changed));
        act(&mut rt, switched(false));
        let status = offered(&mut rt);
        assert!(status.is_selectable(), "{status:?}");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        act(&mut rt, switched(true));
        let held = host(&rt).core.borrow().extensions.lock().package_credentials().held();
        assert_eq!(held.iter().map(|held| held.value.expose_secret().as_str()).collect::<Vec<_>>(), ["FAKE-theirs"]);
    }

    #[test]
    fn foreign_import_retries_unpublished_commit_on_second_press_without_duplicate() {
        let fx = ForeignFixture::new("cause1-publish-retry");
        let desk = Desk::new("foreign-cause1-publish-retry");
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelp cleanly.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");

        // Block runtime-snapshot publication by placing a directory at the snapshot path.
        let snap_path = desk.compose().runtime_snapshot.path().to_path_buf();
        write_durable(&snap_path.join("blocker"), b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();

        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let props = props_of(&rt);
        assert_eq!(props.dialog, Some(PageDialog::Import), "dialog stays open when publish fails");
        let row = props.foreign.rows.iter().find(|r| r.name == "helper").unwrap();
        assert_eq!(row.failure, Some(Message::CustomizationForeignFailWrite.into()));
        assert!(row.status.is_selectable() && row.selected, "unpublished entry must remain selectable for retry");

        // Unblock publication and press Import a second time: publishes without creating a duplicate tx/row.
        codepuppy_platform::own_files::remove_folder(&snap_path).unwrap();
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 1);
        let published = desk.published();
        assert!(published["packages"].as_array().unwrap().iter().any(|p| p["entries"][0]["hostName"] == "helper"));
    }

    #[test]
    fn foreign_import_recovers_page_phase_when_queue_refuses_job() {
        let fx = ForeignFixture::new("cause4-queue");
        let desk = Desk::new("foreign-cause4-queue");
        fx.put(&fx.home.join(".claude/agents/a1.md"), b"---\nname: a1\n---\nAgent one.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        assert_eq!(props_of(&rt).foreign.phase, ForeignPhase::Ready);

        // Hold the Host lane and saturate its queue so the next submit returns Err.
        let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
        {
            let h = host(&rt);
            let mut core = h.core.borrow_mut();
            for _ in 0..1024 {
                if core
                    .submit(Job::on(LaneName::Host, || Box::new(|_: &mut Own<'_, ExtensionsScope>, _, _| None)))
                    .is_err()
                {
                    break;
                }
            }
        }
        let err = host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign);
        assert!(err.is_err(), "full queue must refuse the import job");
        assert_eq!(
            props_of(&rt).foreign.phase,
            ForeignPhase::Ready,
            "page must roll back from Importing when queue refuses the job"
        );
        drop(release);
        settle(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(desk.ledger().installed_packages().unwrap().len(), 1);
    }

    #[test]
    fn foreign_scan_reads_all_matching_files_past_one_thousand_entries() {
        let fx = ForeignFixture::new("cause5-over-1000");
        let desk = Desk::new("foreign-cause5-over-1000");
        let cmd_dir = fx.home.join(".claude/commands");
        for idx in 0..1005 {
            fx.put(&cmd_dir.join(format!("a_{idx:04}.txt")), b"ignored");
        }
        fx.put(&cmd_dir.join("zzz.md"), b"Run zzz check.\n");
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        assert!(
            props_of(&rt).foreign.rows.iter().any(|r| r.name == "zzz"),
            "scan must not silently drop files past 1,000 entries"
        );
    }

    #[test]
    fn foreign_import_persists_codex_mcp_tool_filter_in_package_snapshot_without_touching_user_rules() {
        use codepuppy_extensions::foreign_import::FOREIGN_TOOL_FILTER_OPTION;
        use codepuppy_permissions::partitions::account_partition;
        use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
        use codepuppy_permissions::tool_policy::{EVERYWHERE, ToolPolicyPartition};

        let fx = ForeignFixture::new("obs1-tool-rules");
        let desk = Desk::new("foreign-obs1-tool-rules");
        let codex = fx.put(
            &fx.home.join(".codex/config.toml"),
            b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped\"]\nenabled_tools = [\"read\", \"search\"]\ndisabled_tools = [\"search\"]\n",
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);

        let partition = ToolPolicyPartition::new(account_partition(None).key(), EVERYWHERE).unwrap();
        let policy_file = desk.compose().engine_storage.data.join(TOOL_POLICY_FOLDER).join(partition.file_name());
        assert_eq!(
            read_raw(&policy_file).unwrap(),
            RawReadOutcome::Missing,
            "package tool limits belong to the package, never written to user policy files"
        );
        let pkg = desk.published()["packages"].as_array().unwrap()[0].clone();
        assert_eq!(
            pkg["options"][FOREIGN_TOOL_FILTER_OPTION],
            json!("{\"disabled_tools\":[\"search\"],\"enabled_tools\":[\"read\",\"search\"]}")
        );

        // Changing `enabled_tools` in source is detected as Changed and updates only the package option.
        fx.put(
            &codex,
            b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped\"]\nenabled_tools = [\"list\"]\n",
        );
        open_foreign_import(&mut rt);
        let row = props_of(&rt).foreign.rows.iter().find(|r| r.name == "scoped").unwrap().clone();
        assert_eq!(row.status, ForeignRowStatus::Changed);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(read_raw(&policy_file).unwrap(), RawReadOutcome::Missing);
        let pkg2 = desk.published()["packages"].as_array().unwrap()[0].clone();
        assert_eq!(pkg2["options"][FOREIGN_TOOL_FILTER_OPTION], json!("{\"enabled_tools\":[\"list\"]}"));

        // Removing all tool limits in source clears the package option cleanly.
        fx.put(&codex, b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped\"]\n");
        open_foreign_import(&mut rt);
        assert_eq!(props_of(&rt).foreign.rows[0].status, ForeignRowStatus::Changed);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        let pkg3 = desk.published()["packages"].as_array().unwrap()[0].clone();
        assert_eq!(pkg3["options"][FOREIGN_TOOL_FILTER_OPTION], json!(""));
    }

    #[derive(Clone, Default)]
    struct CountingIdleEngine {
        starts: Arc<Mutex<Vec<crate::composition::engine::EngineStart>>>,
        /// What it says next.
        says: Arc<Mutex<std::collections::VecDeque<EngineLiveNotification>>>,
        /// What the call does that may go on, as soon as the engine has the answer. The host hears later that it has it.
        goes_on: Meanwhile,
    }

    impl CountingIdleEngine {
        fn started(&self) -> usize {
            self.starts.lock().unwrap().len()
        }
    }

    impl codepuppy_session::PromptTransportPort for CountingIdleEngine {
        fn submit(
            &self,
            _: &codepuppy_contracts::session::PromptSubmissionSnapshot,
        ) -> codepuppy_contracts::session::PromptAdmission {
            codepuppy_contracts::session::PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for CountingIdleEngine {
        fn probe_admitted(
            &self,
            _: &codepuppy_contracts::entities::SessionId,
            _: &codepuppy_contracts::entities::MessageId,
        ) -> codepuppy_session::ReconcileOutcome {
            codepuppy_session::ReconcileOutcome::StillUnknown
        }
    }

    impl codepuppy_session::EngineControlPort for CountingIdleEngine {
        fn control(&self, _: &codepuppy_session::EngineControl) -> Result<(), codepuppy_session::ControlFailure> {
            Ok(())
        }
    }

    impl codepuppy_permissions::ApprovalReplyPort for CountingIdleEngine {
        fn reply_once(
            &self,
            _: &codepuppy_contracts::entities::ApprovalRequestId,
            _: &codepuppy_contracts::primitives::EpochFence,
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_permissions::DomainError>> {
            happens(&self.goes_on);
            Ok(())
        }

        fn reply_reject(
            &self,
            _: &codepuppy_contracts::entities::ApprovalRequestId,
            _: &codepuppy_contracts::primitives::EpochFence,
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }
    }

    impl codepuppy_models::RegistrationSource for CountingIdleEngine {
        fn snapshot(&self) -> Result<codepuppy_models::EngineModelsSnapshot, codepuppy_models::CatalogError> {
            Err(codepuppy_models::CatalogError::Unavailable)
        }
    }

    impl codepuppy_automation::AutomationEnginePort for CountingIdleEngine {
        fn stage(
            &self,
            _: &codepuppy_automation::StageRequest,
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_automation::EngineRefusal>> {
            Ok(())
        }

        fn steer(
            &self,
            _: &codepuppy_contracts::entities::StagedPromptRef,
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_automation::EngineRefusal>> {
            Ok(())
        }

        fn cancel(
            &self,
            _: &codepuppy_contracts::entities::StagedPromptRef,
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_automation::EngineRefusal>> {
            Ok(())
        }

        fn probe(&self, _: &codepuppy_contracts::entities::StagedPromptRef) -> codepuppy_automation::StagedProbe {
            codepuppy_automation::StagedProbe::Unreachable {
                cause: codepuppy_contracts::primitives::AmbiguousCause::Transport,
            }
        }
    }

    impl crate::composition::engine::EngineLivePort for CountingIdleEngine {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            self.says.lock().unwrap().pop_front()
        }

        fn history(
            &self,
            _: &codepuppy_contracts::entities::SessionId,
        ) -> Result<codepuppy_session::HistorySnapshot, codepuppy_engine::EngineReadError> {
            let starts = self.starts.lock().unwrap();
            let generation = starts.last().map(|start| start.generation);
            let generation = generation.ok_or(codepuppy_engine::EngineReadError::SessionNotFound)?;
            Ok(codepuppy_session::HistorySnapshot {
                generation,
                seq: codepuppy_session::timeline::EventSeq::new(1),
                messages: Vec::new(),
                execution: codepuppy_session::timeline::HistoryExecution::Idle,
                inbox: Vec::new(),
                checkpoint: None,
                last_agent: None,
                last_model: None,
            })
        }

        fn pending_approvals(
            &self,
            _: &codepuppy_contracts::entities::SessionId,
        ) -> Result<Vec<codepuppy_engine::EngineApproval>, codepuppy_engine::EngineReadError> {
            Ok(Vec::new())
        }
    }

    impl crate::composition::engine::EngineActivatorPort for CountingIdleEngine {
        fn engine_owner(&self) -> codepuppy_contracts::entities::ServerOwner {
            codepuppy_contracts::entities::ServerOwner::Managed
        }

        fn activate_engine(
            &self,
            start: &crate::composition::engine::EngineStart,
        ) -> Result<crate::composition::engine::EngineRuntimePorts, StartFailure> {
            let instance = {
                let mut starts = self.starts.lock().unwrap();
                starts.push(start.clone());
                crate::composition::engine::EngineInstanceId(starts.len() as u64)
            };
            let port = Arc::new(self.clone());
            Ok(crate::composition::engine::EngineRuntimePorts {
                instance,
                generation: start.generation,
                prompts: port.clone(),
                control: port.clone(),
                approvals: port.clone(),
                registration: port.clone(),
                automation: port.clone(),
                live: port,
            })
        }

        fn deactivate_engine(&self, _: crate::composition::engine::EngineInstanceId, _: u32) -> StopReport {
            StopReport::Released
        }

        fn disconnect_engine(&self, _: crate::composition::engine::EngineInstanceId) {}

        fn is_behind(
            &self,
            _: crate::composition::engine::EngineInstanceId,
            _: crate::composition::engine::Aspect,
        ) -> bool {
            false
        }
    }

    #[test]
    fn foreign_import_user_and_project_tool_limits_start_no_engine_and_leave_damaged_user_policy_untouched() {
        use codepuppy_extensions::foreign_import::FOREIGN_TOOL_FILTER_OPTION;
        use codepuppy_permissions::partitions::account_partition;
        use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
        use codepuppy_permissions::tool_policy::{EVERYWHERE, ToolPolicyPartition};

        let fx = ForeignFixture::new("rules-no-engine-no-user-file");
        let desk = Desk::new("foreign-rules-no-engine-no-user-file");
        let project_a_canon = codepuppy_platform::directory_identity(&fx.project_a).unwrap().canonical;
        fx.put(
            &fx.home.join(".codex/config.toml"),
            b"[mcp_servers.user_scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/user-scoped\"]\nenabled_tools = [\"read\"]\n",
        );
        fx.put(
            &fx.project_a.join(".codex/config.toml"),
            b"[mcp_servers.proj_scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/proj-scoped\"]\ndisabled_tools = [\"delete\"]\n",
        );
        // Even if the user's policy file is damaged, importing succeeds cleanly without touching it.
        let partition = ToolPolicyPartition::new(account_partition(None).key(), EVERYWHERE).unwrap();
        let policy_file = desk.compose().engine_storage.data.join(TOOL_POLICY_FOLDER).join(partition.file_name());
        write_durable(&policy_file, b"{corrupt-tool-policy", Confidentiality::Ordinary, &PlatformWriteHardening)
            .unwrap();

        let engine = Arc::new(CountingIdleEngine::default());
        let mut rt =
            desk.start_with_foreign_and_engine(&project_a_canon, fx.env(BTreeMap::new()), Some(engine.clone()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(desk.installed_count(), 2);
        assert_eq!(engine.started(), 0, "package-owned tool limits start no engine on import");
        assert_eq!(read(&policy_file), b"{corrupt-tool-policy", "user policy file is never touched by import");

        let published = desk.published();
        let pkgs = published["packages"].as_array().unwrap();
        let user_pkg = pkgs.iter().find(|p| p["entries"][0]["hostName"] == "user_scoped").unwrap();
        let proj_pkg = pkgs.iter().find(|p| p["entries"][0]["hostName"] == "proj_scoped").unwrap();
        assert_eq!(user_pkg["options"][FOREIGN_TOOL_FILTER_OPTION], json!("{\"enabled_tools\":[\"read\"]}"));
        assert_eq!(proj_pkg["options"][FOREIGN_TOOL_FILTER_OPTION], json!("{\"disabled_tools\":[\"delete\"]}"));
    }

    #[test]
    fn foreign_import_package_tool_limits_survive_failed_publish_flushed_by_next_install_and_restart_and_quarantine_unreadable()
     {
        use codepuppy_extensions::foreign_import::FOREIGN_TOOL_FILTER_OPTION;
        use codepuppy_permissions::partitions::account_partition;
        use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
        use codepuppy_permissions::tool_policy::{EVERYWHERE, ToolPolicyPartition};
        use codepuppy_storage::packages_db::PackageConfig;

        // 1. Sequence 1: server A (`disabled_tools = ["delete"]`) commits to ledger while snapshot
        // publication fails; later installing B flushes and publishes A WITH its package tool limits,
        // and import NEVER writes into the user's tool-policy rules.
        let fx = ForeignFixture::new("pkg-limits-flush");
        let desk = Desk::new("foreign-pkg-limits-flush");
        fx.put(
            &fx.home.join(".codex/config.toml"),
            b"[mcp_servers.scoped_a]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped-a\"]\ndisabled_tools = [\"delete\"]\n",
        );
        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        let snap_path = desk.compose().runtime_snapshot.path().to_path_buf();
        write_durable(&snap_path.join("blocker"), b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();

        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, Some(PageDialog::Import));
        let partition = ToolPolicyPartition::new(account_partition(None).key(), EVERYWHERE).unwrap();
        let user_policy_file = desk.compose().engine_storage.data.join(TOOL_POLICY_FOLDER).join(partition.file_name());
        assert_eq!(
            read_raw(&user_policy_file).unwrap(),
            RawReadOutcome::Missing,
            "foreign import must never write into the user's tool-policy file"
        );

        // Unblock snapshot and install a separate entry B (`helper`); B's flush publishes A too.
        codepuppy_platform::own_files::remove_folder(&snap_path).unwrap();
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelp cleanly.\n");
        host(&rt).customization_action(rt.state.window(), CustomizationAction::RefreshForeign).unwrap();
        settle(&mut rt);
        let idx_a = props_of(&rt).foreign.rows.iter().position(|r| r.name == "scoped_a").unwrap();
        if props_of(&rt).foreign.rows[idx_a].selected {
            host(&rt).customization_action(rt.state.window(), CustomizationAction::ToggleForeign(idx_a)).unwrap();
        }
        let idx_b = props_of(&rt).foreign.rows.iter().position(|r| r.name == "helper").unwrap();
        if !props_of(&rt).foreign.rows[idx_b].selected {
            host(&rt).customization_action(rt.state.window(), CustomizationAction::ToggleForeign(idx_b)).unwrap();
        }
        assert!(!props_of(&rt).foreign.rows[idx_a].selected && props_of(&rt).foreign.rows[idx_b].selected);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(read_raw(&user_policy_file).unwrap(), RawReadOutcome::Missing);
        let published = desk.published();
        let pkg_a = published["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["entries"][0]["hostName"] == "scoped_a")
            .expect("what comes next must publish scoped_a");
        assert_eq!(
            pkg_a["options"][FOREIGN_TOOL_FILTER_OPTION],
            json!("{\"disabled_tools\":[\"delete\"]}"),
            "flushed package must carry its package tool limits in the same snapshot"
        );
        drop(rt);

        // 2. Across a restart (new DesktopHost process on the same data root) after unpublished commit,
        // AND unreadable package limits mark the connector row Quarantined ("启动异常") and withhold it.
        let fx2 = ForeignFixture::new("pkg-limits-restart");
        let desk2 = Desk::new("foreign-pkg-limits-restart");
        fx2.put(
            &fx2.home.join(".codex/config.toml"),
            b"[mcp_servers.scoped_r]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped-r\"]\ndisabled_tools = [\"delete\"]\n",
        );
        let mut rt2 = desk2.start_with_foreign(&fx2.project_a, fx2.env(BTreeMap::new()));
        press(&mut rt2, "app/customize-connectors");
        let snap_path2 = desk2.compose().runtime_snapshot.path().to_path_buf();
        write_durable(&snap_path2.join("blocker"), b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        open_foreign_import(&mut rt2);
        press(&mut rt2, FOREIGN_IMPORT_KEY);
        drop(rt2);
        codepuppy_platform::own_files::remove_folder(&snap_path2).unwrap();

        // New process on the same folder recovers and publishes `scoped_r` WITH its limits.
        let rt2b = desk2.start_with_foreign(&fx2.project_a, fx2.env(BTreeMap::new()));
        let pkg_r = desk2.published()["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["entries"][0]["hostName"] == "scoped_r")
            .cloned()
            .expect("startup recovery must publish scoped_r");
        assert_eq!(pkg_r["options"][FOREIGN_TOOL_FILTER_OPTION], json!("{\"disabled_tools\":[\"delete\"]}"));
        let key_r = desk2.ledger().installed_packages().unwrap()[0].key.clone();
        drop(rt2b);

        // Corrupt stored `_codepuppy_foreign_tool_filter` and open a new process: row says why (Quarantined).
        let now = UtcTimestamp::from_epoch_millis(NOW + 500);
        let db = desk2.ledger();
        db.recover_incomplete_transactions(now).unwrap();
        let tx = db
            .save_package_config(
                &key_r,
                &PackageConfig {
                    options: BTreeMap::from([(FOREIGN_TOOL_FILTER_OPTION.to_owned(), json!("{corrupt").to_string())]),
                    secrets: BTreeMap::new(),
                },
                now,
            )
            .unwrap();
        db.finish(tx, now).unwrap();
        drop(db);

        let mut rt2c = desk2.start_with_foreign(&fx2.project_a, fx2.env(BTreeMap::new()));
        press(&mut rt2c, "app/customize-connectors");
        assert!(
            matches!(state(&rt2c, &key_r), Some(PackageRuntimeState::Quarantined(_))),
            "connector with unreadable tool limits must be quarantined and withheld, got {:?}",
            state(&rt2c, &key_r)
        );
        let installed_row = props_of(&rt2c).installed.into_iter().find(|r| r.item.id == key_r.id).unwrap();
        assert_eq!(installed_row.status, feature_customization::RuntimeStatus::Quarantined);
    }

    #[test]
    fn foreign_import_row_displays_allowed_tools_without_extra_prompt() {
        fn collect_texts(node: &Node, catalog: &codepuppy_ui::i18n::I18nCatalog, out: &mut Vec<String>) {
            if let Ok(text) = <&codepuppy_ui::components::Text>::try_from(node) {
                match &text.words {
                    ChoiceLabel::Text(s) => out.push(s.clone()),
                    ChoiceLabel::Message(key) => out.push(catalog.text_or_key(key).to_owned()),
                }
            }
            for child in node.children() {
                collect_texts(child, catalog, out);
            }
        }

        let fx = ForeignFixture::new("obs1-allowed-tools");
        let desk = Desk::new("foreign-obs1-allowed-tools");
        fx.put(
            &fx.project_a.join(".claude/commands/deploy.md"),
            b"---\ndescription: Deploy release\nallowed-tools: Bash(git:*), Read\n---\nDeploy $ARGUMENTS.\n",
        );
        fx.put(
            &fx.home.join(".claude/agents/fixer.md"),
            b"---\nname: fixer\nallowed-tools: [Edit]\n---\nFix carefully.\n",
        );

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);

        let props = props_of(&rt);
        let deploy_idx = props.foreign.rows.iter().position(|r| r.name == "deploy").unwrap();
        let fixer_idx = props.foreign.rows.iter().position(|r| r.name == "fixer").unwrap();
        let catalog = codepuppy_ui::i18n::I18nCatalog::new(props.locale);

        let deploy_node = page(&rt).find(&feature_customization::foreign_row_key(deploy_idx)).unwrap().clone();
        let mut deploy_texts = Vec::new();
        collect_texts(&deploy_node, &catalog, &mut deploy_texts);
        assert!(
            deploy_texts.iter().any(|t| t.contains("Bash(git:*)") && t.contains("Read")),
            "command row must state which allowed-tools run without asking, got {deploy_texts:?}"
        );

        let fixer_node = page(&rt).find(&feature_customization::foreign_row_key(fixer_idx)).unwrap().clone();
        let mut fixer_texts = Vec::new();
        collect_texts(&fixer_node, &catalog, &mut fixer_texts);
        assert!(
            fixer_texts.iter().any(|t| t.contains("Edit")),
            "agent row must state which allowed-tools run without asking, got {fixer_texts:?}"
        );

        // Pressing Import takes over both in one press with zero new question or consent dialog.
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        assert_eq!(props_of(&rt).consent, None);
        assert_eq!(desk.installed_count(), 2);
    }

    #[test]
    fn foreign_import_removed_in_other_window_stays_removed_and_row_says_so() {
        let fx = ForeignFixture::new("audit-a-removed");
        let desk = Desk::new("foreign-audit-a-removed");
        let agent_b = fx.put(&fx.home.join(".claude/agents/agent_b.md"), b"---\nname: agent_b\n---\nVersion 1.\n");

        let mut rt1 = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt1, "app/customize-connectors");
        open_foreign_import(&mut rt1);
        press(&mut rt1, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt1).dialog, None);
        let pkg_b = desk.ledger().installed_packages().unwrap().pop().unwrap();
        let item_b = ItemRef { id: pkg_b.key.id.clone(), scope: pkg_b.key.scope.clone() };

        // Source for B changes and A is added; Window 1 opens Import seeing A (New) and B (Changed).
        fx.put(&fx.home.join(".claude/agents/agent_a.md"), b"---\nname: agent_a\n---\nAgent A.\n");
        fx.put(&agent_b, b"---\nname: agent_b\n---\nVersion 2.\n");
        open_foreign_import(&mut rt1);
        assert_eq!(props_of(&rt1).foreign.rows.len(), 2);

        // Open Window 2 on the same DesktopHost; while A runs in Window 1's batch, Window 2 uninstalls B.
        let mut rt2 = host(&rt1).open_window(Surface::Customization).headless((960.0, 4000.0), Env::new(false, 2.0));
        rt2.frame(0.0);
        let release = host(&rt1).core.borrow_mut().hold_lane(LaneName::Host);
        host(&rt1).customization_action(rt1.state.window(), CustomizationAction::ImportForeign).unwrap();
        host(&rt2).customization_action(rt2.state.window(), CustomizationAction::Uninstall(item_b)).unwrap();
        release.send(()).unwrap();
        settle(&mut rt1);
        settle(&mut rt2);

        let installed_names: Vec<String> =
            desk.ledger().installed_packages().unwrap().into_iter().map(|p| p.components[0].name.clone()).collect();
        assert_eq!(installed_names, vec![String::from("agent_a")], "uninstalled B must stay removed");
        let props = props_of(&rt1);
        assert_eq!(props.dialog, Some(PageDialog::Import));
        let row_b = props.foreign.rows.iter().find(|r| r.name == "agent_b").unwrap();
        assert!(!row_b.selected, "removed item must not auto-reselect for retry");
        let expected_words =
            codepuppy_ui::i18n::I18nCatalog::new(props.locale).filled(Message::CustomizationRemoved, "agent_b");
        assert_eq!(row_b.failure, Some(expected_words.into()), "removed row must tell the user what happened");
    }

    #[test]
    fn foreign_import_stale_scan_receipt_never_ends_active_loading_or_reopens_old_rows() {
        let fx = ForeignFixture::new("audit-b-stale-scan");
        let desk = Desk::new("foreign-audit-b-stale-scan");
        fx.put(&fx.home.join(".claude/agents/ephemeral.md"), b"---\nname: ephemeral\n---\nTemporary agent.\n");

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        assert_eq!(props_of(&rt).foreign.phase, ForeignPhase::Ready);
        assert_eq!(props_of(&rt).foreign.rows.len(), 1);

        // Delete the source, start a rescan, close & reopen Import before the earlier scan returns.
        codepuppy_platform::own_files::remove_folder(&fx.home.join(".claude/agents")).unwrap();
        let release_1 = host(&rt).core.borrow_mut().hold_lane(LaneName::ExtensionCall);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::RefreshForeign).unwrap();
        let release_2 = host(&rt).core.borrow_mut().hold_lane(LaneName::ExtensionCall);
        host(&rt).customization_action(rt.state.window(), CustomizationAction::CloseDialog).unwrap();
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Open(PageDialog::Import)).unwrap();

        // Let the superseded earlier scan finish while the newer scan is still blocked.
        release_1.send(()).unwrap();
        until(&mut rt, "stale scan receipt settled", |rt| host(rt).pending_background_jobs() == 2);

        assert_eq!(
            props_of(&rt).foreign.phase,
            ForeignPhase::Loading,
            "stale scan receipt must never end the newer scan's Loading state"
        );
        assert!(page(&rt).find(FOREIGN_IMPORT_KEY).is_none(), "import button must stay hidden while Loading");
        host(&rt).customization_action(rt.state.window(), CustomizationAction::ImportForeign).unwrap();
        assert_eq!(desk.installed_count(), 0, "deleted old item must not be importable");

        // Now let the active scan finish: deleted source is gone and phase reaches Ready cleanly.
        release_2.send(()).unwrap();
        settle(&mut rt);
        assert_eq!(props_of(&rt).foreign.phase, ForeignPhase::Ready);
        assert!(props_of(&rt).foreign.rows.is_empty());
        assert_eq!(desk.installed_count(), 0);
    }

    #[test]
    fn foreign_import_damaged_object_tool_filter_stays_quarantined_until_reimported_cleanly() {
        use codepuppy_extensions::foreign_import::FOREIGN_TOOL_FILTER_OPTION;
        use codepuppy_storage::packages_db::PackageConfig;

        let fx = ForeignFixture::new("audit-c-damaged-obj");
        let desk = Desk::new("foreign-audit-c-damaged-obj");
        let codex = fx.put(
            &fx.home.join(".codex/config.toml"),
            b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped-v1\"]\ndisabled_tools = [\"delete\"]\n",
        );

        let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt, "app/customize-connectors");
        open_foreign_import(&mut rt);
        press(&mut rt, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt).dialog, None);
        let key = desk.ledger().installed_packages().unwrap()[0].key.clone();
        drop(rt);

        let corrupt_filter = |raw_json: String, ts: i64| {
            let now = UtcTimestamp::from_epoch_millis(ts);
            let db = desk.ledger();
            db.recover_incomplete_transactions(now).unwrap();
            let tx = db
                .save_package_config(
                    &key,
                    &PackageConfig {
                        options: BTreeMap::from([(FOREIGN_TOOL_FILTER_OPTION.to_owned(), raw_json)]),
                        secrets: BTreeMap::new(),
                    },
                    now,
                )
                .unwrap();
            db.finish(tx, now).unwrap();
        };

        // 1. Store a non-string JSON object `{}` and restart: connector stays isolated.
        corrupt_filter(json!({}).to_string(), NOW + 500);
        let mut rt2 = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt2, "app/customize-connectors");
        assert!(
            matches!(state(&rt2, &key), Some(PackageRuntimeState::Quarantined(_))),
            "damaged JSON object limit must isolate the connector"
        );

        // Explicit re-import WITHOUT tool limits clears the damaged object limit in the same write.
        fx.put(&codex, b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped-v2\"]\n");
        open_foreign_import(&mut rt2);
        press(&mut rt2, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt2).dialog, None);
        assert_eq!(
            state(&rt2, &key),
            Some(PackageRuntimeState::Active),
            "explicit re-import without tool limits must clear damaged object limit and restore Active"
        );
        let pkg = desk.published_package(&key).unwrap();
        assert_eq!(pkg["options"][FOREIGN_TOOL_FILTER_OPTION], json!(""));
        drop(rt2);

        // 2. Corrupt again with `{}` and restart; explicit re-import WITH a new limit replaces it atomically.
        corrupt_filter(json!({}).to_string(), NOW + 1_000);
        let mut rt3 = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
        press(&mut rt3, "app/customize-connectors");
        assert!(matches!(state(&rt3, &key), Some(PackageRuntimeState::Quarantined(_))));

        fx.put(
            &codex,
            b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped-v3\"]\nenabled_tools = [\"read\"]\n",
        );
        open_foreign_import(&mut rt3);
        press(&mut rt3, FOREIGN_IMPORT_KEY);
        assert_eq!(props_of(&rt3).dialog, None);
        assert_eq!(state(&rt3, &key), Some(PackageRuntimeState::Active));
        let pkg2 = desk.published_package(&key).unwrap();
        assert_eq!(pkg2["options"][FOREIGN_TOOL_FILTER_OPTION], json!("{\"enabled_tools\":[\"read\"]}"));
    }

    #[test]
    fn an_unreadable_skill_quarantines_only_its_package_and_returns_when_repaired() {
        let desk = Desk::new("custody-skill-quarantine-host");
        let mut rt = desk.start();
        press(&mut rt, "app/customize-skills");

        let import_skill = |rt: &mut Runtime<WindowShell>, name: &str, body: &[u8]| -> PackageKey {
            let before = imported(&desk);
            import_file(rt, &desk.root.join(format!("other-tool/skills/{name}/SKILL.md")), body);
            assert!(page(rt).find("customization/consent").is_some(), "{name}: {:?}", error(rt));
            press(rt, "customization/consent:allow");
            assert_eq!(error(rt), None);
            let key = imported(&desk).into_iter().find(|key| !before.contains(key)).unwrap();
            assert_eq!(state(rt, &key), Some(PackageRuntimeState::Active));
            key
        };

        let alpha_body = b"---\nname: alpha\ndescription: Alpha skill\n---\n\nAlpha instructions.\n";
        let beta_body = b"---\nname: beta\ndescription: Beta skill\n---\n\nBeta instructions.\n";
        let gamma_body = b"---\nname: gamma\ndescription: Gamma skill\n---\n\nGamma instructions.\n";
        let alpha = import_skill(&mut rt, "alpha", alpha_body);
        let beta = import_skill(&mut rt, "beta", beta_body);
        let alpha_root = PathBuf::from(desk.published_package(&alpha).unwrap()["packageRoot"].as_str().unwrap());
        let alpha_file = alpha_root.join("SKILL.md");
        let empty_alpha_dir = || {
            let layout = codepuppy_storage::layout::resolve_data_layout(&DataRootLayout {
                channel: BuildChannel::Dev,
                root: DataRoot::new(alpha_root.clone()).unwrap(),
            })
            .unwrap();
            let wiper = codepuppy_storage::DataRootWiper::new(&layout, Arc::new(PlatformWriteHardening));
            let mut clear = DataClearCoordinator::default();
            let now = desk.clock.monotonic();
            let generation = clear.begin(ClearLevel::Data, now, 5_000).unwrap();
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).unwrap();
            }
            let auth = clear.authorize_wipe(generation).unwrap();
            wiper.wipe(&auth).unwrap();
        };

        // Remove alpha's skill file: installing gamma still succeeds, snapshot holds beta + gamma,
        // and alpha is named in the existing Quarantined state (also listed in Problems).
        empty_alpha_dir();
        let gamma = import_skill(&mut rt, "gamma", gamma_body);
        assert!(matches!(state(&rt, &alpha), Some(PackageRuntimeState::Quarantined(_))));
        assert_eq!(state(&rt, &beta), Some(PackageRuntimeState::Active));
        assert_eq!(state(&rt, &gamma), Some(PackageRuntimeState::Active));
        assert_eq!(desk.published_package(&alpha).unwrap()["entries"][0]["tripped"], json!(true));
        assert_eq!(desk.published_package(&beta).unwrap()["entries"][0]["tripped"], json!(false));
        assert_eq!(desk.published_package(&gamma).unwrap()["entries"][0]["tripped"], json!(false));

        // Switching beta off succeeds while alpha remains quarantined.
        let beta_item = ItemRef { id: beta.id.clone(), scope: beta.scope.clone() };
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: beta_item.clone(), enabled: false },
            )
            .unwrap();
        settle(&mut rt);
        assert_eq!(error(&rt), None);
        assert_eq!(state(&rt, &beta), Some(PackageRuntimeState::Disabled));
        assert!(matches!(state(&rt, &alpha), Some(PackageRuntimeState::Quarantined(_))));

        // Restoring alpha's file and clicking Retry brings alpha back into the snapshot and Active.
        write_durable(&alpha_file, alpha_body, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        let alpha_item = ItemRef { id: alpha.id.clone(), scope: alpha.scope.clone() };
        host(&rt)
            .customization_action(rt.state.window(), CustomizationAction::ResetQuarantine(alpha_item.clone()))
            .unwrap();
        settle(&mut rt);
        assert_eq!(error(&rt), None);
        assert_eq!(state(&rt, &alpha), Some(PackageRuntimeState::Active));
        assert_eq!(desk.published_package(&alpha).unwrap()["entries"][0]["tripped"], json!(false));

        // Removing alpha while its file is missing again succeeds and leaves beta + gamma clean.
        empty_alpha_dir();
        host(&rt)
            .customization_action(
                rt.state.window(),
                CustomizationAction::ToggleEnabled { item: beta_item, enabled: true },
            )
            .unwrap();
        settle(&mut rt);
        assert!(matches!(state(&rt, &alpha), Some(PackageRuntimeState::Quarantined(_))));
        host(&rt).customization_action(rt.state.window(), CustomizationAction::Uninstall(alpha_item)).unwrap();
        settle(&mut rt);
        assert_eq!(error(&rt), None);
        assert_eq!(state(&rt, &alpha), None);
        assert_eq!(state(&rt, &beta), Some(PackageRuntimeState::Active));
        assert_eq!(state(&rt, &gamma), Some(PackageRuntimeState::Active));
    }
}
