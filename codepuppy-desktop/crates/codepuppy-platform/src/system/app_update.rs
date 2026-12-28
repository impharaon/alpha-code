//! Puts a newer release of the application in its place: looks for one, fetches it, has it ready and hands
//! over to a helper when the application quits.
//!
//! The signed release manifest alone says what there is. The released client learns the version from an
//! unsigned file beside it, so whoever stands between it and GitHub can offer an old release as a new one;
//! here a version nobody signed does not exist. As there, every place is asked in order (the relay first),
//! nothing is fetched or put in place unless it is asked for, and no older release is ever taken.
//!
//! Every call may take as long as the network and the disk need: it is made on a lane.
//!
//! Known limit: one fault leaves an application that starts, two at once may not. When the new application
//! does not come up and its helper is killed before it put the old one back, or when a disk cannot exchange
//! two folders in one step and the helper is killed between its two moves, the old application is still on
//! the disk beside it and has to be put back by hand. The updater of the released client gives no more.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use codepuppy_contracts::entities::ReleaseChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::Sha256Digest;

use super::SystemFailure;
use crate::hardening::restrict_directory_to_owner;
use crate::network::http::{HttpUrl, system_curl};
use crate::network::{TransportFailure, percent_encode};
use crate::release_manifest::{
    ArtifactArch, ArtifactKind, ManifestSignatureVerifier, ReleaseManifestV1, ReleaseTrustRootV1, ReleaseVerifyError,
    ReleaseVersion, UpdateExpectation, host_artifact_platform, observe_file, verify_release_manifest,
};
pub use course::{
    AfterHandOver, Found, HandedOver, UpdateCourse, UpdateState, UpdateStep, look_for_newer, put_in_place,
};
use fetch::{Cut, fetch};
use installed_app::InstalledApp;

mod course;
mod fetch;
#[cfg(target_os = "macos")]
mod installed_app;
#[cfg(not(target_os = "macos"))]
#[path = "app_update/no_app.rs"]
mod installed_app;

/// The files of a release that say what it is (`docs/contracts/desktop-release-manifest.md`).
const MANIFEST: &str = "codepuppy-release-manifest.json";
const SIGNATURE: &str = "codepuppy-release-manifest.json.sig";
/// More than either of them ever has.
const DOCUMENT_CAP: u64 = 1024 * 1024;
/// How often a download that breaks off goes on at the same place before the next one is asked.
const GOES_ON: u32 = 5;

/// Replaces the application that runs. Used on a lane.
pub trait AppUpdatePort: Send + Sync {
    /// The newest release for this computer, `None` when this is it.
    fn check(&self) -> Result<Option<OfferedRelease>, UpdateFailure>;
    /// Fetches `release`, checks every byte of it and lays it out. What an earlier try fetched is kept.
    /// `going` hears how many bytes are there and says whether to go on.
    fn prepare(&self, release: &OfferedRelease, going: &mut dyn FnMut(u64) -> bool) -> Result<(), UpdateFailure>;
    /// The release that is ready to be put in place, also one an earlier process prepared.
    fn prepared(&self) -> Option<ReleaseVersion>;
    /// Has the prepared release put in place and opened with the arguments of this process, as soon as
    /// this process has ended. Its caller quits the application next. Asked again for the same release it
    /// says what it said the first time, and does nothing more.
    fn install_after_quit(&self) -> Result<(), UpdateFailure>;
    /// What became of the installation an earlier process asked for, when it failed. Said once.
    fn take_failed_installation(&self) -> Option<FailedInstallation>;
}

/// Where releases are, and whose.
#[derive(Clone, Debug)]
pub struct ReleaseSource {
    /// The servers that have them, in the order they are asked in.
    pub origins: Vec<HttpUrl>,
    /// `<owner>/<name>` of the repository on every one of them.
    pub repository: String,
    pub channel: ReleaseChannel,
    pub trust: ReleaseTrustRootV1,
}

