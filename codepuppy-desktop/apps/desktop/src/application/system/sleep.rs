//! The computer goes to sleep and wakes.

use codepuppy_ui::system::PowerChange;

use super::*;

impl DesktopHost {
    /// The computer goes to sleep or woke. Every window hears of it, so all of this can happen more than once.
    pub(crate) fn power_changed(&self, change: PowerChange) {
        let mut core = self.core.borrow_mut();
        if let Some(engine) = core.server.engine() {
            engine.power_changed(change == PowerChange::WillSleep);
        }
        core.extensions.tell_supervisor(change);
        if let PowerChange::Woke { .. } = change {
            // What came due meanwhile starts now, and not with the next look at the clock.
            core.follow_renewal();
            drop(core);
            self.on_system_wake();
        }
    }
}
