//! What a clear does off the frame: it ends what runs, and it empties the data root and reads it again.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_engine::EngineConnectionHandle;
use codepuppy_platform::system::log_files::LogPort;
use codepuppy_platform::{RootOwnership, WalletOwner};
use codepuppy_storage::{ClearGate, ClearWriterKind, DataWipeError};
use codepuppy_workspace::WipeAuthorization;

use super::{
    CLEAR_RECHECK, CLEAR_WITHIN, DesktopClearReceipt, EmptiedOutcome, ForgottenOutcome, QuiesceStep, StepEnded,
    WipeStep,
};
use crate::application::automation_wakes::ScheduledWakes;
use crate::application::extensions_host::ExtensionsLook;
use crate::application::models::StoredCustomProviders;
use crate::application::sidecar_answers::ShutAnswers;
use crate::application::*;
use crate::composition::PackagesLedger;
use crate::composition::engine::EngineDemand;
use crate::composition::managed_engine::end_engines_left_behind;
use crate::runtime::{ResourceKind, Shut};

/// What runs as a clear begins and could write to the data root.
pub(in crate::application) struct Running {
    pub(super) engine: Option<Arc<LazyEngine>>,
    pub(super) ownership: Option<RootOwnership>,
    pub(super) pty: Option<Arc<dyn PtySupervisor>>,
    /// Shut for as long as this lives, by a clear that empties the data root.
    pub(super) answers: Option<ShutAnswers>,
    pub(super) runtimes: Option<Arc<codepuppy_settings::runtimes::Runtimes>>,
    pub(super) gate: Arc<ClearGate>,
    pub(super) log: Option<Arc<dyn LogPort>>,
    pub(super) log_held: AtomicBool,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.resume_log();
    }
}

impl Running {
    fn resume_log(&self) {
        if self.log_held.swap(false, Ordering::SeqCst)
            && let Some(log) = &self.log
        {
            log.go_on();
        }
    }

    /// Ends every writer of a clear of `level`, waiting until `until`. Returns those that still write; with none
    /// left, what the engine was at is settled. Off the frame only.
    pub(super) fn end(&self, level: ClearLevel, until: Instant) -> BTreeSet<ClearWriterKind> {
        let unstopped: BTreeSet<_> = ClearWriterKind::ended_by(level).filter(|kind| !self.ends(*kind, until)).collect();
        if unstopped.is_empty() {
            if let Some(engine) = &self.engine {
                engine.running_turns().iter().for_each(|session| engine.work_settled(session));
            }
            self.answers.iter().for_each(ShutAnswers::data_root_emptied);
        } else {
            self.resume_log();
        }
        unstopped
    }

    /// Ends `kind` and waits until `until`. Returns whether none of it writes any more.
    pub(super) fn ends(&self, kind: ClearWriterKind, until: Instant) -> bool {
        let left = || until.saturating_duration_since(Instant::now());
        let has_ended = match kind {
            ClearWriterKind::Engine => {
                let engine = self.engine.as_ref().is_none_or(|engine| engine_ended(engine, until));
                let left_behind = self.ownership.as_ref().is_none_or(end_engines_left_behind);
                self.has_answered(until) && engine && left_behind
            }
            ClearWriterKind::Terminal => self.pty.as_ref().is_none_or(|pty| pty.shutdown(until) == 0),
            ClearWriterKind::Download => self.runtimes.as_ref().is_none_or(|runtimes| runtimes.stop_and_wait(left())),
            ClearWriterKind::Log => {
                let is_held =
                    self.log_held.load(Ordering::SeqCst) || self.log.as_ref().is_none_or(|log| log.hold_within(left()));
                self.log_held.store(is_held, Ordering::SeqCst);
                is_held
            }
            ClearWriterKind::Shell | ClearWriterKind::Storage => true,
        };
        self.gate.has_ended(kind, until) && has_ended
    }

    /// Whether every question an engine asked this application is answered by `until`.
    pub(super) fn has_answered(&self, until: Instant) -> bool {
        self.answers.as_ref().is_none_or(|answers| answers.drained(until))
    }
}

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

pub(super) fn run_quiesce(step: QuiesceStep<Running>) -> DesktopClearReceipt {
    std::thread::sleep(step.pause);
    let unstopped = step.running.end(step.level, step.until);
    DesktopClearReceipt { ticket: step.ticket, ended: StepEnded::Quiesced { unstopped } }
}

/// Forgets the credentials of `account`, and for a data clear also what its sign-in announced.
fn forget_account(account: &AccountService, level: ClearLevel) -> bool {
    let is_gone = account.forget_all_credentials().persisted.is_ok();
    if level == ClearLevel::Data {
        account.forget_discovery();
    }
    is_gone
}