/// A newer release: its manifest was verified, and nothing of it is on the disk yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedRelease {
    pub version: ReleaseVersion,
    pub size_bytes: u64,
    digest: Sha256Digest,
    filename: String,
    manifest: ReleaseManifestV1,
}

impl OfferedRelease {
    /// What `manifest` has for this computer.
    pub fn of(manifest: ReleaseManifestV1) -> Result<Self, ReleaseVerifyError> {
        let arch = if cfg!(target_arch = "aarch64") { ArtifactArch::Arm64 } else { ArtifactArch::X64 };
        let archive = manifest.artifacts.iter().find(|artifact| {
            artifact.kind == ArtifactKind::UpdaterArchive
                && !artifact.manual_download_only
                && Some(artifact.platform) == host_artifact_platform()
                && artifact.arch == arch
        });
        let archive = archive.ok_or(ReleaseVerifyError::ArtifactUnknown)?;
        Ok(OfferedRelease {
            version: manifest.version.clone(),
            size_bytes: archive.size_bytes,
            digest: *archive.digest.digest(),
            filename: archive.filename.clone(),
            manifest,
        })
    }
}

/// Why there is no update. The way out is another one for each.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UpdateFailure {
    /// No server that has releases sent it.
    #[error("no server sent it: {0}")]
    Unreachable(TransportFailure),
    /// What was sent is no release of ours for this application.
    #[error("it is refused: {0}")]
    Refused(ReleaseVerifyError),
    /// The archive is the one of the release, and the application in it does not carry the signature of
    /// this one.
    #[error("the new application is not signed as this one is")]
    NotOurs,
    /// `going` said so.
    #[error("it was stopped")]
    Stopped,
    /// `Unsupported`: this is no application that can be replaced. `NotPermitted`: it lies where this user
    /// may not replace it, or on a disk image. `Device`: the disk is full.
    #[error(transparent)]
    System(#[from] SystemFailure),
}

/// An installation that did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedInstallation {
    pub version: String,
    pub how: HowItFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HowItFailed {
    /// Nothing was replaced.
    NotReplaced,
    /// The new application did not come up, and the old one is back.
    DidNotStart,
    /// The new application did not come up, and the old one could not be put back.
    NotRestored,
}

/// The first statement of `main`: in a process that is the helper of an update this does its work and
/// never returns.
pub fn run_update_helper() {
    installed_app::run_helper();
}

/// The updates of one installed application.
pub struct AppUpdates {
    source: ReleaseSource,
    folder: PathBuf,
    program: PathBuf,
    verifier: Arc<dyn ManifestSignatureVerifier>,
    clock: Arc<dyn ClockPort>,
    curl: PathBuf,
    app: OnceLock<Option<InstalledApp>>,
}

impl AppUpdates {
    /// The application `program` belongs to. `folder` is for updates alone and stays between two starts;
    /// what else is in it is removed.
    pub fn new(
        program: PathBuf,
        folder: PathBuf,
        source: ReleaseSource,
        verifier: Arc<dyn ManifestSignatureVerifier>,
        clock: Arc<dyn ClockPort>,
    ) -> Self {
        Self { source, folder, program, verifier, clock, curl: system_curl(), app: OnceLock::new() }
    }

    fn app(&self) -> Result<&InstalledApp, SystemFailure> {
        let look = || InstalledApp::of(&self.program, &self.folder, self.source.channel);
        self.app.get_or_init(look).as_ref().ok_or(SystemFailure::Unsupported)
    }

    /// What the first origin says that has it. An answer of this computer is the answer of all of them.
    fn first_that_works<T>(
        &self,
        mut ask: impl FnMut(&HttpUrl) -> Result<T, UpdateFailure>,
    ) -> Result<T, UpdateFailure> {
        let mut last = UpdateFailure::Unreachable(TransportFailure::Unreachable);
        for origin in &self.source.origins {
            match ask(origin) {
                Err(failure @ (UpdateFailure::Unreachable(_) | UpdateFailure::Refused(_))) => last = failure,
                answer => return answer,
            }
        }
        Err(last)
    }

