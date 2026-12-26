//! What a clear does off the frame: it ends what runs, and it empties the data root and reads it again.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_engine::EngineConnectionHandle;
use codepuppy_platform::{RootOwnership, WalletOwner};
use codepuppy_workspace::{ClearAbortReason, WipeAuthorization};

use super::{CLEAR_RECHECK, CLEAR_WITHIN, ClearReceipt, ClearTicket, StepEnded, Wipe};
use crate::application::automation_wakes::ScheduledWakes;
use crate::application::extensions_host::ExtensionsLook;
use crate::application::models::StoredCustomProviders;
use crate::application::sidecar_answers::ShutAnswers;
use crate::application::*;
use crate::composition::PackagesLedger;
use crate::composition::engine::EngineDemand;
use crate::composition::managed_engine::end_engines_left_behind;
use crate::runtime::{ResourceKind, Shut};

/// What still runs as a clear begins and could write to the data root.
#[derive(Default)]
pub(super) struct Running {
    pub(super) engine: Option<Arc<LazyEngine>>,
    /// The engines a process that died left on the data root are ended through it.
    pub(super) ownership: Option<RootOwnership>,
    /// Only a data clear ends the terminals; signing out leaves the user's shells alone.
    pub(super) pty: Option<Arc<dyn PtySupervisor>>,
    /// Keeps the questions of engines out until a data clear ended, whichever way. What an engine asked
    /// before that is still answered, and the answer may write.
    pub(super) answers: Option<ShutAnswers>,
    /// In-flight runtime downloads under the data root; stopped and waited for before wiping.
    pub(super) runtimes: Option<Arc<codepuppy_settings::runtimes::Runtimes>>,
    /// Data root path for waiting on background writers (`pinned-file`, `login-shell`).
    pub(super) root_writes: Option<PathBuf>,
}

impl Running {
    /// Ends the engines, terminals, answers, runtime fetches and background data-root writers and waits for
    /// their end until `until`. An engine an earlier process left has the time every engine has to end. Returns
    /// whether none is left. Off the frame only.
    pub(super) fn end(&self, until: Instant) -> bool {
        let engines = self.engine.as_ref().is_none_or(|engine| engine_ended(engine, until));
        let left_behind = self.ownership.as_ref().is_none_or(end_engines_left_behind);
        let terminals = self.pty.as_ref().is_none_or(|pty| pty.shutdown(until) == 0);
        let answers = self.answers.as_ref().is_none_or(|answers| answers.drained(until));
        let runtimes = self.runtimes.as_ref().is_none_or(|runtimes| runtimes.stop_and_wait(until));
        let writers =
            self.root_writes.as_deref().is_none_or(|root| crate::composition::local::wait_root_writes(root, until));
        engines && left_behind && terminals && answers && runtimes && writers
    }

    /// The turns ended with their engines and hold nothing any more, and no answer of theirs may write.
    pub(super) fn ended(&self) {
        if let Some(engine) = &self.engine {
            engine.running_turns().iter().for_each(|session| engine.work_settled(session));
        }
        if let Some(answers) = &self.answers {
            answers.data_root_emptied();
        }
    }
}

/// Stops the engine of this host, whatever holds it, and waits for its end until `until`. Its key
/// stays, so the next request starts a new one. Off the frame only.
fn engine_ended(engine: &LazyEngine, until: Instant) -> bool {
    let registry = engine.registry();
    loop {
        registry.tick();
        if let Ok(key) = engine.key(EnginePurpose::Interactive)
            && let Some(running) = registry.view(&key)
        {
            registry.retire(&key, running.generation);
        }
        if registry.is_dormant(ResourceKind::Engine) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(CLEAR_RECHECK);
    }
}

/// Ends what runs, after `pause`.
pub(super) struct Quiesce {
    pub(super) ticket: ClearTicket,
    pub(super) running: Arc<Running>,
    pub(super) until: Instant,
    pub(super) pause: Duration,
}

impl Quiesce {
    pub(super) fn run(self) -> ClearReceipt {
        std::thread::sleep(self.pause);
        ClearReceipt { ticket: self.ticket, ended: StepEnded::Quiesced { quiet: self.running.end(self.until) } }
    }
}