pub(super) fn run_wipe(step: WipeStep<Running>, root: &ClearedRoot, writes: &WriteGate) -> DesktopClearReceipt {
    std::thread::sleep(step.pause);
    let is_data = step.level == ClearLevel::Data;
    root.diagnostics.frame().note_blocking();
    let (signed_out, until, alone, mut unstopped) = if !step.signs_out && !is_data {
        (Some(false), step.until, writes.shut(step.until), BTreeSet::new())
    } else if is_data {
        (None, step.until, writes.shut(step.until), BTreeSet::new())
    } else {
        sign_out_connectors(&step, root, writes)
    };
    if alone.is_none() {
        unstopped.insert(ClearWriterKind::Storage);
    } else if unstopped.is_empty() {
        unstopped = step.running.end(step.level, until);
    }
    if !unstopped.is_empty() {
        let subsystem = if unstopped.contains(&ClearWriterKind::Storage) && unstopped.len() == 1 {
            ClearSubsystem::BackgroundWriters
        } else {
            ClearSubsystem::EngineSidecars
        };
        let ended = if signed_out.is_some() {
            let kept = ForgottenOutcome { account: false, connectors: false, wallets: false, shown: root.look() };
            StepEnded::Forgotten(Box::new(kept))
        } else {
            StepEnded::Kept { subsystem, unstopped, domains: step.again.then(|| root.read()) }
        };
        return DesktopClearReceipt { ticket: step.ticket, ended };
    }
    let credentials_gone = root.account.as_ref().is_some_and(|account| forget_account(account, step.level));
    let ended = match step.held.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        Some(leave) if is_data => {
            root.reopen_ledger(root.packages.unopened());
            let emptied = root.empty(leave, &step.running.log_held);
            StepEnded::Wiped { credentials_gone, emptied }
        }
        leave => StepEnded::Forgotten(Box::new(ForgottenOutcome {
            account: credentials_gone,
            connectors: leave.is_some_and(|leave| root.forget_keys(leave)) && signed_out.unwrap_or(true),
            wallets: root.forget_wallets(),
            shown: root.look(),
        })),
    };
    DesktopClearReceipt { ticket: step.ticket, ended }
}

fn sign_out_connectors<'gate>(
    step: &WipeStep<Running>,
    root: &ClearedRoot,
    writes: &'gate WriteGate,
) -> (Option<bool>, Instant, Option<Shut<'gate>>, BTreeSet<ClearWriterKind>) {
    let (last_try, mut until, mut is_gone) = (Instant::now() + CLEAR_WITHIN, step.until, None);
    loop {
        let turn = root.end_sign_in();
        if writes.shut(until).is_none() {
            return (is_gone, until, None, BTreeSet::from([ClearWriterKind::Storage]));
        }
        is_gone = root.sign_out_of_connectors(step.running.engine.as_deref());
        if is_gone.is_some() {
            until = Instant::now() + CLEAR_WITHIN;
        }
        let unstopped = step.running.end(step.level, until);
        if !unstopped.is_empty() {
            return (is_gone, until, None, unstopped);
        }
        root.end_sign_in();
        let alone = writes.shut(until);
        let is_last = root.end_sign_in() <= turn + 2;
        if is_last || alone.is_none() {
            let writers = if alone.is_none() { BTreeSet::from([ClearWriterKind::Storage]) } else { BTreeSet::new() };
            return (is_gone, until, alone, writers);
        }
        if Instant::now() >= last_try {
            return (Some(false), until, alone, BTreeSet::new());
        }
    }
}

/// What the windows show once a clear is over with the disk.
pub(in crate::application) enum Shown {
    Everything(Box<ClearedDomains>),
    Extensions(Box<ExtensionsLook>),
}

/// Every domain of an emptied data root as read right after.
pub(in crate::application) struct ClearedDomains {
    pub(super) engine: Result<EngineModelsSnapshot, CatalogError>,
    pub(super) custom: StoredCustomProviders,
    pub(super) approvals: ApprovalDesk,
    pub(super) extensions: ExtensionsLook,
    pub(super) automation: AutomationView,
}

/// The data root as a clear empties it and reads it again, on any thread but the one that draws.
pub(super) struct ClearedRoot {
    pub(super) wiper: DataRootWiper,
    pub(super) ownership: Option<RootOwnership>,
    pub(super) app_state: AppStateFileStore,
    pub(super) engine_database: PathBuf,
    pub(super) settings: Arc<DesktopSettings>,
    pub(super) registration: Arc<dyn RegistrationSource>,
    pub(super) custom: codepuppy_storage::CustomProvidersFileStore,
    pub(super) fence: EpochFence,
    pub(super) journal: ApprovalDecisionJournalStore,
    pub(super) egress: Option<Arc<EngineEgress>>,
    pub(super) account: Option<Arc<AccountService>>,
    pub(super) web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    pub(super) extensions: Arc<Mutex<ExtensionsHost>>,
    pub(super) packages: PackagesLedgerSource,
    pub(super) runtime_snapshot: ExtensionRuntimeSnapshotStore,
    pub(super) automations: Arc<Mutex<AutomationHost>>,
    pub(super) wakes: Option<ScheduledWakes>,
    pub(super) cloud: Arc<CloudHost>,
    pub(super) clock: Arc<dyn ClockPort>,
    pub(super) diagnostics: Arc<RuntimeDiagnostics>,
}

