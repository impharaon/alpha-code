//! The user's own terminals (ADR-051#sandbox): a shell runs inside a fence like the engine's and
//! leaves this computer through a policy proxy, as it does in the published desktop. It writes the
//! folder it was opened in, what the user granted and its history, and asks about a destination
//! nobody set up.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_platform::proxy::proxy_variables;
use codepuppy_platform::pty::{SessionTerms, SystemPtySupervisor};
use codepuppy_platform::{
    HostTarget, PtyError, compile_seatbelt_profile, directory_identity, host_target, xdg_environment,
};
use codepuppy_storage::PolicyJsonStores;

use super::egress::{EngineEgress, WayOut};
use super::local::data_root_fence;

/// What zsh, the system's login shell, writes of its history: the file, the one it replaces it with
/// and the lock of both (row W8 of `packages/ui-mac/src/main/process-fence-profile.ts`).
const SHELL_HISTORY: [&str; 3] = [".zsh_history", ".zsh_history.new", ".zsh_history.LOCK"];

/// The real folder `path` names; its own spelling while there is none.
fn real(path: &Path) -> Result<CanonicalDirectory, PtyError> {
    let real = directory_identity(path).map_or_else(|_| path.to_path_buf(), |identity| identity.canonical);
    CanonicalDirectory::new(real.to_string_lossy().into_owned()).map_err(|_| refused())
}

const fn refused() -> PtyError {
    PtyError::Spawn(io::ErrorKind::InvalidInput)
}

/// The terms of a shell in `folder`, whose way out is `way_out`.
fn terms(
    layout: &ResolvedDataLayout,
    policy: &PolicyJsonStores,
    folder: &Path,
    way_out: Option<&WayOut>,
) -> Result<SessionTerms, PtyError> {
    let variables = way_out.map(|out| proxy_variables(out.port, Some(&out.credential))).unwrap_or_default();
    let env = variables.into_iter().map(|(name, value)| (OsString::from(name), OsString::from(value))).collect();
    if host_target() != HostTarget::MacOs {
        return Ok(SessionTerms { fence: None, env });
    }
    let folder = real(folder)?;
    let mut spec = data_root_fence(layout, policy, real(layout.root())?, folder.clone()).ok_or_else(refused)?;
    spec.writable_roots.push(folder);
    if let Ok(user) = xdg_environment() {
        spec.writable_roots.extend(
            SHELL_HISTORY
                .iter()
                .filter_map(|file| CanonicalDirectory::new(user.home.join(file).to_string_lossy().into_owned()).ok()),
        );
    }
    spec.loopback_egress_proxy_port = way_out.map(|out| out.port);
    let fence = compile_seatbelt_profile(&spec).map_err(|_| refused())?;
    Ok(SessionTerms { fence: Some(fence), env })
}

/// The terminals of this data root. Nothing is looked at before the first one opens.
pub(super) fn terminals(
    layout: ResolvedDataLayout,
    policy: PolicyJsonStores,
    egress: Arc<EngineEgress>,
) -> SystemPtySupervisor {
    SystemPtySupervisor::new(move |folder| {
        let way_out = egress.terminals_way_out().map_err(|_| PtyError::Spawn(io::ErrorKind::NetworkUnreachable))?;
        terms(&layout, &policy, folder, way_out.as_ref())
    })
}
