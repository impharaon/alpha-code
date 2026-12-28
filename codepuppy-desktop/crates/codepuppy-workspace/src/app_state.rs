//! First-run application state and the one-click data-clear coordinator.
//!
//! `AppStateV1` holds only app-shell facts (D3): whether onboarding finished, the last active
//! workspace, where a window left off and the surface diagnostics opt-in. Cloud pending runs live with the cloud domain
//! and are refused here. The application shell (writer `app-lifecycle-state`) persists it; this
//! module decodes, encodes and transitions it without I/O, and a read never repairs anything.
//!
//! `DataClearCoordinator` refuses to authorize a storage wipe until every subsystem that can
//! write to the data root reports drained for the current clear generation, so a clear can never
//! race a writer into a half-wiped, half-rewritten root.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::models::{ModelKey, ProviderId};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_contracts::window::WindowRestoreV1;
use serde::{Deserialize, Serialize};

use crate::layout::{LayoutChange, SidebarLayoutV1};
use crate::sha256::revision_of;

/// Document version marker; only `1` is accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct AppStateVersion;

/// The document carried a version other than `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unsupported app state version {0}")]
pub struct UnsupportedAppStateVersion(pub u8);

impl TryFrom<u8> for AppStateVersion {
    type Error = UnsupportedAppStateVersion;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value == 1 { Ok(Self) } else { Err(UnsupportedAppStateVersion(value)) }
    }
}

impl From<AppStateVersion> for u8 {
    fn from(_: AppStateVersion) -> Self {
        1
    }
}

/// A language the interface is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InterfaceLanguage {
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en-US")]
    English,
}

/// App-shell state of one channel data root. Unknown members are refused, which keeps other
/// domains' records (cloud pending runs among them) out of this document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppStateV1 {
    pub v: AppStateVersion,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_workspace: Option<CanonicalDirectory>,
    /// Every folder the user worked in, the last one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_workspaces: Vec<CanonicalDirectory>,
    #[serde(default)]
    pub surface_diagnostics_opt_in: bool,
    /// Where the window that was used last left off.
    #[serde(default, skip_serializing_if = "left_nothing")]
    pub window: WindowRestoreV1,
    #[serde(default, skip_serializing_if = "SidebarLayoutV1::is_default")]
    pub sidebar: SidebarLayoutV1,
    /// The model endpoints of the user that are switched off. The file of the endpoints is read by others too
    /// and has no place for that.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub services_off: BTreeSet<ProviderId>,
    /// The one the user picked; without one it is that of the system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<InterfaceLanguage>,
    /// The version of the application that ran here last: one that is newer than it says what is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_version: Option<String>,
}

fn left_nothing(window: &WindowRestoreV1) -> bool {
    *window == WindowRestoreV1::default()
}

/// Changes the app shell makes to its state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppStateCommand {
    CompleteOnboarding,
    SetLastActiveWorkspace(Option<CanonicalDirectory>),
    SetSurfaceDiagnostics(bool),
    SetSelectedModel(Option<ModelKey>),
    ChangeSidebar(LayoutChange),
    /// Switches a model endpoint of the user off, or on again.
    SetServiceOff {
        service: ProviderId,
        is_off: bool,
    },
    SetLanguage(InterfaceLanguage),
    SetLastVersion(String),
}

impl AppStateV1 {
    /// The state after `command`; the receiver is unchanged.
    pub fn apply(&self, command: AppStateCommand) -> Self {
        let mut next = self.clone();
        match command {
            AppStateCommand::CompleteOnboarding => next.onboarding_completed = true,
            AppStateCommand::SetLastActiveWorkspace(directory) => {
                if let Some(directory) = &directory {
                    next.recent_workspaces.retain(|recent| recent != directory);
                    next.recent_workspaces.insert(0, directory.clone());
                }
                next.last_active_workspace = directory;
            }
            AppStateCommand::SetSurfaceDiagnostics(opt_in) => next.surface_diagnostics_opt_in = opt_in,
            AppStateCommand::SetSelectedModel(model) => next.window.selected_model = model,
            AppStateCommand::ChangeSidebar(change) => next.sidebar.change(change),
            AppStateCommand::SetServiceOff { service, is_off: true } => drop(next.services_off.insert(service)),
            AppStateCommand::SetServiceOff { service, is_off: false } => drop(next.services_off.remove(&service)),
            AppStateCommand::SetLanguage(language) => next.language = Some(language),
            AppStateCommand::SetLastVersion(version) => next.last_version = Some(version),
        }
        next
    }
}

