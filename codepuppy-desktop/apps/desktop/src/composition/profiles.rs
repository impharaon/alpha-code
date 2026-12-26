//! The composition profiles. Each decides which adapters a host stands on; all of them build it
//! through [`Composition::desktop_host`].

use std::sync::Arc;

use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::runtime::StartupPhase;
use codepuppy_platform::RunningInstance;
use codepuppy_storage::{CredentialSealer, UnavailableSealer};

use super::production::{self, HostSeams, Wired, production_ports};
use super::{Composition, CompositionError, HostConfig, HostEnvironment, compose, compose_with_sealer, owned};
use crate::application::DesktopHost;
use crate::runtime::RuntimeDiagnostics;

/// Which adapters a host stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompositionProfile {
    /// Every capability on its real adapter; anything less is refused.
    Production,
    /// The real adapters of this computer without its network.
    Offline,
    /// The real adapters without the operating system's key store: a sign-in lasts for the run, so
    /// a development build never asks for the keychain.
    Development,
    /// No engine and no network; a test replaces what it needs in the environment.
    Test,
}

/// A composed data root and the environment its host runs in.
pub struct ComposedHost {
    pub profile: CompositionProfile,
    pub composition: Composition,
    pub environment: HostEnvironment,
    /// This process as the one of the data root. The host has it for as long as it is there.
    pub instance: RunningInstance,
}

impl ComposedHost {
    /// Builds the host. It holds everything it needs of the composition.
    pub fn desktop_host(self, config: HostConfig) -> DesktopHost {
        let host = self.composition.desktop_host(config, self.environment);
        // Refused only for another data root than the one this was composed for, and it was compared then.
        host.answer_launches(self.instance).ok();
        host
    }
}

/// Composes `profile` at `layout` over `seams`. Starts no process, opens no connection and reads no
/// key. A host writes its data root, so it is composed for `instance`, the place of this process as the
/// one of that root: there is one for each claim, and another process gets none meanwhile.
pub fn compose_for_profile(
    profile: CompositionProfile,
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    seams: HostSeams,
    instance: RunningInstance,
) -> Result<ComposedHost, CompositionError> {
    owned(layout, instance.ownership())?;
    match profile {
        CompositionProfile::Production => production::compose_production(layout, engine_roots, seams, instance),
        CompositionProfile::Offline => compose_offline(layout, engine_roots, seams, instance),
        CompositionProfile::Development => compose_development(layout, engine_roots, seams, instance),
        CompositionProfile::Test => compose_test(layout, engine_roots, seams, instance),
    }
}

fn compose_offline(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    seams: HostSeams,
    instance: RunningInstance,
) -> Result<ComposedHost, CompositionError> {
    let composed = production::compose_production(layout, engine_roots, seams.without_network(), instance)?;
    Ok(ComposedHost { profile: CompositionProfile::Offline, ..composed })
}

fn compose_development(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    seams: HostSeams,
    instance: RunningInstance,
) -> Result<ComposedHost, CompositionError> {
    let diagnostics = Arc::new(RuntimeDiagnostics::default());
    diagnostics.enter_phase(StartupPhase::L0);
    let sealer = Arc::new(UnavailableSealer);
    let composition = compose_with_sealer(layout, engine_roots, sealer.clone())?.with_package_sealer(sealer.clone());
    let sealer = Some(Wired::<dyn CredentialSealer>::of(sealer));
    let ports = production_ports(&composition, layout.channel, sealer, seams, diagnostics);
    let environment = HostEnvironment::connected(ports)?;
    Ok(ComposedHost { profile: CompositionProfile::Development, composition, environment, instance })
}

fn compose_test(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    seams: HostSeams,
    instance: RunningInstance,
) -> Result<ComposedHost, CompositionError> {
    let composition = compose(layout, engine_roots)?;
    let HostSeams { clock, ids, secrets, process_endpoints, .. } = seams;
    let environment = HostEnvironment { clock, ids, secrets, process_endpoints, ..HostEnvironment::system(|_| None) };
    Ok(ComposedHost { profile: CompositionProfile::Test, composition, environment, instance })
}
