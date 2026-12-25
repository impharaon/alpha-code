//! Releases of the application for a host that reaches no feed: what `AppUpdatePort` says is what a test told
//! it, and every call is kept. The releases themselves are read from manifests as the real adapter reads them.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use codepuppy_platform::crypto::{encode_base64, sha256};
use codepuppy_platform::release_manifest::ReleaseVersion;
use codepuppy_platform::system::SystemFailure;
use codepuppy_platform::system::app_update::{
    AppUpdatePort, FailedInstallation, HowItFailed, OfferedRelease, UpdateFailure,
};
use codepuppy_platform::{
    ManifestSignatureVerifier, ReleaseTrustRootV1, SystemClock, TransportFailure, verify_release_manifest,
};

use crate::support::StepGate;

/// How large every release is.
pub const SIZE: u64 = 1000;
pub const UNREACHABLE: UpdateFailure = UpdateFailure::Unreachable(TransportFailure::Unreachable);

struct AnyKey;

impl ManifestSignatureVerifier for AnyKey {
    fn verify_ed25519(&self, _: &[u8], _: &[u8], _: &[u8]) -> bool {
        true
    }
}

/// The release `version` for this computer.
pub fn release(version: &str) -> OfferedRelease {
    let key = [7; 44];
    let (key_id, public) = (sha256(&key).to_hex(), encode_base64(&key));
    let trust = format!(
        r#"{{"schema":"codepuppy.release-manifest.trust.v1","sequence":1,"publishedAt":"2026-08-19T05:08:13Z",
        "keys":[{{"keyId":"{key_id}","publicKey":"{public}","status":"active","notBefore":"2026-08-19T05:08:13Z"}}],
        "revokedManifests":[]}}"#
    );
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let platform = if cfg!(target_os = "windows") { "win32" } else { "darwin" };
    let (digest, sha512) = (sha256(version.as_bytes()).to_hex(), format!("{}==", "A".repeat(86)));
    let manifest = format!(
        r#"{{"schema":"codepuppy.release.manifest.v1","channel":"prod","version":"{version}",
        "releaseTag":"v{version}","repo":"somebody/an-app","publishedAt":"2026-12-24T00:00:00.000Z","keyId":"{key_id}",
        "artifacts":[{{"filename":"check.zip","platform":"{platform}","arch":"{arch}","kind":"updater-archive",
        "size":{SIZE},"sha512":"{sha512}","sha256":"{digest}"}}],
        "updater":{{"feeds":[{{"filename":"latest.yml","size":1,"sha256":"{digest}","version":"{version}"}}]}},
        "sbom":{{"filename":"sbom.json","size":1,"sha256":"{digest}","format":"CycloneDX-1.6","componentCount":1}}}}"#
    );
    let trust = ReleaseTrustRootV1::parse(trust.as_bytes()).unwrap();
    let signature = encode_base64(&[0; 64]);
    let manifest =
        verify_release_manifest(manifest.as_bytes(), &signature, &trust, &AnyKey, &SystemClock::default()).unwrap();
    OfferedRelease::of(manifest).unwrap()
}

struct Said {
    newest: Result<Option<&'static str>, UpdateFailure>,
    fetches: Result<(), UpdateFailure>,
    installs: Result<(), UpdateFailure>,
    ready: Option<String>,
    failed: Option<FailedInstallation>,
    /// What was fetched is gone from the disk when it is to be put in place.
    loses: bool,
    calls: Vec<String>,
    checks: Option<Arc<StepGate>>,
    downloads: Option<Arc<StepGate>>,
}

pub struct Releases(Mutex<Said>);

impl Releases {
    /// This version is the newest one.
    pub fn none() -> Arc<Releases> {
        Arc::new(Releases(Mutex::new(Said {
            newest: Ok(None),
            fetches: Ok(()),
            installs: Ok(()),
            ready: None,
            failed: None,
            loses: false,
            calls: Vec::new(),
            checks: None,
            downloads: None,
        })))
    }

    pub fn offers(version: &'static str) -> Arc<Releases> {
        let releases = Self::none();
        releases.newest(Ok(Some(version)));
        releases
    }

    /// From now on a check says this.
    pub fn newest(&self, newest: Result<Option<&'static str>, UpdateFailure>) {
        self.0.lock().unwrap().newest = newest;
    }

    pub fn fetches(&self, fetches: Result<(), UpdateFailure>) {
        self.0.lock().unwrap().fetches = fetches;
    }

    pub fn installs(&self, installs: Result<(), UpdateFailure>) {
        self.0.lock().unwrap().installs = installs;
    }

    /// An earlier run left `version` ready.
    pub fn left_ready(&self, version: &str) {
        self.0.lock().unwrap().ready = Some(version.to_owned());
    }

    /// Somebody removes the files of the release that is ready.
    pub fn loses_the_files(&self) {
        self.0.lock().unwrap().ready = None;
    }

    /// Somebody removes them however often they are fetched.
    pub fn loses_the_files_each_time(&self) {
        self.0.lock().unwrap().loses = true;
    }

    /// An earlier run was to be replaced, and was not.
    pub fn left_failed(&self, version: &str) {
        let failed = FailedInstallation { version: version.to_owned(), how: HowItFailed::DidNotStart };
        self.0.lock().unwrap().failed = Some(failed);
    }

    pub fn hold_checks(&self) -> Arc<StepGate> {
        let gate = Arc::<StepGate>::default();
        self.0.lock().unwrap().checks = Some(Arc::clone(&gate));
        gate
    }

    /// Holds every download when half of it is there.
    pub fn hold_downloads(&self) -> Arc<StepGate> {
        let gate = Arc::<StepGate>::default();
        self.0.lock().unwrap().downloads = Some(Arc::clone(&gate));
        gate
    }

    /// What was asked for since the last look.
    pub fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().calls)
    }
}

impl AppUpdatePort for Releases {
    fn check(&self) -> Result<Option<OfferedRelease>, UpdateFailure> {
        let gate = {
            let mut said = self.0.lock().unwrap();
            said.calls.push(String::from("check"));
            said.checks.clone()
        };
        gate.iter().for_each(|gate| gate.pass());
        self.0.lock().unwrap().newest.clone().map(|version| version.map(release))
    }

    fn prepare(&self, release: &OfferedRelease, going: &mut dyn FnMut(u64) -> bool) -> Result<(), UpdateFailure> {
        let gate = {
            let mut said = self.0.lock().unwrap();
            said.calls.push(format!("fetch {}", release.version.as_str()));
            said.downloads.clone()
        };
        for there in [release.size_bytes / 2, release.size_bytes] {
            if !going(there) {
                return Err(UpdateFailure::Stopped);
            }
            if there < release.size_bytes {
                gate.iter().for_each(|gate| gate.pass());
            }
        }
        let mut said = self.0.lock().unwrap();
        said.fetches.clone()?;
        said.ready = Some(release.version.as_str().to_owned());
        Ok(())
    }

    fn prepared(&self) -> Option<ReleaseVersion> {
        ReleaseVersion::parse(self.0.lock().unwrap().ready.as_ref()?)
    }

    fn install_after_quit(&self) -> Result<(), UpdateFailure> {
        let mut said = self.0.lock().unwrap();
        let ready = said.ready.clone().unwrap_or_default();
        said.calls.push(format!("install {ready}"));
        if said.loses {
            said.ready = None;
        }
        if said.ready.is_none() {
            return Err(SystemFailure::Gone.into());
        }
        said.installs.clone()
    }

    fn take_failed_installation(&self) -> Option<FailedInstallation> {
        self.0.lock().unwrap().failed.take()
    }
}