/// Forgets the credentials of `account`, and for a data clear also what its sign-in announced. Whether the
/// credentials went.
pub(super) fn forget_account(account: &AccountService, level: ClearLevel) -> bool {
    let is_gone = account.forget_all_credentials().persisted.is_ok();
    if level == ClearLevel::Data {
        // Nothing the account before still brings is taken any more.
        account.forget_discovery();
    }
    is_gone
}

impl Wipe {
    /// Ends what was started since, forgets the credentials of the account and, for a data clear, empties
    /// `root`; a clear of nothing else takes those of the connectors and of the wallet pages with them. Whoever
    /// signed in beside an earlier wipe of this clear is forgotten with the rest. Nothing goes while something
    /// still runs, and nothing is written behind `writes` before this is over.
    pub(super) fn run(self, root: &ClearedRoot, writes: &WriteGate) -> ClearReceipt {
        std::thread::sleep(self.pause);
        let is_data = self.level == ClearLevel::Data;
        let (signed_out, until, alone, quiet) =
            if is_data { (None, self.until, writes.shut(self.until), true) } else { self.sign_out(root, writes) };
        let runs = if !quiet {
            Some(ClearSubsystem::EngineSidecars)
        } else if alone.is_none() {
            Some(ClearSubsystem::BackgroundWriters)
        } else {
            (!self.running.end(until)).then_some(ClearSubsystem::EngineSidecars)
        };
        if let Some(subsystem) = runs {
            let ended = if signed_out.is_some() {
                let extensions = root.look();
                let kept = Forgotten { account: false, connectors: false, wallets: false, extensions };
                StepEnded::Forgotten(Box::new(kept))
            } else {
                StepEnded::Kept { subsystem, domains: self.again.then(|| root.read()) }
            };
            return ClearReceipt { ticket: self.ticket, ended };
        }
        let credentials_gone = root.account.as_ref().is_some_and(|account| forget_account(account, self.level));
        let ended = match self.held.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            Some(leave) if is_data => {
                // The ledger is a database this host holds open; nothing of it may be written back.
                root.reopen_ledger(root.packages.unopened());
                StepEnded::Wiped { credentials_gone, emptied: root.empty(leave) }
            }
            leave => StepEnded::Forgotten(Box::new(Forgotten {
                account: credentials_gone,
                connectors: leave.is_some_and(|leave| root.forget_keys(leave)) && signed_out.unwrap_or(true),
                wallets: root.forget_wallets(),
                extensions: root.look(),
            })),
        };
        ClearReceipt { ticket: self.ticket, ended }
    }

    /// Has the engine remove the sign-ins of the connectors and lets nobody write behind that: whether none is left
    /// ([`ClearedRoot::sign_out_of_connectors`]), how long the rest has, and nobody else when nobody writes any more.
    /// The user can still ask for another sign-in meanwhile, which the engine may keep after it answered; then all of
    /// it is done again, and what is not over in time counts as left.
    fn sign_out<'gate>(
        &self,
        root: &ClearedRoot,
        writes: &'gate WriteGate,
    ) -> (Option<bool>, Instant, Option<Shut<'gate>>, bool) {
        let (last_try, mut until, mut is_gone) = (Instant::now() + CLEAR_WITHIN, self.until, None);
        loop {
            let turn = root.end_sign_in();
            // It may be answered as it ends, so it is over before the engine is asked what it keeps.
            if writes.shut(until).is_none() {
                return (is_gone, until, None, true);
            }
            // An engine starts for whoever is signed in, so before that account goes, and while the gate is open: it
            // may wait for what goes through there.
            is_gone = root.sign_out_of_connectors(self.running.engine.as_deref());
            if is_gone.is_some() {
                until = Instant::now() + CLEAR_WITHIN;
            }
            // Wait for the engine to stop before shutting WriteGate so quitting during a credentials clear
            // never starves user text writes on LaneName::Host.
            if !self.running.end(until) {
                return (is_gone, until, None, false);
            }
            root.end_sign_in();
            let alone = writes.shut(until);
            let is_last = root.end_sign_in() <= turn + 2;
            if is_last || alone.is_none() {
                return (is_gone, until, alone, true);
            }
            if Instant::now() >= last_try {
                return (Some(false), until, alone, true);
            }
        }
    }
}

/// What became of the credentials that were to go and nothing else.
pub(super) struct Forgotten {
    /// Those of the account went.
    pub(super) account: bool,
    /// The keys and the sign-ins of the connectors did.
    pub(super) connectors: bool,
    /// What the pages of the wallet stored with the system did.
    pub(super) wallets: bool,
    /// The installed packages as they are now.
    pub(super) extensions: ExtensionsLook,
}

