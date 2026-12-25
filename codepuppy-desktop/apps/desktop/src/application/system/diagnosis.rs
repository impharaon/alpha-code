//! What the page 诊断与恢复 does: the logs of this application go into one file the user can hand on, and the
//! engine is started anew.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::system::files::{Handed, SystemFilesPort};
use codepuppy_platform::system::log_files::LogPort;
use codepuppy_platform::system::logs::LogArchivePort;
use codepuppy_ui::I18nCatalog;

use super::*;
use crate::composition::engine::{EngineDemand, EngineHold};
use crate::shell::{Placed, SystemAsk};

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
    },
    Failed,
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
    /// Shows a file in its folder.
    files: Option<Arc<dyn SystemFilesPort>>,
    export: LogsExport,
    restart: EngineRestart,
}

const RESTART: &str = "engine.restart";

impl Diagnosis {
    pub(super) fn new(logs: Option<Logs>, files: Option<Arc<dyn SystemFilesPort>>) -> Self {
        Self { logs, files, export: LogsExport::Idle, restart: EngineRestart::Idle }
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

const NOT_EXPORTED: HostError = HostError::OperationRefused(Message::LogsNotExported);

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
            name: format!("codepuppy-debug-{}.zip", stamp(self.kernel.clock.now_utc())),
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
        let refused = (!is_said).then_some(NOT_EXPORTED);
        let Diagnosis { logs, files, .. } = &self.system.diagnosis;
        let (Some(Logs { log, archive, folders, .. }), files) = (logs.clone(), files.clone()) else {
            return Err(NOT_EXPORTED);
        };
        let to = match place {
            Ok(Some(to)) => to,
            Ok(None) => return Ok(()),
            Err(_) => {
                self.system.diagnosis.export = LogsExport::Failed;
                self.kernel.redraw();
                return refused.map_or(Ok(()), Err);
            }
        };
        let about = self.about_this_run();
        let export = move || -> Settle<SystemScope> {
            log.settle(WRITTEN_WITHIN);
            let folders = folders.iter().map(|(name, folder)| (*name, folder.as_path())).collect::<Vec<_>>();
            let exported = archive.export(&folders, &about, &to);
            if let (Ok(_), Some(files)) = (&exported, files) {
                files.reveal(Handed::Own(&to)).ok();
            }
            Box::new(move |own, _, _| {
                let is_done = exported.is_ok();
                own.diagnosis.export = if is_done { LogsExport::Done { place: to } } else { LogsExport::Failed };
                refused.filter(|_| !is_done)
            })
        };
        let export = Job::on(LaneName::Files, export).asked_in(window).within(&[]).lost_untold();
        self.submit(export.if_lost(|own, _, _| own.diagnosis.export = LogsExport::Failed))?;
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

    /// Ends the engine of the chats, with whatever it works on, and starts another. A chat that ran on it says that
    /// it was stopped, as when an engine ends by itself.
    pub(in crate::application) fn restart_engine(&mut self, window: WindowId) -> Result<(), HostError> {
        if self.system.diagnosis.restart == EngineRestart::Running {
            return Ok(());
        }
        let Some(engine) = self.server.engine().cloned() else {
            self.system.diagnosis.restart = EngineRestart::Failed;
            self.kernel.redraw();
            return Ok(());
        };
        let demand = EngineDemand::user(RESTART);
        // At once: whatever waits for its answers in front of the start hears that none comes.
        engine.end_running(demand);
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

    /// How an export or a new start ended is said until the settings are left.
    pub(in crate::application) fn forget_outcomes(&mut self) {
        if self.windows.values().any(|state| state.shows(Surface::Settings)) {
            return;
        }
        let Diagnosis { export, restart, .. } = &mut self.system.diagnosis;
        if matches!(export, LogsExport::Done { .. } | LogsExport::Failed) {
            *export = LogsExport::Idle;
        }
        if matches!(restart, EngineRestart::Done | EngineRestart::Failed) {
            *restart = EngineRestart::Idle;
        }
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

/// The time in the name of a file.
fn stamp(at: UtcTimestamp) -> String {
    let iso = format_iso_utc(at);
    iso.split('.').next().unwrap_or(&iso).replace(['-', ':'], "")
}