    fn url(&self, origin: &HttpUrl, rest: &str) -> Result<HttpUrl, Cut> {
        let origin = origin.as_str().trim_end_matches('/');
        HttpUrl::parse(&format!("{origin}/{}/releases/{rest}", self.source.repository))
            .map_err(|_| Cut::Network(TransportFailure::NotPermitted))
    }

    /// A small file of the latest release.
    fn document(&self, origin: &HttpUrl, name: &str) -> Result<Vec<u8>, UpdateFailure> {
        let mut bytes = Vec::new();
        let mut keep = |part: &[u8]| {
            bytes.extend_from_slice(part);
            Ok(())
        };
        self.url(origin, &format!("latest/download/{name}"))
            .and_then(|url| fetch(&self.curl, &url, 0, DOCUMENT_CAP, &mut keep))?;
        Ok(bytes)
    }

    fn offered_by(
        &self,
        origin: &HttpUrl,
        installed: &ReleaseVersion,
    ) -> Result<Option<OfferedRelease>, UpdateFailure> {
        let bytes = self.document(origin, MANIFEST)?;
        let signature = String::from_utf8(self.document(origin, SIGNATURE)?)
            .map_err(|_| UpdateFailure::Refused(ReleaseVerifyError::MalformedSignature))?;
        let trust = &self.source.trust;
        let manifest = verify_release_manifest(&bytes, &signature, trust, self.verifier.as_ref(), self.clock.as_ref())?;
        // The latest release belongs to one channel; the others have nothing new then.
        if manifest.channel != self.source.channel || manifest.version <= *installed {
            return Ok(None);
        }
        manifest.admit_update(&UpdateExpectation {
            channel: self.source.channel,
            repository: self.source.repository.clone(),
            installed: installed.clone(),
            offered: manifest.version.clone(),
        })?;
        Ok(Some(OfferedRelease::of(manifest)?))
    }

    /// Has the archive of `release` in `archive`, from `origin` as far as it is not there, and checked.
    fn archive(
        &self,
        origin: &HttpUrl,
        release: &OfferedRelease,
        archive: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), UpdateFailure> {
        let is_resumed = length(archive) > 0;
        self.download(origin, release, archive, going)?;
        let checked = is_archive_of(release, archive)?;
        // What a computer that went off left behind may be anything: it is fetched once more as a whole.
        if checked.is_err() && is_resumed {
            fs::remove_file(archive).map_err(SystemFailure::from)?;
            self.download(origin, release, archive, going)?;
            return Ok(is_archive_of(release, archive)??);
        }
        Ok(checked?)
    }

    fn download(
        &self,
        origin: &HttpUrl,
        release: &OfferedRelease,
        archive: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), UpdateFailure> {
        let (tag, name) = (&release.manifest.release_tag, percent_encode(&release.filename));
        let url = self.url(origin, &format!("download/{}/{name}", percent_encode(tag)))?;
        let mut more = GOES_ON;
        loop {
            let from = length(archive);
            if from == release.size_bytes {
                return Ok(());
            }
            let left = release.size_bytes.checked_sub(from);
            let mut file = begun(archive).map_err(SystemFailure::from)?;
            let mut there = from;
            let mut write = |part: &[u8]| {
                file.write_all(part).map_err(SystemFailure::from)?;
                there += part.len() as u64;
                if going(there) { Ok(()) } else { Err(UpdateFailure::Stopped) }
            };
            let fetched = match left {
                Some(left) => fetch(&self.curl, &url, from, left, &mut write),
                // Longer than the release: not a beginning of it.
                None => Err(Cut::CannotResume),
            };
            match fetched {
                Err(Cut::CannotResume) if from > 0 => file.set_len(0).map_err(SystemFailure::from)?,
                // The connection broke off in the middle, and what came is worth keeping.
                Err(Cut::Network(_)) if there > from && more > 0 => more -= 1,
                // Shorter than the release says is for the check to refuse.
                other => return Ok(other?),
            }
        }
    }
}