/// Classification of the stored app state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppStateDocument {
    /// No file yet: first run, nothing written by the read.
    Missing {
        state: AppStateV1,
    },
    Valid {
        state: AppStateV1,
        revision: RevisionToken,
    },
    /// Unparseable, wrong version or carrying members that do not belong here. Kept as is.
    Corrupt {
        revision: RevisionToken,
    },
}

impl AppStateDocument {
    /// The usable state; a corrupt document reads as a first run without being rewritten.
    pub fn state(&self) -> AppStateV1 {
        match self {
            Self::Missing { state } | Self::Valid { state, .. } => state.clone(),
            Self::Corrupt { .. } => AppStateV1::default(),
        }
    }
}

/// Classifies a side-effect-free read.
pub fn decode_app_state(raw: &RawReadOutcome) -> AppStateDocument {
    match raw {
        RawReadOutcome::Missing => AppStateDocument::Missing { state: AppStateV1::default() },
        RawReadOutcome::Bytes(bytes) => {
            let revision = revision_of(bytes);
            match serde_json::from_slice::<AppStateV1>(bytes) {
                Ok(state) => AppStateDocument::Valid { state, revision },
                Err(_) => AppStateDocument::Corrupt { revision },
            }
        }
    }
}

/// Two-space pretty JSON with a trailing newline.
pub fn encode_app_state(state: &AppStateV1) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec_pretty(state)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// How much a clear removes: credentials only, or every byte of the data root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClearLevel {
    Credentials,
    Data,
}

/// Every writer that must stop before the data root may be wiped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ClearSubsystem {
    EngineSidecars,
    PackageStore,
    BackgroundWriters,
}

impl ClearSubsystem {
    pub const ALL: [ClearSubsystem; 3] = [Self::EngineSidecars, Self::PackageStore, Self::BackgroundWriters];
}

/// Fence of one clear attempt; reports from an earlier attempt never count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClearGeneration(u64);

impl ClearGeneration {
    pub const fn get(&self) -> u64 {
        self.0
    }
}

/// Why a clear stopped without wiping (or without finishing its wipe).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearAbortReason {
    SubsystemFailedToQuiesce(ClearSubsystem),
    QuiesceTimedOut {
        pending: Vec<ClearSubsystem>,
    },
    Cancelled,
    WipeFailed,
    /// Everything stored went, and the system still has the jobs that start the application when something is
    /// due.
    WakesLeft,
}

/// Where a clear is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearPhase {
    Idle,
    Quiescing {
        generation: ClearGeneration,
        level: ClearLevel,
        pending_subsystems: BTreeSet<ClearSubsystem>,
        deadline: MonotonicInstant,
    },
    ReadyToWipe {
        generation: ClearGeneration,
        level: ClearLevel,
    },
    Wiping {
        generation: ClearGeneration,
        level: ClearLevel,
    },
    Completed {
        generation: ClearGeneration,
        level: ClearLevel,
    },
    Aborted {
        generation: ClearGeneration,
        reason: ClearAbortReason,
    },
}

/// Proof that every writer drained for `generation`; only the coordinator mints it, and the
/// storage adapter needs it to wipe.
#[derive(Debug, PartialEq, Eq)]
pub struct WipeAuthorization {
    generation: ClearGeneration,
    level: ClearLevel,
}

impl WipeAuthorization {
    pub const fn generation(&self) -> ClearGeneration {
        self.generation
    }

    pub const fn level(&self) -> ClearLevel {
        self.level
    }
}

/// Why a clear request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClearError {
    #[error("a clear is already in progress")]
    AlreadyRunning,
    #[error("the report belongs to an earlier clear")]
    StaleGeneration,
    #[error("the clear is not waiting for that step")]
    WrongPhase,
}

