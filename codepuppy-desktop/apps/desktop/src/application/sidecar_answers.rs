//! Answers what a running engine asks its host: from the ledgers, the fences and the account the
//! host itself works with, on whichever thread asks.
//!
//! Nothing here waits for the host's own thread, which may be waiting for that very engine. What an
//! answer changed that a page shows is noted, and the host shows it at its next poll
//! ([`HostCore::show_answered`]).
//!
//! An engine is started by the host that answers it, so what is held of the parts an engine hangs on
//! is weak: a host that ended answers nothing any more.

use std::sync::Weak;
use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_automation::{CloudJobState, LinkedCloudJob};
use codepuppy_engine::sidecar_wire::{CloudCallReply, CloudCallRequest, ProjectConfigSections};
use codepuppy_engine::{HostReply, SidecarInbound};
use codepuppy_extensions::supervisor::{CrashReport, TripReason};

use super::approval_desk::{SidecarWrites, WriteFence};
use super::background::HostApply;
use super::cloud::{EngineCloudCall, JobNews};
use super::startup::ExtensionsRestore;
use super::*;

/// What the engine that asks was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskingEngine {
    pub generation: EngineGeneration,
    pub account_epoch: AccountEpoch,
    /// The fence it writes under; `None` where this system gives it none.
    pub fence: Option<WriteFence>,
}

/// What answers changed that the host has not shown yet.
#[derive(Default)]
pub(super) struct AnswerNotes {
    extensions: AtomicBool,
    automations: AtomicBool,
    account: AtomicBool,
}

/// The host's side of every question a running engine asks. Every clone answers alike.
#[derive(Clone)]
pub struct SidecarAnswers {
    extensions: Weak<Mutex<ExtensionsHost>>,
    restore: Arc<ExtensionsRestore>,
    automations: Weak<Mutex<AutomationHost>>,
    cloud: Arc<CloudHost>,
    writes: SidecarWrites,
    language: &'static str,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
    notes: Arc<AnswerNotes>,
}

impl SidecarAnswers {
    /// The answer to `asked`; `None` when it waits for none, is not this host's to answer or the
    /// host is gone. A cloud tool is answered once the cloud has.
    pub fn answer(&self, engine: &AskingEngine, asked: &SidecarInbound) -> Option<HostReply> {
        let fence = engine.fence.as_ref();
        Some(match asked {
            SidecarInbound::WriteProbe(probe) => HostReply::WriteProbe(self.writes.write_probe(probe, fence)),
            SidecarInbound::WriteScope(request) => HostReply::WriteScope(self.writes.write_scope(request, fence)),
            SidecarInbound::ProjectConfigView(request) => {
                // The host reads none of a project's own configuration, so it has no section to hand on.
                let sections = ProjectConfigSections::default();
                HostReply::ProjectConfigView(
                    self.extensions(|host| host.project_config_view(&request.directory, sections))?,
                )
            }
            SidecarInbound::HostCodeBegin(request) => {
                let at = self.clock.now_utc();
                let reply = self.extensions(|host| host.host_code_begin(engine.generation, request, at))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeBegin(reply)
            }
            SidecarInbound::HostCodeSettle(request) => {
                let clock = self.clock.as_ref();
                let reply = self.extensions(|host| host.host_code_settle(engine.generation, request, clock))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeSettle(reply)
            }
            SidecarInbound::HubView(request) => {
                HostReply::HubView(self.extensions(|host| host.hub_view(request, self.language))?)
            }
            SidecarInbound::HubStatus(request) => {
                HostReply::HubStatus(self.extensions(|host| host.hub_status(request, self.language))?)
            }
            SidecarInbound::HubInstallSubject(request) => {
                HostReply::HubInstallSubject(self.extensions(|host| host.hub_install_subject(request))?)
            }
            SidecarInbound::PackageSource(_) => {
                HostReply::PackageSource(self.extensions(|host| host.package_source())?)
            }
            SidecarInbound::CloudAccess => HostReply::CloudAccess(self.cloud.access(engine.account_epoch)),
            SidecarInbound::CloudCall(request) => HostReply::CloudCall(self.cloud_call(engine, request)),
            SidecarInbound::PinnedFile(_)
            | SidecarInbound::Ready(_)
            | SidecarInbound::Heartbeat(_)
            | SidecarInbound::FatalStartup(_)
            | SidecarInbound::UnattendedAck(_) => return None,
        })
    }