impl AppUpdatePort for AppUpdates {
    fn check(&self) -> Result<Option<OfferedRelease>, UpdateFailure> {
        let installed = self.app()?.version();
        self.first_that_works(|origin| self.offered_by(origin, installed))
    }

    fn prepare(&self, release: &OfferedRelease, going: &mut dyn FnMut(u64) -> bool) -> Result<(), UpdateFailure> {
        let app = self.app()?;
        if !app.is_replaceable() {
            return Err(SystemFailure::NotPermitted.into());
        }
        let digest = release.digest.to_hex();
        let archive = self.folder.join(format!("{digest}.download"));
        fs::create_dir_all(&self.folder)
            .and_then(|()| restrict_directory_to_owner(&self.folder))
            .and_then(|()| remove_other_downloads(&self.folder, &archive))
            .map_err(SystemFailure::from)?;
        self.first_that_works(|origin| {
            let fetched = self.archive(origin, release, &archive, going);
            if matches!(fetched, Err(UpdateFailure::Refused(_))) {
                fs::remove_file(&archive).ok();
            }
            fetched
        })?;
        let laid_out = app.lay_out(&release.version, &digest, &archive);
        // It is needed again only when there was no room to unpack it.
        if laid_out != Err(SystemFailure::Device.into()) {
            fs::remove_file(&archive).ok();
        }
        laid_out
    }

    fn prepared(&self) -> Option<ReleaseVersion> {
        self.app().ok()?.laid_out()
    }

    fn install_after_quit(&self) -> Result<(), UpdateFailure> {
        self.app()?.hand_over()
    }

    fn take_failed_installation(&self) -> Option<FailedInstallation> {
        self.app().ok()?.take_failure()
    }
}

impl From<ReleaseVerifyError> for UpdateFailure {
    fn from(error: ReleaseVerifyError) -> Self {
        Self::Refused(error)
    }
}

impl From<Cut> for UpdateFailure {
    fn from(cut: Cut) -> Self {
        match cut {
            Cut::Network(failure) => Self::Unreachable(failure),
            Cut::CannotResume => Self::Unreachable(TransportFailure::TlsOrProtocol),
            Cut::Sink(failure) => failure,
        }
    }
}

/// The bytes of a file; what is not there, or is no file itself, has none.
fn length(path: &Path) -> u64 {
    fs::symlink_metadata(path).ok().filter(fs::Metadata::is_file).map_or(0, |file| file.len())
}

/// The file `archive`, to go on at its end, or a new one. A link somebody left under its name is taken away
/// and not followed.
fn begun(archive: &Path) -> io::Result<File> {
    match fs::symlink_metadata(archive) {
        Ok(there) if there.is_file() => return OpenOptions::new().append(true).open(archive),
        Ok(_) => fs::remove_file(archive)?,
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    OpenOptions::new().append(true).create_new(true).open(archive)
}

/// Whether `archive` has exactly the signed size and digest of `release`.
fn is_archive_of(release: &OfferedRelease, archive: &Path) -> Result<Result<(), ReleaseVerifyError>, UpdateFailure> {
    let platform = host_artifact_platform().ok_or(SystemFailure::Unsupported)?;
    let observed = observe_file(archive).map_err(SystemFailure::from)?;
    Ok(release.manifest.verify_staged_artifact(&release.filename, platform, &observed).map(drop))
}

/// Removes what was fetched of releases that are not the newest any more.
fn remove_other_downloads(folder: &Path, archive: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path != archive && path.extension().is_some_and(|extension| extension == "download") {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests;