/// The data-clear state machine:
/// `Idle → Quiescing → ReadyToWipe → Wiping → Completed | Aborted`.
#[derive(Clone, Debug)]
pub struct DataClearCoordinator {
    phase: ClearPhase,
    issued: u64,
}

impl Default for DataClearCoordinator {
    fn default() -> Self {
        Self { phase: ClearPhase::Idle, issued: 0 }
    }
}

impl DataClearCoordinator {
    pub fn phase(&self) -> &ClearPhase {
        &self.phase
    }

    fn current(&self) -> Option<ClearGeneration> {
        match &self.phase {
            ClearPhase::Idle => None,
            ClearPhase::Quiescing { generation, .. }
            | ClearPhase::ReadyToWipe { generation, .. }
            | ClearPhase::Wiping { generation, .. }
            | ClearPhase::Completed { generation, .. }
            | ClearPhase::Aborted { generation, .. } => Some(*generation),
        }
    }

    fn fenced(&self, generation: ClearGeneration) -> Result<(), ClearError> {
        if self.current() == Some(generation) { Ok(()) } else { Err(ClearError::StaleGeneration) }
    }

    /// Starts a clear: every subsystem must report drained before `deadline_ms` elapses.
    pub fn begin(
        &mut self,
        level: ClearLevel,
        now: MonotonicInstant,
        deadline_ms: u64,
    ) -> Result<ClearGeneration, ClearError> {
        if matches!(
            self.phase,
            ClearPhase::Quiescing { .. } | ClearPhase::ReadyToWipe { .. } | ClearPhase::Wiping { .. }
        ) {
            return Err(ClearError::AlreadyRunning);
        }
        self.issued = self.issued.saturating_add(1);
        let generation = ClearGeneration(self.issued);
        let deadline = MonotonicInstant::from_nanos(now.nanos().saturating_add(deadline_ms.saturating_mul(1_000_000)));
        self.phase = ClearPhase::Quiescing {
            generation,
            level,
            pending_subsystems: ClearSubsystem::ALL.into_iter().collect(),
            deadline,
        };
        Ok(generation)
    }

    /// Aborts a quiescing clear whose deadline passed. Call on every clock tick that matters.
    pub fn check_deadline(&mut self, now: MonotonicInstant) -> &ClearPhase {
        if let ClearPhase::Quiescing { generation, pending_subsystems, deadline, .. } = &self.phase
            && now > *deadline
        {
            let reason = ClearAbortReason::QuiesceTimedOut { pending: pending_subsystems.iter().copied().collect() };
            self.phase = ClearPhase::Aborted { generation: *generation, reason };
        }
        &self.phase
    }

    /// `subsystem` stopped writing for `generation`. The last report makes the wipe ready; a
    /// report after the deadline arrives too late and the clear aborts instead.
    pub fn report_drained(
        &mut self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
        now: MonotonicInstant,
    ) -> Result<&ClearPhase, ClearError> {
        self.fenced(generation)?;
        self.check_deadline(now);
        let ClearPhase::Quiescing { level, pending_subsystems, .. } = &mut self.phase else {
            return Err(ClearError::WrongPhase);
        };
        pending_subsystems.remove(&subsystem);
        if pending_subsystems.is_empty() {
            self.phase = ClearPhase::ReadyToWipe { generation, level: *level };
        }
        Ok(&self.phase)
    }

    /// `subsystem` could not stop: nothing will be wiped.
    pub fn report_failed(
        &mut self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
    ) -> Result<&ClearPhase, ClearError> {
        self.fenced(generation)?;
        if !matches!(self.phase, ClearPhase::Quiescing { .. }) {
            return Err(ClearError::WrongPhase);
        }
        self.phase = ClearPhase::Aborted { generation, reason: ClearAbortReason::SubsystemFailedToQuiesce(subsystem) };
        Ok(&self.phase)
    }