    /// The engine of `generation` ended without being asked to. What it had loaded of the packages
    /// may have brought it down, and one that keeps doing so is not loaded again.
    pub fn engine_broke(&self, generation: EngineGeneration, reason: TripReason) {
        let report = CrashReport { generation, attempt: None, reason };
        if self.extensions(|host| host.host_code_crashed(&report, self.clock.as_ref())).is_some() {
            self.notes.extensions.store(true, Ordering::SeqCst);
        }
    }

    /// Asks the extensions host, whose ledger a staged start may not have opened yet.
    fn extensions<T>(&self, ask: impl FnOnce(&mut ExtensionsHost) -> T) -> Option<T> {
        let host = self.extensions.upgrade()?;
        self.restore.run(&host);
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        Some(ask(&mut host))
    }

    fn cloud_call(&self, engine: &AskingEngine, request: &CloudCallRequest) -> CloudCallReply {
        let EngineCloudCall { reply, news, credentials_moved } = self.cloud.call(engine.account_epoch, request);
        if let Some(news) = news {
            // Recorded before the engine hears of it: a run whose turn ends right after still waits
            // for the job it started.
            self.record_job(&request.call.session_id, news);
        }
        if credentials_moved {
            self.notes.account.store(true, Ordering::SeqCst);
        }
        reply
    }

    fn record_job(&self, session: &str, news: JobNews) {
        let Some(host) = self.automations.upgrade() else { return };
        let (ids, clock) = (self.ids.as_ref(), self.clock.as_ref());
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        // What could not be written stays part of the state and is written with the next change.
        match news {
            JobNews::Accepted(job) => {
                let Ok(session) = SessionId::new(session) else { return };
                let job = LinkedCloudJob { job, state: CloudJobState::Queued, steps: None };
                host.record_cloud_job(&session, job, ids, clock).ok();
            }
            JobNews::Status(status) => {
                host.record_cloud_progress(&linked(&status), ids, clock).ok();
            }
        }
        self.notes.automations.store(true, Ordering::SeqCst);
    }
}

/// How far a cloud job is, as the automations keep it. The status names no steps.
pub(super) fn linked(status: &codepuppy_cloud::JobStatus) -> LinkedCloudJob {
    use codepuppy_cloud::JobPhase;
    let state = match status.phase {
        JobPhase::Queued => CloudJobState::Queued,
        JobPhase::Running => CloudJobState::Running,
        JobPhase::Blocked => CloudJobState::Blocked,
        JobPhase::Cancelling => CloudJobState::Cancelling,
        JobPhase::Completed => CloudJobState::Completed,
        JobPhase::Failed => CloudJobState::Failed,
        JobPhase::Cancelled => CloudJobState::Cancelled,
    };
    LinkedCloudJob { job: status.job.clone(), state, steps: None }
}

impl HostCore {
    fn sidecar_answers(&self) -> SidecarAnswers {
        SidecarAnswers {
            extensions: Arc::downgrade(&self.extensions.host),
            restore: Arc::clone(&self.extensions.restore),
            automations: Arc::downgrade(&self.automation.host),
            cloud: Arc::clone(&self.cloud),
            writes: SidecarWrites::new(Arc::clone(&self.approvals.protected)),
            language: customization::language(self.locale),
            ids: Arc::clone(&self.ids),
            clock: Arc::clone(&self.clock),
            notes: Arc::clone(&self.answered),
        }
    }

    /// Shows what engines were told since the last look. The ledgers are read on the host lane, in
    /// order with every other change of them. Returns whether anything changed already.
    pub(super) fn show_answered(&mut self) -> bool {
        let notes = Arc::clone(&self.answered);
        if notes.extensions.swap(false, Ordering::SeqCst) {
            let host = Arc::clone(&self.extensions.host);
            let queued = self.submit_lane_work(None, LaneName::Host, move || -> HostApply {
                let view = host.lock().unwrap_or_else(PoisonError::into_inner).view();
                Box::new(move |core, _, current| {
                    if current {
                        core.show_extensions(view);
                    }
                    None
                })
            });
            // A lane that is full is asked again.
            notes.extensions.fetch_or(queued.is_err(), Ordering::SeqCst);
        }
        if notes.automations.swap(false, Ordering::SeqCst) {
            notes.automations.fetch_or(!self.reread_automations(), Ordering::SeqCst);
        }
        let account = notes.account.swap(false, Ordering::SeqCst);
        if account {
            self.publish_account();
        }
        account
    }
}

impl DesktopHost {
    /// What answers the engines of this host, for the threads that serve them.
    pub fn sidecar_answers(&self) -> SidecarAnswers {
        self.core.borrow().sidecar_answers()
    }
}