impl ClearedRoot {
    pub(super) fn sign_out_of_connectors(&self, engine: Option<&LazyEngine>) -> Option<bool> {
        if !self.engine_database.exists() {
            return None;
        }
        let forgotten = engine.and_then(|engine| {
            engine.on_connection(EngineDemand::user("settings.clear"), EngineConnectionHandle::forget_sign_ins)
        });
        Some(matches!(forgotten, Some(Ok(true))))
    }

    fn end_sign_in(&self) -> u64 {
        self.extensions().end_sign_in()
    }

    pub(super) fn forget_keys(&self, authorization: &WipeAuthorization) -> bool {
        self.diagnostics.frame().note_blocking();
        let forgotten = self.extensions().forget_credentials(self.clock.now_utc()).is_ok();
        self.wiper.wipe_package_keys(authorization).is_ok() && forgotten
    }

    pub(super) fn look(&self) -> Shown {
        Shown::Extensions(Box::new(self.extensions().look()))
    }

    fn extensions(&self) -> MutexGuard<'_, ExtensionsHost> {
        self.extensions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn reopen_ledger(&self, ledger: PackagesLedger) -> ExtensionsLook {
        self.diagnostics.frame().note_blocking();
        let (snapshot, generation) = (self.runtime_snapshot.clone(), self.fence.engine_generation);
        let mut opened = ExtensionsHost::open(ledger, snapshot, generation, self.clock.as_ref());
        let mut host = self.extensions();
        opened.take_over(&mut host);
        *host = opened;
        host.look()
    }

    pub(super) fn forget_wallets(&self) -> bool {
        let Some(sink) = &self.web_surfaces else { return true };
        if let Some(epoch) = self.account.as_ref().map(|account| account.snapshot().epoch) {
            sink.account_epoch_changed(epoch, WalletOwner::Nobody);
        }
        sink.wipe_ended_epochs().failures.is_empty()
    }

    /// Empties everything `authorization` allows after checking [`RootOwnership::is_of`] and
    /// wiping through the opened root handle. If another folder stands at the root path, nothing
    /// is deleted or created there.
    pub(super) fn empty(&self, authorization: &WipeAuthorization, log_held: &AtomicBool) -> EmptiedOutcome<Shown> {
        self.diagnostics.frame().note_blocking();
        if self.ownership.as_ref().is_some_and(|owner| !owner.is_of(self.wiper.root())) && self.wiper.root().exists() {
            return EmptiedOutcome {
                foreign_root: true,
                data_gone: false,
                connectors_gone: false,
                wallets_gone: false,
                wakes_gone: false,
                domains: None,
            };
        }
        if let Some(egress) = &self.egress {
            egress.reset();
        }
        // Clear scheduled wakes and system wallet partitions before emptying the root directory,
        // which still holds the partition list WebKit needs to locate them.
        let wakes_gone = self.wakes.as_ref().is_none_or(ScheduledWakes::clear);
        let wallets_gone = self.forget_wallets();
        let wipe_result = if log_held.load(Ordering::SeqCst) {
            let res = self.wiper.wipe_classified(authorization);
            if log_held.swap(false, Ordering::SeqCst)
                && let Some(log) = self.diagnostics.log()
            {
                log.go_on();
            }
            res
        } else {
            let held = self.diagnostics.log().is_some_and(|log| log.hold_within(Duration::from_secs(1)));
            let res = self.wiper.wipe_classified(authorization);
            if held && let Some(log) = self.diagnostics.log() {
                log.go_on();
            }
            res
        };
        let report = match wipe_result {
            Err(DataWipeError::ForeignRoot) => {
                return EmptiedOutcome {
                    foreign_root: true,
                    data_gone: false,
                    connectors_gone: false,
                    wallets_gone,
                    wakes_gone,
                    domains: None,
                };
            }
            Ok((report, _)) => report,
            Err(_) => codepuppy_storage::WipeReport { removed: 0, data_stayed: true, connectors_stayed: false },
        };
        crate::composition::local::clear_cached_shell_env();
        self.app_state.forget_pending();
        EmptiedOutcome {
            foreign_root: false,
            data_gone: !report.data_stayed,
            connectors_gone: !report.connectors_stayed,
            wallets_gone,
            wakes_gone,
            domains: Some(self.read()),
        }
    }

    pub(super) fn read(&self) -> Shown {
        self.diagnostics.frame().note_blocking();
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
        Shown::Everything(Box::new(ClearedDomains {
            engine: self.registration.snapshot(),
            custom: self.custom.read_document(),
            approvals,
            extensions: self.reopen_ledger(self.packages.open()),
            automation,
        }))
    }
}
