//! Registration fact sources for the models domain. The replay source serves recorded
//! facts; [`crate::ports::LiveEngineRegistrationSource`] reads them from a connected engine.

use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};

/// Serves one recorded registration snapshot, or a recorded catalog failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayRegistrationSource {
    recorded: Result<EngineModelsSnapshot, CatalogError>,
}

impl ReplayRegistrationSource {
    pub const fn new(recorded: Result<EngineModelsSnapshot, CatalogError>) -> Self {
        Self { recorded }
    }
}

impl RegistrationSource for ReplayRegistrationSource {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.recorded.clone()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::EngineGeneration;
    use codepuppy_contracts::models::EngineModelFacts;

    use super::*;

    #[test]
    fn replay_serves_recorded_facts_and_failures() {
        let ready =
            EngineModelsSnapshot { generation: EngineGeneration::new(2), facts: EngineModelFacts::Ready(Vec::new()) };
        assert_eq!(ReplayRegistrationSource::new(Ok(ready.clone())).snapshot(), Ok(ready));
        assert_eq!(ReplayRegistrationSource::new(Err(CatalogError::Stale)).snapshot(), Err(CatalogError::Stale));
    }
}
