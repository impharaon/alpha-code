//! What the connectors of this app reach on this computer outside of their fence: the applications of the user
//! they work in, and the containers they run in. One of it serves every engine of this app.

use std::path::Path;
use std::sync::Arc;

use codepuppy_extensions::local_app::{AppState, NeededApp, bundle_of, state_of};
use codepuppy_platform::applications::Applications;
use codepuppy_platform::running_programs::running_programs;

use super::containers::{Containers, DockerPlan};

pub(super) struct LocalReach {
    applications: Arc<Applications>,
    pub containers: Arc<Containers>,
}

impl LocalReach {
    pub fn new(docker: DockerPlan) -> Arc<Self> {
        Arc::new(Self { applications: Arc::clone(&docker.applications), containers: Containers::new(docker) })
    }

    /// Where the application `identifier` listens as it runs now. Nothing of one does whose bundle the assistant
    /// may write (`may_write`): anybody could be in it. `None` where this system does not say what runs.
    pub fn listens(&self, identifier: &str, may_write: &dyn Fn(&Path) -> bool) -> Option<AppState> {
        let running = running_programs(|executable| bundle_of(executable).is_some()).ok()?;
        Some(state_of(&running, &[], |bundle| self.is_it(bundle, identifier, may_write), || false))
    }

    /// How it is with the application a connector works in.
    pub fn app_state(&self, app: &NeededApp<'_>, may_write: &dyn Fn(&Path) -> bool) -> Option<AppState> {
        let NeededApp { identifier, name, ports: expected } = app;
        let matters = |executable: &str| !expected.is_empty() || bundle_of(executable).is_some();
        let is_installed = || !self.applications.installed(identifier, name).is_empty();
        let is_it = |bundle: &str| self.is_it(bundle, identifier, may_write);
        Some(state_of(&running_programs(matters).ok()?, expected, is_it, is_installed))
    }

    fn is_it(&self, bundle: &str, identifier: &str, may_write: &dyn Fn(&Path) -> bool) -> bool {
        let bundle = Path::new(bundle);
        self.applications.identifier(bundle).as_deref() == Some(identifier) && !may_write(bundle)
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../tests/unit/local_reach.rs"]
mod tests;