impl Forgotten {
    /// What a window says is still there, if anything is.
    pub(super) const fn stays(&self) -> Option<Message> {
        match (self.account, self.connectors, self.wallets) {
            (true, true, true) => None,
            (true, false, true) => Some(Message::SettingsClearConnectorsStay),
            (true, true, false) => Some(Message::SettingsClearWalletStays),
            (true, false, false) => Some(Message::SettingsClearConnectorsAndWalletStay),
            (false, _, true) => Some(Message::SettingsClearCredentialsStay),
            (false, _, false) => Some(Message::SettingsClearCredentialsAndWalletStay),
        }
    }
}

/// Every domain of an emptied data root as it was read right after, for the host to take into use
/// without reading anything itself. What windows and lanes share (the settings, the cloud runs, the
/// ledgers) was read again in place.
pub(super) struct ClearedDomains {
    pub(super) engine: Result<EngineModelsSnapshot, CatalogError>,
    pub(super) custom: StoredCustomProviders,
    pub(super) approvals: ApprovalDesk,
    pub(super) extensions: ExtensionsLook,
    pub(super) automation: AutomationView,
}

/// What stayed behind after an attempted data clear, one flag per independent part so no failure hides another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LeftBehind {
    pub(super) files: bool,
    pub(super) account: bool,
    pub(super) wallets: bool,
    pub(super) wakes: bool,
}

impl LeftBehind {
    /// Abort reason for the clear coordinator: `WakesLeft` holds only when data, credentials and wallets all went.
    pub(super) const fn reason(self) -> Result<(), ClearAbortReason> {
        match (self.files, self.account, self.wallets, self.wakes) {
            (false, false, false, false) => Ok(()),
            (false, false, false, true) => Err(ClearAbortReason::WakesLeft),
            _ => Err(ClearAbortReason::WipeFailed),
        }
    }

    /// Exact copy for what stayed behind when the catalog has a dedicated message.
    pub(super) const fn stays(self) -> Option<Message> {
        match (self.files, self.account, self.wallets, self.wakes) {
            (false, false, false, false) => None,
            (false, false, false, true) => Some(Message::SettingsClearWakesLeft),
            (false, true, false, false) => Some(Message::SettingsClearCredentialsStay),
            (false, false, true, false) => Some(Message::SettingsClearWalletStays),
            (false, true, true, false) => Some(Message::SettingsClearCredentialsAndWalletStay),
            _ => None,
        }
    }
}

/// What became of the data root a clear emptied.
pub(super) struct Emptied {
    /// Whether the data root files went.
    pub(super) files_gone: bool,
    /// Whether what wallet pages stored with the system went.
    pub(super) wallets_gone: bool,
    /// Whether the scheduled system wakes went.
    pub(super) wakes_gone: bool,
    pub(super) domains: Box<ClearedDomains>,
}

/// The data root as a clear empties it and reads it again, on any thread but the one that draws.
pub(super) struct ClearedRoot {
    pub(super) wiper: DataRootWiper,
    pub(super) app_state: AppStateFileStore,
    /// What engines keep there, once one ran.
    pub(super) engine_database: PathBuf,
    pub(super) settings: Arc<DesktopSettings>,
    pub(super) registration: Arc<dyn RegistrationSource>,
    pub(super) custom: codepuppy_storage::CustomProvidersFileStore,
    /// The identity the new approval desk starts under.
    pub(super) fence: EpochFence,
    pub(super) journal: ApprovalDecisionJournalStore,
    pub(super) egress: Option<Arc<EngineEgress>>,
    pub(super) account: Option<Arc<AccountService>>,
    /// What the pages of the wallet left with the system, outside the data root.
    pub(super) web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    pub(super) extensions: Arc<Mutex<ExtensionsHost>>,
    pub(super) packages: PackagesLedgerSource,
    pub(super) runtime_snapshot: ExtensionRuntimeSnapshotStore,
    pub(super) automations: Arc<Mutex<AutomationHost>>,
    /// The jobs the system starts the application by.
    pub(super) wakes: Option<ScheduledWakes>,
    pub(super) cloud: Arc<CloudHost>,
    pub(super) clock: Arc<dyn ClockPort>,
    pub(super) diagnostics: Arc<RuntimeDiagnostics>,
}

