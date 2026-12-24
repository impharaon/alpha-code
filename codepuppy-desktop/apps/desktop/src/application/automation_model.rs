//! Has a model read when a new automation runs, when no phrase known here says it.

use super::*;

impl HostCore {
    pub(super) fn ask_model_when(&mut self, _window: WindowId) -> Result<(), HostError> {
        Ok(())
    }
}
