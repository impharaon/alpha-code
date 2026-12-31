//! What the page 诊断与恢复 does: the logs of this application go into one file the user can hand on, and the
//! engine is started anew.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::redaction::KnownPrivate;
use codepuppy_platform::system::files::{CopyPlace, Handed};
use codepuppy_platform::system::log_files::LogPort;
use codepuppy_platform::system::logs::{ExportedLogs, LogArchivePort, with_export_known};
use codepuppy_ui::I18nCatalog;

use super::*;
use crate::composition::engine::{EngineDemand, EngineHold};

/// How long an export waits for the last lines at most.
const WRITTEN_WITHIN: Duration = Duration::from_secs(2);

/// The logs of this application, and what hands them on.
#[derive(Clone)]
pub struct Logs {
    /// Takes what this run writes down.
    pub log: Arc<dyn LogPort>,
    pub archive: Arc<dyn LogArchivePort>,
    /// Where they are, each folder under its name in the archive.
    pub folders: Vec<(&'static str, PathBuf)>,
    /// Where the archive goes unless the user says otherwise.
    pub downloads: PathBuf,
}

/// Where an export of the logs is. How it ended is said while a window shows the settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LogsExport {
    #[default]
    Idle,
    Exporting,
    Done {
        place: PathBuf,
        /// The logs that are not in it, by their names in the archive.
        left_out: Vec<String>,
    },
    Failed {
        why: Message,
    },
}

/// Where a new start of the engine is, as the user asked for it. How it ended is said as with
/// [`LogsExport`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineRestart {
    #[default]
    Idle,
    Running,
    Done,
    Failed,
}

/// What the host keeps of it.
pub(in crate::application) struct Diagnosis {
    logs: Option<Logs>,
    export: LogsExport,
    restart: EngineRestart,
}

const RESTART: &str = "engine.restart";

impl Diagnosis {
    pub(super) const fn new(logs: Option<Logs>) -> Self {
        Self { logs, export: LogsExport::Idle, restart: EngineRestart::Idle }
    }

    pub(in crate::application) const fn export(&self) -> &LogsExport {
        &self.export
    }

    pub(in crate::application) const fn restart(&self) -> EngineRestart {
        self.restart
    }

    /// Where an archive goes unless the user says otherwise.
    pub(in crate::application) fn downloads(&self) -> Option<&Path> {
        self.logs.as_ref().map(|logs| logs.downloads.as_path())
    }
}

impl Own<'_, SystemScope> {
    /// How an export or a new start ended is said until the settings are left.
    pub(in crate::application) fn forget_outcomes(&mut self) {
        if self.windows().into_iter().any(|window| self.shows(window, Surface::Settings)) {
            return;
        }
        let Diagnosis { export, restart, .. } = &mut self.diagnosis;
        if matches!(export, LogsExport::Done { .. } | LogsExport::Failed { .. }) {
            *export = LogsExport::Idle;
        }
        if matches!(restart, EngineRestart::Done | EngineRestart::Failed) {
            *restart = EngineRestart::Idle;
        }
    }
}

const NOT_EXPORTED: HostError = HostError::OperationRefused(Message::LogsNotExported);
const FAILED: LogsExport = LogsExport::Failed { why: Message::LogsNotExported };

impl HostCore {
    /// Has the system ask in `window` where the logs go.
    pub(in crate::application) fn export_logs(&mut self, window: WindowId) -> Result<(), HostError> {
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        let logs = self.system.diagnosis.logs.as_ref().ok_or(NOT_EXPORTED)?;
        if self.system.diagnosis.export == LogsExport::Exporting {
            return Ok(());
        }
        let ask = SystemAsk::Place {
            wanted: Placed::Logs,
            title: I18nCatalog::new(locale).text(Message::CommandExportLogs).trim_end_matches(['…', '.']).to_owned(),
            directory: logs.downloads.clone(),
            name: format!("codepuppy-debug-{}.zip", stamp(&format_iso_utc(self.kernel.clock.now_utc()))),
        };
        self.windows.ask_system(window, ask);
        Ok(())
    }