impl ClearedRoot {
    /// Has `engine` remove the sign-ins it keeps with the services of connectors, which nobody else can. It is
    /// started for that if it does not run. Whether none is left; `None` when no engine ever ran on this data
    /// root and there was nothing to remove. Waits for the engine, so off the frame only.
    pub(super) fn sign_out_of_connectors(&self, engine: Option<&LazyEngine>) -> Option<bool> {
        if !self.engine_database.exists() {
            return None;
        }
        let forgotten = engine.and_then(|engine| {
            engine.on_connection(EngineDemand::user("settings.clear"), EngineConnectionHandle::forget_sign_ins)
        });
        Some(matches!(forgotten, Some(Ok(true))))
    }

    /// Ends the sign-in with the service of a connector that waits for the user, as cancelled. Returns its number:
    /// the user asked for none in between when the next one follows it.
    fn end_sign_in(&self) -> u64 {
        self.extensions().end_sign_in()
    }

    /// Removes the keys of the installed packages, and what the ledger knows of the sign-ins of their connectors.
    /// Whether all of it went.
    pub(super) fn forget_keys(&self, authorization: &WipeAuthorization) -> bool {
        self.diagnostics.frame().note_blocking();
        let forgotten = self.extensions().forget_credentials(self.clock.now_utc()).is_ok();
        // Also those of a ledger that cannot be read.
        self.wiper.wipe_package_keys(authorization).is_ok() && forgotten
    }

    /// The installed packages as they are now.
    pub(super) fn look(&self) -> ExtensionsLook {
        self.extensions().look()
    }

    fn extensions(&self) -> MutexGuard<'_, ExtensionsHost> {
        self.extensions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the extensions host over `ledger` in place of the one in use, whose ledger closes.
    pub(super) fn reopen_ledger(&self, ledger: PackagesLedger) -> ExtensionsLook {
        self.diagnostics.frame().note_blocking();
        let (snapshot, generation) = (self.runtime_snapshot.clone(), self.fence.engine_generation);
        let mut opened = ExtensionsHost::open(ledger, snapshot, generation, self.clock.as_ref());
        let mut host = self.extensions();
        opened.take_over(&mut host);
        *host = opened;
        host.look()
    }

    /// Ends the wallet of whoever was signed in and has what its pages stored with the system removed, which the
    /// data root still names. Whether nothing is left. The account was forgotten before.
    pub(super) fn forget_wallets(&self) -> bool {
        let Some(sink) = &self.web_surfaces else { return true };
        if let Some(epoch) = self.account.as_ref().map(|account| account.snapshot().epoch) {
            sink.account_epoch_changed(epoch, WalletOwner::Nobody);
        }
        sink.wipe_ended_epochs().failures.is_empty()
    }

    /// Removes everything `authorization` allows and reads every domain from what is there then. The account
    /// was forgotten and the extensions ledger closed before.
    pub(super) fn empty(&self, authorization: &WipeAuthorization) -> Emptied {
        self.diagnostics.frame().note_blocking();
        crate::composition::local::cancel_root_writes(self.wiper.root());
        if let Some(egress) = &self.egress {
            egress.reset();
        }
        // First what would start the application again: should this process end in between, the next start
        // registers it for what is still there.
        let wakes_gone = self.wakes.as_ref().is_none_or(ScheduledWakes::clear);
        let wallets_gone = self.forget_wallets();
        let files_gone = self.diagnostics.while_nothing_is_written(|| self.wiper.wipe(authorization)).is_ok();
        self.app_state.forget_pending();
        Emptied { files_gone, wallets_gone, wakes_gone, domains: self.read() }
    }

    /// Reads every domain from what is there now.
    pub(super) fn read(&self) -> Box<ClearedDomains> {
        self.diagnostics.frame().note_blocking();
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        self.settings.reload().ok();
        let mut approvals = ApprovalDesk::new(self.fence.clone(), Some(self.journal.clone()));
        if let Some(desk) = self.egress.as_ref().and_then(|egress| egress.desk()) {
            approvals.serve_egress(desk);
        }
        let automation = {
            let mut host = self.automations.lock().unwrap_or_else(PoisonError::into_inner);
            host.reload();
            host.view()
        };
        self.cloud.reset();
        Box::new(ClearedDomains {
            engine: self.registration.snapshot(),
            custom: self.custom.read_document(),
            approvals,
            extensions: self.reopen_ledger(self.packages.open()),
            automation,
        })
    }
}
