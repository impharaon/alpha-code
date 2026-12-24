//! What the application does for itself on this computer: it is replaced by the releases of its channel, from
//! where the released client gets them and under the same key.

use std::sync::Arc;

use codepuppy_contracts::entities::ReleaseChannel;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_platform::release_manifest::ReleaseVersion;
use codepuppy_platform::system::app_update::{
    AppUpdatePort, AppUpdates, FailedInstallation, OfferedRelease, ReleaseSource, UpdateFailure,
};
use codepuppy_platform::{Ed25519Verifier, HttpUrl, ReleaseTrustRootV1, updates_dir};

use super::production::Watched;
use crate::application::system::SystemPorts;
use crate::runtime::RuntimeDiagnostics;

/// The servers that have the releases, in the order they are asked in: the relay in Hong Kong first
/// (`packages/ext/host/main/codepuppy-environment.ts`).
const ORIGINS: [&str; 2] = ["https://github-hk.codepuppy.cn", "https://github.com"];
const REPOSITORY: &str = "impharaon/alpha-code";

/// The keys a release is signed with.
const TRUST: &str = include_str!("../../../../../docs/contracts/desktop-release-manifest.trust.json");

impl SystemPorts {
    /// Those of this computer, for the program that runs as a build of `channel`.
    pub(super) fn of_this_computer(channel: BuildChannel, clock: &Arc<dyn ClockPort>) -> Self {
        let changelog = include_str!("../../../../../CHANGELOG.md");
        Self { updates: updates(channel, clock), changelog, ..Self::default() }
    }

    /// The same, with every use on the thread that draws counted.
    pub(super) fn watched(self, diagnostics: &Arc<RuntimeDiagnostics>) -> Self {
        let watch = |seam| Arc::new(Watched { seam, diagnostics: Arc::clone(diagnostics) }) as Arc<dyn AppUpdatePort>;
        Self { updates: self.updates.map(watch), ..self }
    }
}

/// Where a build of `channel` finds newer ones of itself. A development build has none.
fn source(channel: BuildChannel) -> Option<ReleaseSource> {
    let channel = match channel {
        BuildChannel::Prod => ReleaseChannel::Stable,
        BuildChannel::Beta => ReleaseChannel::Preview,
        BuildChannel::Dev => return None,
    };
    Some(ReleaseSource {
        origins: ORIGINS.iter().filter_map(|origin| HttpUrl::parse(origin).ok()).collect(),
        repository: REPOSITORY.to_owned(),
        channel,
        trust: ReleaseTrustRootV1::parse(TRUST.as_bytes()).ok()?,
    })
}

fn updates(channel: BuildChannel, clock: &Arc<dyn ClockPort>) -> Option<Arc<dyn AppUpdatePort>> {
    let (source, folder) = (source(channel)?, updates_dir(channel).ok()?);
    let program = std::env::current_exe().ok()?;
    Some(Arc::new(AppUpdates::new(program, folder, source, Arc::new(Ed25519Verifier), Arc::clone(clock))))
}

impl AppUpdatePort for Watched<dyn AppUpdatePort> {
    fn check(&self) -> Result<Option<OfferedRelease>, UpdateFailure> {
        self.diagnostics.frame().note_network();
        self.seam.check()
    }

    fn prepare(&self, release: &OfferedRelease, going: &mut dyn FnMut(u64) -> bool) -> Result<(), UpdateFailure> {
        self.diagnostics.frame().note_network();
        self.seam.prepare(release, going)
    }

    fn prepared(&self) -> Option<ReleaseVersion> {
        self.diagnostics.frame().note_blocking();
        self.seam.prepared()
    }

    fn install_after_quit(&self) -> Result<(), UpdateFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.install_after_quit()
    }

    fn take_failed_installation(&self) -> Option<FailedInstallation> {
        self.diagnostics.frame().note_blocking();
        self.seam.take_failed_installation()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A development build looks for nothing; the others ask the servers of the released client for the
    /// releases of their own channel.
    #[test]
    fn a_build_looks_for_its_own_releases_where_the_released_client_does() {
        assert!(source(BuildChannel::Dev).is_none());
        let clock: Arc<dyn ClockPort> = Arc::new(codepuppy_platform::SystemClock::default());
        let ports = SystemPorts::of_this_computer(BuildChannel::Dev, &clock);
        assert!(ports.updates.is_none() && ports.changelog.contains("\n## [0.3.4]"));
        let registry = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/config/environments.v1.json"
        );
        let registry: serde_json::Value = serde_json::from_str(registry).unwrap();
        let relay = registry["githubContentRelayHost"].as_str().unwrap();
        for (build, release) in
            [(BuildChannel::Prod, ReleaseChannel::Stable), (BuildChannel::Beta, ReleaseChannel::Preview)]
        {
            let source = source(build).unwrap();
            let origins: Vec<_> = source.origins.iter().map(HttpUrl::as_str).collect();
            assert_eq!(origins, [format!("https://{relay}").as_str(), "https://github.com"]);
            assert_eq!(source.channel, release);
        }
        let hosts = include_str!("../../../../../packages/ext/host/main/codepuppy-environment.ts");
        let [owner, name] = REPOSITORY.split('/').collect::<Vec<_>>()[..] else { panic!("{REPOSITORY}") };
        assert!(hosts.contains(&format!("\"{owner}\"")) && hosts.contains(&format!("\"{name}\"")));
    }
}
