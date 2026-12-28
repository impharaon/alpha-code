//! What a clear does off the frame: it ends what runs, and carries out its [`ClearPass`] over the data root.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_engine::EngineConnectionHandle;
use codepuppy_platform::system::log_files::LogPort;
use codepuppy_platform::{EndState, RootOwnership, WalletOwner};
use codepuppy_storage::data_clear::{PassFact, PassStep};
use codepuppy_storage::{ClearGate, ClearWriterKind, DataWipeError};
use codepuppy_workspace::WipeAuthorization;

use super::{CLEAR_RECHECK, DesktopClearReceipt, QuiesceStep, StepEnded, WipeStep};
use crate::application::automation_wakes::ScheduledWakes;
use crate::application::extensions_host::ExtensionsLook;
use crate::application::models::StoredCustomProviders;
use crate::application::sidecar_answers::ShutAnswers;
use crate::application::*;
use crate::composition::PackagesLedger;
use crate::composition::engine::EngineDemand;
use crate::composition::managed_engine::end_engines_left_behind;
use crate::runtime::ResourceKind;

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
                let left_behind = self.ownership.as_ref().map_or(EndState::Ended, end_engines_left_behind);
                self.has_answered(until) && engine && left_behind == EndState::Ended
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
        if registry.is_dormant(ResourceKind::Engine) && engine.left_over() == EndState::Ended {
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

/// Carries out the pass of `step`, one thing after the other as it says, on the thread this is called on.
pub(super) fn run_wipe(step: WipeStep<Running>, root: &ClearedRoot, writes: &WriteGate) -> DesktopClearReceipt {
    std::thread::sleep(step.pause);
    root.diagnostics.frame().note_blocking();
    let WipeStep { ticket, mut pass, running, held, .. } = step;
    let (level, mut alone, mut leave, mut shown) = (pass.level(), None, None, None);
    while let Some(next) = pass.step() {
        let until = pass.until();
        let fact = match next {
            PassStep::EndSignIns | PassStep::LookForSignIns => PassFact::SignIns(root.extensions().end_sign_in()),
            PassStep::WaitForWrites => {
                drop(alone.take());
                PassFact::Went(writes.shut(until).is_some())
            }
            PassStep::SignOutOfConnectors => {
                PassFact::SignedOut(root.sign_out_of_connectors(running.engine.as_deref()))
            }
            PassStep::ShutWrites => {
                alone = writes.shut(until);
                PassFact::Went(alone.is_some())
            }
            PassStep::StopWriters => PassFact::Writing(running.end(level, until)),
            PassStep::TakeLeave => {
                let taken = leave.insert(held.lock().unwrap_or_else(PoisonError::into_inner));
                PassFact::Went(taken.is_some())
            }
            PassStep::ForgetAccount => PassFact::Went(
                leave.as_deref().and_then(Option::as_ref).is_some_and(|leave| root.forget_account(leave)),
            ),
            PassStep::ForgetDiscovery => {
                root.account.iter().for_each(|account| account.forget_discovery());
                PassFact::Went(true)
            }
            PassStep::CloseLedger => {
                root.reopen_ledger(root.packages.closed());
                PassFact::Went(true)
            }
            PassStep::CheckRoot => PassFact::Went(root.is_owned()),
            PassStep::EndGrants => {
                root.egress.iter().for_each(|egress| egress.reset());
                PassFact::Went(true)
            }
            PassStep::ClearWakes => PassFact::Went(root.wakes.as_ref().is_none_or(ScheduledWakes::clear)),
            PassStep::ForgetWallets => PassFact::Went(root.forget_wallets()),
            PassStep::ForgetConnectorKeys => {
                PassFact::Went(leave.as_deref().and_then(Option::as_ref).is_some_and(|leave| root.forget_keys(leave)))
            }
            PassStep::RemoveFiles => {
                let removed = leave.as_deref().and_then(Option::as_ref).ok_or(DataWipeError::NotAuthorized);
                let removed = removed.and_then(|leave| root.wiper.wipe_classified(leave)).map(|(report, _)| report);
                running.resume_log();
                PassFact::Removed(removed)
            }
            PassStep::ForgetKept => {
                crate::composition::local::clear_cached_shell_env();
                root.app_state.forget_pending();
                root.extensions().forget_skills();
                root.diagnostics.forget_unmasked();
                PassFact::Went(true)
            }
            PassStep::ReadAgain => {
                shown = Some(root.read_again(level));
                PassFact::Went(true)
            }
        };
        pass.report(fact, Instant::now());
    }
    DesktopClearReceipt { ticket, ended: StepEnded::Passed { end: pass.end(), shown } }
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
    /// `None` when no engine ever kept a sign-in here.
    fn sign_out_of_connectors(&self, engine: Option<&LazyEngine>) -> Option<bool> {
        if !self.wiper.holds_engine_database()? {
            return Some(false);
        }
        let forgotten = engine.and_then(|engine| {
            engine.on_connection(EngineDemand::user("settings.clear"), EngineConnectionHandle::forget_sign_ins)
        });
        Some(matches!(forgotten, Some(Ok(true))))
    }

    fn forget_account(&self, authorization: &WipeAuthorization) -> bool {
        let forget = |slot| self.wiper.wipe_credential(authorization, slot);
        self.account.as_ref().is_some_and(|account| account.forget_all_credentials_by(forget).persisted.is_ok())
    }

    fn forget_keys(&self, authorization: &WipeAuthorization) -> bool {
        // A clear that lost sight of the data root left it closed.
        if self.extensions().is_unreadable() {
            self.reopen_ledger(self.packages.open());
        }
        let forgotten = self.extensions().forget_credentials(self.clock.now_utc()).is_ok();
        self.wiper.wipe_package_keys(authorization).is_ok() && forgotten
    }

    fn extensions(&self) -> MutexGuard<'_, ExtensionsHost> {
        self.extensions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reopen_ledger(&self, ledger: PackagesLedger) -> ExtensionsLook {
        let (snapshot, generation) = (self.runtime_snapshot.clone(), self.fence.engine_generation);
        let mut opened = ExtensionsHost::open(ledger, snapshot, generation, self.clock.as_ref());
        let mut host = self.extensions();
        opened.take_over(&mut host);
        *host = opened;
        host.look()
    }

    fn forget_wallets(&self) -> bool {
        let Some(sink) = &self.web_surfaces else { return true };
        if let Some(epoch) = self.account.as_ref().map(|account| account.snapshot().epoch) {
            sink.account_epoch_changed(epoch, WalletOwner::Nobody);
        }
        sink.wipe_ended_epochs().failures.is_empty()
    }

    /// Whether the directory at the path of the data root is the one this process claimed. One that is gone is no
    /// other. The wiper looks again at the handle it opens.
    fn is_owned(&self) -> bool {
        let root = self.wiper.root();
        self.ownership.as_ref().is_none_or(|owner| owner.is_of(root)) || self.wiper.is_root_gone()
    }

    fn read_again(&self, level: ClearLevel) -> Shown {
        match level {
            ClearLevel::Data => Shown::Everything(self.read()),
            ClearLevel::Credentials => Shown::Extensions(Box::new(self.extensions().look())),
        }
    }

    fn read(&self) -> Box<ClearedDomains> {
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