    /// The user cancelled before the wipe started.
    pub fn cancel(&mut self, generation: ClearGeneration) -> Result<&ClearPhase, ClearError> {
        self.fenced(generation)?;
        if !matches!(self.phase, ClearPhase::Quiescing { .. } | ClearPhase::ReadyToWipe { .. }) {
            return Err(ClearError::WrongPhase);
        }
        self.phase = ClearPhase::Aborted { generation, reason: ClearAbortReason::Cancelled };
        Ok(&self.phase)
    }

    /// Hands out the single wipe authorization once every writer drained.
    pub fn authorize_wipe(&mut self, generation: ClearGeneration) -> Result<WipeAuthorization, ClearError> {
        self.fenced(generation)?;
        let ClearPhase::ReadyToWipe { level, .. } = self.phase else { return Err(ClearError::WrongPhase) };
        self.phase = ClearPhase::Wiping { generation, level };
        Ok(WipeAuthorization { generation, level })
    }

    /// `subsystem` writes again and the authorized wipe removed nothing over it.
    pub fn stopped(
        &mut self,
        authorization: WipeAuthorization,
        subsystem: ClearSubsystem,
    ) -> Result<&ClearPhase, ClearError> {
        let WipeAuthorization { generation, .. } = authorization;
        self.fenced(generation)?;
        if !matches!(self.phase, ClearPhase::Wiping { .. }) {
            return Err(ClearError::WrongPhase);
        }
        self.phase = ClearPhase::Aborted { generation, reason: ClearAbortReason::SubsystemFailedToQuiesce(subsystem) };
        Ok(&self.phase)
    }

