//! The application on the disk of a Mac, replaced by the updater of the window toolkit: it lays a new one
//! out beside it, and a helper, which is the new program itself, swaps the two at once and opens the new
//! one. Neither a broken archive nor a stop at any moment leaves half an application behind.
//!
//! Only what carries the signature of the application that runs may take its place: the identifier, and for
//! a signed release the team, its certificate and what Gatekeeper says. A copy without a signature of a
//! team, as a check makes one, is replaced by such a copy.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::ReleaseChannel;
use rune_update::config::UpdaterConfig;
use rune_update::hooks::DefaultHooks;
use rune_update::macos::bundle::{bundle_info, bundle_root_from_exe, check_replaceable};
use rune_update::macos::receipt::read_staged_receipt;
use rune_update::macos::{MacPlatform, MacUpdateConfig, SupervisorOptions, run_if_asked_with};
use rune_update::platform::Platform;
use rune_update::store::{ApplyFailureKind, MemoryUpdateStore};
use rune_update::{MacCertificate, MacTeamPolicy};

use super::{FailedInstallation, HowItFailed, UpdateFailure};
use crate::release_manifest::{ReleaseVersion, wire_channel};
use crate::system::SystemFailure;

/// How long a new application has to draw its first frame before the old one is put back. The first start
/// of a release reads all of it from the disk once.
const STARTS_WITHIN: Duration = Duration::from_secs(60);
/// How long one that the system opened, which cannot say that it draws, has to stay.
const STAYS_FOR: Duration = Duration::from_secs(10);

pub(super) struct InstalledApp {
    platform: MacPlatform,
    version: ReleaseVersion,
    name: String,
    /// The digest of the release a helper waits with. A second one would find it gone, and open the
    /// application once more.
    handed_over: Mutex<Option<String>>,
}

impl InstalledApp {
    /// The application `program` belongs to; `None` when it lies in no bundle.
    pub(super) fn of(program: &Path, folder: &Path, channel: ReleaseChannel) -> Option<Self> {
        let program = program.canonicalize().ok()?;
        let bundle = bundle_root_from_exe(&program)?;
        let running = bundle_info(&bundle).ok()?;
        let version = ReleaseVersion::parse(&running.version)?;
        let name = bundle.file_stem()?.to_str()?.to_owned();
        let mut config = UpdaterConfig::new(name.as_str(), running.version.as_str()).with_updates_dir(folder);
        config.app_slug.clone_from(&running.id);
        config.bundle_id = running.id;
        config.feed_channel = wire_channel(channel).to_owned();
        config.trust.mac_team = running.team.map_or(MacTeamPolicy::Disabled, |team| MacTeamPolicy::WithCertificate {
            teams: vec![team],
            certificate: MacCertificate::DeveloperId,
        });
        // What is offered, and whether a version was seen before, is decided from our own manifest.
        let store = Arc::new(MemoryUpdateStore::default());
        let hooks = Arc::new(DefaultHooks);
        let platform = MacPlatform::from_bundle(&program, config, MacUpdateConfig::default(), None, store, hooks)?;
        Some(Self { platform, version, name, handed_over: Mutex::default() })
    }

    pub(super) fn version(&self) -> &ReleaseVersion {
        &self.version
    }

    /// Whether this user may put another one in its place: not on a disk image, nor where the system runs
    /// a download from.
    pub(super) fn is_replaceable(&self) -> bool {
        check_replaceable(&self.platform.bundle().path, &self.name).is_ok()
    }

    /// Unpacks `archive` beside the application, checks its signature and keeps it for the next start too.
    pub(super) fn lay_out(&self, version: &ReleaseVersion, digest: &str, archive: &Path) -> Result<(), UpdateFailure> {
        self.platform.stage_local_zip(version.as_str(), digest, archive).map_err(|said| failure_of(&said))
    }

    /// The version that is laid out and still what was checked.
    pub(super) fn laid_out(&self) -> Option<ReleaseVersion> {
        self.ready().map(|(version, _)| version)
    }

    /// That version and the digest of its archive.
    fn ready(&self) -> Option<(ReleaseVersion, String)> {
        let kept = read_staged_receipt(self.platform.updates_dir())?;
        let version = ReleaseVersion::parse(&kept.version).filter(|version| *version > self.version)?;
        let is_ours = self.platform.has_staged()
            || self.platform.adopt_persisted_stage(&kept.version, &kept.sha256).is_ok_and(|adopted| adopted);
        is_ours.then_some((version, kept.sha256))
    }

    /// Starts the helper, which waits for this process to end; once for each release.
    pub(super) fn hand_over(&self) -> Result<(), UpdateFailure> {
        // Held to the end: who asks meanwhile gets the answer of the one before.
        let mut handed_over = self.handed_over.lock().unwrap_or_else(PoisonError::into_inner);
        let (_, digest) = self.ready().ok_or(SystemFailure::Gone)?;
        if handed_over.as_ref() != Some(&digest) {
            self.platform.install().map_err(|said| failure_of(&said))?;
            *handed_over = Some(digest);
        }
        Ok(())
    }

    /// Why the helper of an earlier process did not get the new application to run. Said once.
    pub(super) fn take_failure(&self) -> Option<FailedInstallation> {
        let failure = self.platform.take_last_apply_failure()?;
        let how = match failure.kind {
            ApplyFailureKind::ReplacementCrashed => HowItFailed::DidNotStart,
            ApplyFailureKind::MechanismBlocked | ApplyFailureKind::VerificationFailed => HowItFailed::NotReplaced,
            ApplyFailureKind::RollbackFailed => HowItFailed::NotRestored,
        };
        Some(FailedInstallation { version: failure.version, how })
    }
}

/// The updater answers with a sentence. What it could not do starts with that; the others say what is
/// wrong with the new application.
fn failure_of(said: &str) -> UpdateFailure {
    if said.contains("No space left on device") {
        SystemFailure::Device.into()
    } else if said.contains("Operation not permitted") || said.contains("Permission denied") {
        SystemFailure::NotPermitted.into()
    } else if said.starts_with("could not ") || said.starts_with("failed to ") {
        SystemFailure::Unknown.into()
    } else {
        UpdateFailure::NotOurs
    }
}

pub(super) fn run_helper() {
    let options = SupervisorOptions {
        main_timeout: STARTS_WITHIN,
        first_frame_timeout: STARTS_WITHIN,
        fallback_survival_window: STAYS_FOR,
        ..SupervisorOptions::default()
    };
    run_if_asked_with(|| None, options);
}
