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
use crate::runtime::ResourceKind;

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
}

impl Running {
    /// Ends the engines and terminals and waits for their end, and for the last answer an engine was
    /// given, until `until`. An engine an earlier process left has the time every engine has to end. Returns
    /// whether none is left. Off the frame only.
    pub(super) fn end(&self, until: Instant) -> bool {
        let engines = self.engine.as_ref().is_none_or(|engine| engine_ended(engine, until));
        let left_behind = self.ownership.as_ref().is_none_or(end_engines_left_behind);
        let terminals = self.pty.as_ref().is_none_or(|pty| pty.shutdown(until) == 0);
        let answers = self.answers.as_ref().is_none_or(|answers| answers.drained(until));
        engines && left_behind && terminals && answers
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
    /// `root`; a clear of nothing else takes those of the connectors with them. Whoever signed in beside an
    /// earlier wipe of this clear is forgotten with the rest. Nothing goes while something still runs, and
    /// nothing is written behind `writes` before this is over.
    pub(super) fn run(self, root: &ClearedRoot, writes: &WriteGate) -> ClearReceipt {
        std::thread::sleep(self.pause);
        let is_data = self.level == ClearLevel::Data;
        // An engine starts for whoever is signed in, so before that account goes, and while the gate is open:
        // it may wait for what goes through there.
        let signed_out = if is_data { None } else { root.sign_out_of_connectors(self.running.engine.as_deref()) };
        let until = if signed_out.is_some() { Instant::now() + CLEAR_WITHIN } else { self.until };
        let alone = writes.shut(until);
        let runs = if alone.is_none() {
            Some(ClearSubsystem::BackgroundWriters)
        } else {
            (!self.running.end(until)).then_some(ClearSubsystem::EngineSidecars)
        };
        if let Some(subsystem) = runs {
            let ended = if signed_out.is_some() {
                let extensions = root.look();
                StepEnded::Forgotten(Box::new(Forgotten { account: false, connectors: false, extensions }))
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
                extensions: root.look(),
            })),
        };
        ClearReceipt { ticket: self.ticket, ended }
    }
}

/// What became of the credentials that were to go and nothing else.
pub(super) struct Forgotten {
    /// Those of the account went.
    pub(super) account: bool,
    /// The keys and the sign-ins of the connectors did.
    pub(super) connectors: bool,
    /// The installed packages as they are now.
    pub(super) extensions: ExtensionsLook,
}

impl Forgotten {
    /// What a window says is still there, if anything is.
    pub(super) const fn stays(&self) -> Option<Message> {
        match (self.account, self.connectors) {
            (true, true) => None,
            (true, false) => Some(Message::SettingsClearConnectorsStay),
            (false, _) => Some(Message::SettingsClearIncomplete),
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

/// What became of the data root a clear emptied.
pub(super) struct Emptied {
    /// Whether nothing is left in it, nor of it in the system.
    pub(super) removed: Result<(), ClearAbortReason>,
    pub(super) domains: Box<ClearedDomains>,
}

/// The data root as a clear empties it and reads it again, on any thread but the one that draws.
pub(super) struct ClearedRoot {
    pub(super) wiper: DataRootWiper,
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
    /// data root still names. Whether nothing is left.
    fn forget_wallets(&self) -> bool {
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
        if let Some(egress) = &self.egress {
            egress.reset();
        }
        // First what would start the application again: should this process end in between, the next start
        // registers it for what is still there.
        let wakes_gone = self.wakes.as_ref().is_none_or(ScheduledWakes::clear);
        let wallets_gone = self.forget_wallets();
        let removed = match self.diagnostics.while_nothing_is_written(|| self.wiper.wipe(authorization)) {
            Ok(_) if !wakes_gone => Err(ClearAbortReason::WakesLeft),
            Ok(_) if wallets_gone => Ok(()),
            _ => Err(ClearAbortReason::WipeFailed),
        };
        Emptied { removed, domains: self.read() }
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