    /// The user said in `window` where the logs go; `None` when they closed the dialog. The file is shown in its
    /// folder then.
    pub(super) fn logs_placed(
        &mut self,
        window: WindowId,
        place: Result<Option<PathBuf>, SystemFailure>,
    ) -> Result<(), HostError> {
        // The settings say it themselves.
        let is_said = self.windows.get(&window).is_some_and(|state| state.shows(Surface::Settings));
        let logs = self.system.diagnosis.logs.clone();
        let Some(Logs { log, archive, folders, .. }) = logs else { return Err(NOT_EXPORTED) };
        let (files, writes) = (self.system.files.clone(), Arc::clone(&self.kernel.writes));
        let to = match place {
            Ok(Some(to)) => CopyPlace::chosen_now(to),
            Ok(None) => return Ok(()),
            Err(_) => {
                self.system.diagnosis.export = FAILED;
                self.kernel.redraw();
                return if is_said { Ok(()) } else { Err(NOT_EXPORTED) };
            }
        };
        let about = self.about_this_run();
        let known = self.known_private_for_logs();
        let export = move || -> Settle<SystemScope> {
            // It is put together in the data root, which no clear empties meanwhile.
            let _writing = writes.enter(|_| {});
            log.settle(WRITTEN_WITHIN);
            let folders = folders.iter().map(|(name, folder)| (*name, folder.as_path())).collect::<Vec<_>>();
            let exported = with_export_known(known, || archive.export(&folders, &about, &to));
            if let (Ok(_), Some(files)) = (&exported, files) {
                files.reveal(Handed::Own(to.path())).ok();
            }
            Box::new(move |own, _, effects| {
                let why = match exported {
                    Ok(ExportedLogs { left_out, .. }) => {
                        if !is_said && !left_out.is_empty() {
                            effects.settle(SystemEffect::Done(window, Message::LogsIncomplete));
                        }
                        own.diagnosis.export = LogsExport::Done { place: to.path().to_owned(), left_out };
                        return None;
                    }
                    Err(SystemFailure::Taken) => Message::WorkspaceFileCopyTaken,
                    Err(_) => Message::LogsNotExported,
                };
                own.diagnosis.export = LogsExport::Failed { why };
                (!is_said).then_some(HostError::OperationRefused(why))
            })
        };
        let export = Job::on(LaneName::Files, export).asked_in(window).within(&[]).lost_untold();
        self.submit(export.if_lost(|own, _, _| own.diagnosis.export = FAILED))?;
        self.system.diagnosis.export = LogsExport::Exporting;
        self.kernel.redraw();
        Ok(())
    }

    /// What the archive says of the application that wrote the logs.
    fn about_this_run(&self) -> BTreeMap<&'static str, String> {
        BTreeMap::from([
            ("generated", format_iso_utc(self.kernel.clock.now_utc())),
            ("application", crate::bindings::build_identity::build_line(Locale::EnUs)),
            ("version", self.system.news.version().to_owned()),
        ])
    }

    /// Private names and folders this host already knows (data root, open/seen project folders, signed-in account),
    /// redacted literally and whole before any shape-based path scan runs.
    fn known_private_for_logs(&self) -> KnownPrivate {
        let mut known = KnownPrivate::default();
        known.folders.push(self.data_clear.root().to_path_buf());
        for open in self.workspace.snapshot().open {
            known.folders.push(PathBuf::from(open.directory.as_str()));
        }
        for window in self.windows.values() {
            if let Some(chat) = &window.chat {
                known.folders.push(PathBuf::from(chat.directory.as_str()));
            }
        }
        if let Some(summary) = self.account.service().and_then(|account| account.snapshot().summary) {
            known.account_names.push(summary.display_name);
            known.account_names.push(summary.masked_phone_or_email);
            known.account_names.push(summary.account_id.as_str().to_owned());
        }
        known
    }

    /// Ends the engine of the chats, with whatever it works on, and starts another. A chat that ran on it says that
    /// it was stopped, as when an engine ends by itself. Another press is for the same one, until that is stuck itself.
    pub(in crate::application) fn restart_engine(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(engine) = self.server.engine().cloned() else {
            self.system.diagnosis.restart = EngineRestart::Failed;
            self.kernel.redraw();
            return Ok(());
        };
        let is_on_its_way = self.system.diagnosis.restart == EngineRestart::Running;
        if is_on_its_way && !engine.delay().is_some_and(|delay| delay.is_stuck) {
            return Ok(());
        }
        let demand = EngineDemand::user(RESTART);
        // At once: whatever waits for its answers in front of the start hears that none comes.
        engine.end_running(demand);
        if is_on_its_way {
            // What waits for that one gets the next.
            return Ok(());
        }
        let start = move || -> Settle<SystemScope> {
            let started = engine.request_blocking(LeaseOwner::Application, demand);
            let is_running = started.map(|held| drop(EngineHold::new(engine, held))).is_ok();
            Box::new(move |own, _, _| {
                own.diagnosis.restart = if is_running { EngineRestart::Done } else { EngineRestart::Failed };
                None
            })
        };
        let start = Job::on(LaneName::Engine, start).asked_in(window).within(&[]).lost_untold();
        self.submit(start.if_lost(|own, _, _| own.diagnosis.restart = EngineRestart::Failed))?;
        self.system.diagnosis.restart = EngineRestart::Running;
        self.kernel.redraw();
        Ok(())
    }
}

impl DesktopHost {
    /// Where the export of the logs is.
    pub fn logs_export(&self) -> LogsExport {
        self.core.borrow().system.diagnosis.export.clone()
    }

    /// The user wants the logs as a file, and says so in `window`.
    pub fn export_logs(&self, window: WindowId) {
        let asked = self.core.borrow_mut().export_logs(window);
        self.record_intent_result(window, asked);
    }

    /// Where the new start of the engine is that the user asked for.
    pub fn engine_restart(&self) -> EngineRestart {
        self.core.borrow().system.diagnosis.restart
    }

    /// The user wants the engine started anew, and says so in `window`.
    pub fn restart_engine(&self, window: WindowId) {
        let asked = self.core.borrow_mut().restart_engine(window);
        self.record_intent_result(window, asked);
    }
}