    /// The storage adapter finished the authorized wipe, or this is what it left.
    pub fn finish(
        &mut self,
        authorization: WipeAuthorization,
        wiped: Result<(), ClearAbortReason>,
    ) -> Result<&ClearPhase, ClearError> {
        self.fenced(authorization.generation)?;
        if !matches!(self.phase, ClearPhase::Wiping { .. }) {
            return Err(ClearError::WrongPhase);
        }
        let WipeAuthorization { generation, level } = authorization;
        self.phase = match wiped {
            Ok(()) => ClearPhase::Completed { generation, level },
            Err(reason) => ClearPhase::Aborted { generation, reason },
        };
        Ok(&self.phase)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::ports::{ClockPort, ManualClock};
    use codepuppy_contracts::primitives::UtcTimestamp;

    use super::*;

    fn bytes(text: &str) -> RawReadOutcome {
        RawReadOutcome::Bytes(text.as_bytes().to_vec())
    }

    #[test]
    fn a_first_run_reads_defaults_without_writing() {
        let document = decode_app_state(&RawReadOutcome::Missing);
        assert_eq!(document, AppStateDocument::Missing { state: AppStateV1::default() });
        let state = document.state();
        assert!(!state.onboarding_completed && !state.surface_diagnostics_opt_in);
        assert_eq!(state.last_active_workspace, None);
    }

    #[test]
    fn transitions_round_trip_through_the_stored_form() {
        let state = AppStateV1::default()
            .apply(AppStateCommand::CompleteOnboarding)
            .apply(AppStateCommand::SetLastActiveWorkspace(Some(CanonicalDirectory::new("/Users/a/repo").unwrap())))
            .apply(AppStateCommand::SetSurfaceDiagnostics(true))
            .apply(AppStateCommand::SetLanguage(InterfaceLanguage::English));
        let encoded = encode_app_state(&state).unwrap();
        let text = String::from_utf8(encoded.clone()).unwrap();
        assert_eq!(
            text,
            "{\n  \"v\": 1,\n  \"onboardingCompleted\": true,\n  \"lastActiveWorkspace\": \"/Users/a/repo\",\n  \"recentWorkspaces\": [\n    \"/Users/a/repo\"\n  ],\n  \"surfaceDiagnosticsOptIn\": true,\n  \"language\": \"en-US\"\n}\n"
        );
        assert_eq!(decode_app_state(&RawReadOutcome::Bytes(encoded)).state(), state);
        let cleared = state.apply(AppStateCommand::SetLastActiveWorkspace(None));
        assert!(!String::from_utf8(encode_app_state(&cleared).unwrap()).unwrap().contains("lastActiveWorkspace"));
    }

    #[test]
    fn a_folder_worked_in_again_is_the_first_of_the_recent_ones_and_a_closed_one_stays_among_them() {
        let folder = |name: &str| CanonicalDirectory::new(format!("/work/{name}")).unwrap();
        let mut state = AppStateV1::default();
        for command in [Some(folder("a")), Some(folder("b")), Some(folder("c")), Some(folder("a")), None] {
            state = state.apply(AppStateCommand::SetLastActiveWorkspace(command));
        }
        assert_eq!(state.last_active_workspace, None);
        assert_eq!(state.recent_workspaces, [folder("a"), folder("c"), folder("b")]);
    }

    #[test]
    fn cloud_records_legacy_members_and_bad_versions_are_corrupt_and_kept() {
        for text in [
            r#"{"v":1,"cloudPendingRuns":[]}"#,
            r#"{"v":1,"newLayoutSeeded":true}"#,
            r#"{"v":2}"#,
            r#"{"onboardingCompleted":true}"#,
            r#"{"v":1,"lastActiveWorkspace":"relative/dir"}"#,
            r#"{"v":1,"language":"fr-FR"}"#,
            "{not json",
        ] {
            let document = decode_app_state(&bytes(text));
            assert_eq!(document, AppStateDocument::Corrupt { revision: revision_of(text.as_bytes()) }, "{text}");
            assert_eq!(document.state(), AppStateV1::default());
        }
        let partial = decode_app_state(&bytes(r#"{"v":1,"onboardingCompleted":true}"#));
        assert!(partial.state().onboarding_completed);
    }

    fn drain_all(coordinator: &mut DataClearCoordinator, generation: ClearGeneration, now: MonotonicInstant) {
        for subsystem in ClearSubsystem::ALL {
            coordinator.report_drained(generation, subsystem, now).unwrap();
        }
    }

    #[test]
    fn the_wipe_is_authorized_only_after_every_writer_drained() {
        let clock = ManualClock::starting_at(UtcTimestamp::UNIX_EPOCH);
        let mut coordinator = DataClearCoordinator::default();
        let generation = coordinator.begin(ClearLevel::Data, clock.monotonic(), 5_000).unwrap();
        assert_eq!(coordinator.begin(ClearLevel::Data, clock.monotonic(), 5_000), Err(ClearError::AlreadyRunning));
        coordinator.report_drained(generation, ClearSubsystem::EngineSidecars, clock.monotonic()).unwrap();
        coordinator.report_drained(generation, ClearSubsystem::PackageStore, clock.monotonic()).unwrap();
        assert_eq!(coordinator.authorize_wipe(generation), Err(ClearError::WrongPhase), "background writers still run");
        let ClearPhase::Quiescing { pending_subsystems, .. } = coordinator.phase() else { panic!("quiescing") };
        assert_eq!(pending_subsystems.iter().copied().collect::<Vec<_>>(), [ClearSubsystem::BackgroundWriters]);
        clock.advance_millis(100);
        coordinator.report_drained(generation, ClearSubsystem::BackgroundWriters, clock.monotonic()).unwrap();
        assert_eq!(coordinator.phase(), &ClearPhase::ReadyToWipe { generation, level: ClearLevel::Data });
        let authorization = coordinator.authorize_wipe(generation).unwrap();
        assert_eq!((authorization.generation(), authorization.level()), (generation, ClearLevel::Data));
        assert_eq!(coordinator.authorize_wipe(generation), Err(ClearError::WrongPhase), "authorized once");
        coordinator.finish(authorization, Ok(())).unwrap();
        assert_eq!(coordinator.phase(), &ClearPhase::Completed { generation, level: ClearLevel::Data });
    }

    #[test]
    fn a_subsystem_that_cannot_quiesce_aborts_the_clear() {
        let clock = ManualClock::starting_at(UtcTimestamp::UNIX_EPOCH);
        let mut coordinator = DataClearCoordinator::default();
        let generation = coordinator.begin(ClearLevel::Credentials, clock.monotonic(), 5_000).unwrap();
        coordinator.report_drained(generation, ClearSubsystem::EngineSidecars, clock.monotonic()).unwrap();
        coordinator.report_failed(generation, ClearSubsystem::PackageStore).unwrap();
        assert_eq!(
            coordinator.phase(),
            &ClearPhase::Aborted {
                generation,
                reason: ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::PackageStore)
            }
        );
        assert_eq!(coordinator.authorize_wipe(generation), Err(ClearError::WrongPhase));
        assert_eq!(
            coordinator.report_drained(generation, ClearSubsystem::PackageStore, clock.monotonic()),
            Err(ClearError::WrongPhase),
            "a late drain does not revive an aborted clear"
        );
    }

    #[test]
    fn a_wipe_that_found_a_writer_removed_nothing_and_the_clear_can_be_asked_for_again() {
        let clock = ManualClock::starting_at(UtcTimestamp::UNIX_EPOCH);
        let mut coordinator = DataClearCoordinator::default();
        let generation = coordinator.begin(ClearLevel::Data, clock.monotonic(), 1_000).unwrap();
        drain_all(&mut coordinator, generation, clock.monotonic());
        let authorization = coordinator.authorize_wipe(generation).unwrap();
        coordinator.stopped(authorization, ClearSubsystem::EngineSidecars).unwrap();
        let reason = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
        assert_eq!(coordinator.phase(), &ClearPhase::Aborted { generation, reason });
        assert_eq!(coordinator.authorize_wipe(generation), Err(ClearError::WrongPhase));
        assert!(coordinator.begin(ClearLevel::Data, clock.monotonic(), 1_000).is_ok());
    }

    #[test]
    fn a_silent_subsystem_times_the_clear_out() {
        let clock = ManualClock::starting_at(UtcTimestamp::UNIX_EPOCH);
        let mut coordinator = DataClearCoordinator::default();
        let generation = coordinator.begin(ClearLevel::Data, clock.monotonic(), 1_000).unwrap();
        coordinator.report_drained(generation, ClearSubsystem::EngineSidecars, clock.monotonic()).unwrap();
        clock.advance_millis(1_000);
        assert!(
            matches!(coordinator.check_deadline(clock.monotonic()), ClearPhase::Quiescing { .. }),
            "the deadline itself is still on time"
        );
        clock.advance_millis(1);
        let late = coordinator.report_drained(generation, ClearSubsystem::PackageStore, clock.monotonic());
        assert_eq!(late, Err(ClearError::WrongPhase));
        assert_eq!(
            coordinator.phase(),
            &ClearPhase::Aborted {
                generation,
                reason: ClearAbortReason::QuiesceTimedOut {
                    pending: vec![ClearSubsystem::PackageStore, ClearSubsystem::BackgroundWriters]
                }
            }
        );
    }

    #[test]
    fn reports_from_an_earlier_clear_never_count() {
        let clock = ManualClock::starting_at(UtcTimestamp::UNIX_EPOCH);
        let mut coordinator = DataClearCoordinator::default();
        let first = coordinator.begin(ClearLevel::Data, clock.monotonic(), 1_000).unwrap();
        coordinator.cancel(first).unwrap();
        let second = coordinator.begin(ClearLevel::Data, clock.monotonic(), 1_000).unwrap();
        assert_ne!(first, second);
        for subsystem in ClearSubsystem::ALL {
            assert_eq!(
                coordinator.report_drained(first, subsystem, clock.monotonic()),
                Err(ClearError::StaleGeneration)
            );
        }
        assert!(matches!(coordinator.phase(), ClearPhase::Quiescing { .. }));
        drain_all(&mut coordinator, second, clock.monotonic());
        let authorization = coordinator.authorize_wipe(second).unwrap();
        assert_eq!(coordinator.cancel(second), Err(ClearError::WrongPhase), "a running wipe cannot be cancelled");
        coordinator.finish(authorization, Err(ClearAbortReason::WipeFailed)).unwrap();
        assert_eq!(
            coordinator.phase(),
            &ClearPhase::Aborted { generation: second, reason: ClearAbortReason::WipeFailed }
        );
        assert!(
            coordinator.begin(ClearLevel::Credentials, clock.monotonic(), 1_000).is_ok(),
            "a failed clear can be retried"
        );
    }
}
